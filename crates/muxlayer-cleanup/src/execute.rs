//! Unified verified executor for Rust caches, ecosystem assets and Git
//! worktree actions. Every plan is one-shot and revalidated immediately before
//! each object; high-risk worktree operations cannot mix with file cleanup.

use std::collections::HashMap;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use crate::accounting::summarize_dir_fast;
use crate::ecosystem::{validate_command_path, GlobalCacheEnv};
use crate::fs_safety::{
    acquire_lock, delete_unit, existing_cargo_lock_paths, volume_available_bytes, DeleteOutcome,
    LockError, LockGuard,
};
use crate::plan::{
    revalidate_asset, revalidate_asset_for_plan, revalidate_candidate, MetadataCache,
    PlanSkipReason, RevalidateOptions,
};
use crate::platform::meta_dev;
use crate::proc::run_command_cancellable;
use crate::protection::ProtectionPolicy;
use crate::tree::{delete_selected_entries, delete_tree};
use crate::types::{
    AssetCandidate, Candidate, ExecProgress, ExecReport, ExecTotals, FileIdentity, ItemOutcome,
    LockSnapshot, OutcomeStatus, Plan, PlanError, PlanState, WorktreeRemovalItem,
};
use crate::worktree_remove::{
    prune_repo_registrations, remove_worktree, revalidate_removal, RemovalCheck,
};

const COMMAND_TIMEOUT_MS: u64 = 60_000;

#[derive(Debug, Clone)]
#[allow(clippy::large_enum_variant)]
pub enum ExecEvent {
    Started(usize),
    Outcome(usize, ItemOutcome),
}

pub struct ExecuteOptions<'a> {
    pub policy: &'a ProtectionPolicy,
    pub authorized_roots: &'a [PathBuf],
    pub cancel: &'a dyn Fn() -> bool,
    pub now_ms: i64,
    pub cargo_verified: bool,
    pub live_cargo_version: &'a str,
    pub allowed_global_trees: &'a [PathBuf],
    pub live_global_env: Option<&'a GlobalCacheEnv>,
    pub active_tasks: &'a [(PathBuf, String)],
    pub events: Option<&'a mut dyn FnMut(ExecEvent)>,
    pub progress: &'a mut dyn FnMut(ExecProgress),
}

#[derive(Default)]
struct Counters {
    done: usize,
    completed: usize,
    partially: usize,
    skipped: usize,
    blocked: usize,
    failed: usize,
    cancelled: usize,
    interrupted: usize,
    freed: u64,
}

impl Counters {
    fn count(&mut self, outcome: &ItemOutcome) {
        self.done += 1;
        match outcome.status {
            OutcomeStatus::Completed => self.completed += 1,
            OutcomeStatus::PartiallyCompleted => self.partially += 1,
            OutcomeStatus::Skipped => self.skipped += 1,
            OutcomeStatus::Blocked => self.blocked += 1,
            OutcomeStatus::Failed => self.failed += 1,
            OutcomeStatus::Cancelled => self.cancelled += 1,
            OutcomeStatus::Interrupted => self.interrupted += 1,
        }
        self.freed = self.freed.saturating_add(outcome.freed_bytes);
    }
}

fn code_or(code: &str, fallback: &'static str) -> &'static str {
    match code {
        "PROTECTED" => "PROTECTED",
        "BUILD_IN_PROGRESS" => "BUILD_IN_PROGRESS",
        "BUILD_STATE_UNKNOWN" => "BUILD_STATE_UNKNOWN",
        "DIR_CHANGED" => "DIR_CHANGED",
        "PATH_NOT_ALLOWED" => "PATH_NOT_ALLOWED",
        "PERMISSION_DENIED" => "PERMISSION_DENIED",
        "DIRTY" => "DIRTY",
        "UNTRACKED" => "UNTRACKED",
        "IGNORED_PRESENT" => "IGNORED_PRESENT",
        "IGNORED_PROTECTED" => "IGNORED_PROTECTED",
        "IGNORED_UNKNOWN" => "IGNORED_UNKNOWN",
        "ACTIVE_TASK" => "ACTIVE_TASK",
        "ACTIVE_UNKNOWN" => "ACTIVE_UNKNOWN",
        "SUSPECT_INTEGRATION" => "SUSPECT_INTEGRATION",
        "UNMERGED" => "UNMERGED",
        "INTEGRATION_UNKNOWN" => "INTEGRATION_UNKNOWN",
        "BASE_UNKNOWN" => "BASE_UNKNOWN",
        "HEAD_UNKNOWN" => "HEAD_UNKNOWN",
        "GIT_STATUS_UNKNOWN" => "GIT_STATUS_UNKNOWN",
        "PRUNE_REQUIRES_REPO_SELECTION" => "PRUNE_REQUIRES_REPO_SELECTION",
        "CANCELLED" => "CANCELLED",
        "COVERED_BY_PARENT" => "COVERED_BY_PARENT",
        "COMMAND_NOT_ALLOWED" => "COMMAND_NOT_ALLOWED",
        "COMPLETED" => "COMPLETED",
        "ASSET_CLEANED" => "ASSET_CLEANED",
        "WORKTREE_REMOVED" => "WORKTREE_REMOVED",
        "WORKTREE_PRUNED" => "WORKTREE_PRUNED",
        "INVALID_INPUT" => "INVALID_INPUT",
        "FAILED" => "FAILED",
        "COMMAND_FAILED" => "COMMAND_FAILED",
        "TIMEOUT" => "TIMEOUT",
        "CANCELLED_UNCERTAIN" => "CANCELLED_UNCERTAIN",
        "INTERRUPTED" => "INTERRUPTED",
        "GIT_REMOVE_FAILED" => "GIT_REMOVE_FAILED",
        "GIT_PRUNE_FAILED" => "GIT_PRUNE_FAILED",
        "VERIFY_FAILED" => "VERIFY_FAILED",
        "BRANCH_CHANGED" => "BRANCH_CHANGED",
        "MOUNT_UNAVAILABLE" => "MOUNT_UNAVAILABLE",
        "PATH_STILL_EXISTS" => "PATH_STILL_EXISTS",
        "PARENT_UNAVAILABLE" => "PARENT_UNAVAILABLE",
        "NOT_PRUNABLE" => "NOT_PRUNABLE",
        _ => fallback,
    }
}

fn base_outcome(candidate: &Candidate, status: OutcomeStatus) -> ItemOutcome {
    ItemOutcome {
        candidate_id: candidate.id.clone(),
        project_id: candidate.project_id.clone(),
        project_name: candidate.project_name.clone(),
        item_kind: "rust_incremental".to_string(),
        profile_label: candidate.profile_label.clone(),
        triple: candidate.triple.clone(),
        unit_path: candidate.unit_path.clone(),
        profile_dir: candidate.profile_dir.clone(),
        status,
        reason_code: None,
        reason: None,
        freed_bytes: 0,
        planned_bytes: candidate.reclaimable_bytes,
        allocated_bytes: candidate.allocated_bytes,
        files_deleted: 0,
        files_remaining: candidate.files,
        shared_hardlink_bytes: 0,
    }
}

fn skipped_from_reason(candidate: &Candidate, skip: PlanSkipReason) -> ItemOutcome {
    let status = if skip.code == "PERMISSION_DENIED" {
        OutcomeStatus::Blocked
    } else {
        OutcomeStatus::Skipped
    };
    let mut out = base_outcome(candidate, status);
    out.reason_code = Some(code_or(skip.code, "DIR_CHANGED").to_string());
    out.reason = Some(skip.reason);
    out
}

fn cancelled_outcome(candidate: &Candidate) -> ItemOutcome {
    let mut out = base_outcome(candidate, OutcomeStatus::Cancelled);
    out.reason_code = Some("CANCELLED".to_string());
    out.reason = Some("清理已取消，此对象未处理".to_string());
    out
}

fn from_delete(candidate: &Candidate, outcome: DeleteOutcome) -> ItemOutcome {
    let mut out = base_outcome(candidate, outcome.status);
    out.reason_code = outcome.reason_code;
    out.reason = outcome.reason;
    out.freed_bytes = outcome.freed_bytes;
    out.shared_hardlink_bytes = outcome.shared_hardlink_bytes;
    out.files_deleted = outcome.files_deleted;
    out.files_remaining = outcome.files_remaining;
    out
}

fn candidate_locks(candidate: &Candidate) -> Vec<LockSnapshot> {
    if !candidate.locks.is_empty() {
        return candidate.locks.clone();
    }
    // Backward compatibility for snapshots serialized before multi-lock
    // support; new scans always populate `locks`.
    let mut out = vec![candidate.lock.clone()];
    if let Some(t) = &candidate.target_lock {
        out.push(t.clone());
    }
    out
}

fn asset_locks(candidate: &AssetCandidate) -> Vec<LockSnapshot> {
    if !candidate.locks.is_empty() {
        return candidate.locks.clone();
    }
    let mut out = Vec::new();
    if let Some(l) = &candidate.lock {
        out.push(l.clone());
    }
    if let Some(t) = &candidate.target_lock {
        out.push(t.clone());
    }
    out
}

fn lock_matches(candidate: &Candidate, first: &Candidate) -> bool {
    candidate_locks(candidate) == candidate_locks(first)
}

/// Acquire every Cargo lock observed at scan time, in stable path order.
/// Rejects if the on-disk lock file set changed (new lock appeared or one
/// vanished) before acquiring, and verifies each file identity.
fn acquire_locks_generic(locks: &[LockSnapshot]) -> Result<Vec<LockGuard>, PlanSkipReason> {
    if locks.is_empty() {
        return Err(PlanSkipReason {
            code: "BUILD_STATE_UNKNOWN",
            reason: "缺少 Cargo 构建锁快照".to_string(),
        });
    }
    let mut requests: Vec<(&str, &FileIdentity)> = locks
        .iter()
        .map(|l| (l.path.as_str(), &l.identity))
        .collect();
    requests.sort_by(|a, b| a.0.cmp(b.0));
    for pair in requests.windows(2) {
        if pair[0].0 == pair[1].0 {
            return Err(PlanSkipReason {
                code: "BUILD_STATE_UNKNOWN",
                reason: "Cargo 构建锁快照重复".to_string(),
            });
        }
    }
    // Reject a lock set that changed since scan (e.g. a new lock name
    // appeared) before holding any guard.
    let mut dirs = std::collections::BTreeSet::new();
    for l in locks {
        if let Some(parent) = Path::new(&l.path).parent() {
            dirs.insert(parent.to_path_buf());
        }
    }
    for dir in dirs {
        let expected: std::collections::BTreeSet<String> = locks
            .iter()
            .filter(|l| {
                Path::new(&l.path)
                    .parent()
                    .map(|p| p == dir.as_path())
                    .unwrap_or(false)
            })
            .map(|l| l.path.clone())
            .collect();
        let current: std::collections::BTreeSet<String> = existing_cargo_lock_paths(&dir)
            .into_iter()
            .map(|p| crate::rustmod::display_path(&p))
            .collect();
        if expected != current {
            return Err(PlanSkipReason {
                code: "BUILD_STATE_UNKNOWN",
                reason: "Cargo 构建锁集合已变化，需要重新扫描".to_string(),
            });
        }
    }
    let mut guards: Vec<LockGuard> = Vec::new();
    for (path, identity) in requests {
        match acquire_lock(Path::new(path), identity) {
            Ok(guard) => guards.push(guard),
            Err(LockError::Busy) => {
                return Err(PlanSkipReason {
                    code: "BUILD_IN_PROGRESS",
                    reason: "目标正在构建中，已跳过（未删除任何文件）".to_string(),
                });
            }
            Err(LockError::IdentityMismatch(msg)) => {
                return Err(PlanSkipReason {
                    code: "BUILD_STATE_UNKNOWN",
                    reason: format!("构建锁身份不一致：{msg}"),
                });
            }
            Err(LockError::Missing(msg)) => {
                return Err(PlanSkipReason {
                    code: "BUILD_STATE_UNKNOWN",
                    reason: format!("构建锁缺失：{msg}"),
                });
            }
            Err(LockError::Io(msg)) => {
                return Err(PlanSkipReason {
                    code: "BUILD_STATE_UNKNOWN",
                    reason: format!("无法获取构建锁：{msg}"),
                });
            }
        }
    }
    Ok(guards)
}

fn acquire_group_locks(first: &Candidate) -> Result<Vec<LockGuard>, PlanSkipReason> {
    acquire_locks_generic(&candidate_locks(first))
}

fn asset_base_outcome(candidate: &AssetCandidate, status: OutcomeStatus) -> ItemOutcome {
    ItemOutcome {
        candidate_id: candidate.id.clone(),
        project_id: candidate.project_id.clone().unwrap_or_default(),
        project_name: candidate.project_name.clone(),
        item_kind: candidate.kind.clone(),
        profile_label: candidate
            .command_action
            .clone()
            .unwrap_or_else(|| candidate.ecosystem.clone()),
        triple: None,
        unit_path: candidate.path.clone(),
        profile_dir: candidate.root.clone(),
        status,
        reason_code: None,
        reason: None,
        freed_bytes: 0,
        planned_bytes: candidate.reclaimable_bytes,
        allocated_bytes: candidate.allocated_bytes,
        files_deleted: 0,
        files_remaining: candidate.files,
        shared_hardlink_bytes: 0,
    }
}

fn asset_skipped(candidate: &AssetCandidate, skip: PlanSkipReason) -> ItemOutcome {
    let mut out = asset_base_outcome(candidate, OutcomeStatus::Skipped);
    out.reason_code = Some(code_or(skip.code, "DIR_CHANGED").to_string());
    out.reason = Some(skip.reason);
    out
}

fn asset_cancelled(candidate: &AssetCandidate) -> ItemOutcome {
    let mut out = asset_base_outcome(candidate, OutcomeStatus::Cancelled);
    out.reason_code = Some("CANCELLED".to_string());
    out.reason = Some("清理已取消，此对象未处理".to_string());
    out
}

fn worktree_base_outcome(item: &WorktreeRemovalItem, status: OutcomeStatus) -> ItemOutcome {
    ItemOutcome {
        candidate_id: if item.action == "prune" {
            format!("wtp:{}", item.worktree_id)
        } else {
            format!("wt:{}", item.worktree_id)
        },
        project_id: item.project_id.clone().unwrap_or_default(),
        project_name: item.repo_name.clone(),
        item_kind: if item.action == "prune" {
            "worktree_prune".to_string()
        } else {
            "worktree_remove".to_string()
        },
        profile_label: if item.action == "prune" {
            "失效注册 ".to_string() + &item.name
        } else {
            "工作树 ".to_string() + &item.name
        },
        triple: None,
        unit_path: item.path.clone(),
        profile_dir: item.repo_root.clone(),
        status,
        reason_code: None,
        reason: None,
        freed_bytes: 0,
        planned_bytes: item.reclaimable_bytes,
        allocated_bytes: item.total_bytes,
        files_deleted: 0,
        files_remaining: if item.action == "prune" { 0 } else { 1 },
        shared_hardlink_bytes: 0,
    }
}

fn worktree_skipped(item: &WorktreeRemovalItem, check: &RemovalCheck) -> ItemOutcome {
    let mut out = worktree_base_outcome(item, check.status);
    out.reason_code = Some(code_or(&check.reason_code, "PROTECTED").to_string());
    out.reason = Some(check.reason.clone());
    out
}

fn worktree_cancelled(item: &WorktreeRemovalItem) -> ItemOutcome {
    let mut out = worktree_base_outcome(item, OutcomeStatus::Cancelled);
    out.reason_code = Some("CANCELLED".to_string());
    out.reason = Some("清理已取消，此对象未处理".to_string());
    out
}

fn emit(events: &mut Option<&mut dyn FnMut(ExecEvent)>, event: ExecEvent) {
    if let Some(cb) = events.as_deref_mut() {
        cb(event);
    }
}

#[allow(clippy::too_many_arguments)]
fn combined_asset_outcome(
    candidate: &AssetCandidate,
    status: OutcomeStatus,
    reason_code: Option<String>,
    reason: Option<String>,
    freed: u64,
    shared: u64,
    files_deleted: u64,
    files_remaining: u64,
) -> ItemOutcome {
    let mut out = asset_base_outcome(candidate, status);
    out.reason_code = reason_code;
    out.reason = reason;
    out.freed_bytes = freed;
    out.shared_hardlink_bytes = shared;
    out.files_deleted = files_deleted;
    out.files_remaining = files_remaining;
    out
}

fn command_env(env: &GlobalCacheEnv, overrides: &[(&str, String)]) -> Vec<(OsString, OsString)> {
    let mut map: HashMap<OsString, OsString> = env
        .tool_env
        .iter()
        .map(|(k, v)| (OsString::from(k), OsString::from(v)))
        .collect();
    for (k, v) in overrides {
        map.insert(OsString::from(k), OsString::from(v));
    }
    map.into_iter().collect()
}

fn execute_command_asset(
    candidate: &AssetCandidate,
    env: &GlobalCacheEnv,
    cancel: &dyn Fn() -> bool,
) -> ItemOutcome {
    let Some(action) = candidate.command_action.as_deref() else {
        return asset_skipped(
            candidate,
            PlanSkipReason::new("INVALID_INPUT", "缺少命令动作"),
        );
    };
    let Some(cache_path) = candidate.command_cache_path.as_deref() else {
        return asset_skipped(
            candidate,
            PlanSkipReason::new("DIR_CHANGED", "缺少命令缓存路径"),
        );
    };
    if let Err(reason) = validate_command_path(action, cache_path, env) {
        return asset_skipped(candidate, PlanSkipReason::new("DIR_CHANGED", reason));
    }
    let before_summary = summarize_dir_fast(Path::new(cache_path));
    let before = before_summary.size.allocated_bytes;
    let (program, args, overrides): (&str, Vec<&str>, Vec<(&str, String)>) = match action {
        "go_clean_cache" => {
            let mut ov = vec![
                ("GOTOOLCHAIN", "local".to_string()),
                ("GOCACHE", cache_path.to_string()),
            ];
            if let Some(p) = &env.go_mod_cache {
                ov.push(("GOMODCACHE", p.to_string_lossy().to_string()));
            }
            if let Some(p) = &env.go_path {
                ov.push(("GOPATH", p.to_string_lossy().to_string()));
            }
            ("go", vec!["clean", "-cache"], ov)
        }
        "pnpm_store_prune" => ("pnpm", vec!["store", "prune"], Vec::new()),
        "pip_cache_purge" => (
            "python3",
            vec!["-I", "-m", "pip", "cache", "purge"],
            vec![
                ("PIP_CACHE_DIR", cache_path.to_string()),
                ("PIP_DISABLE_PIP_VERSION_CHECK", "1".to_string()),
                ("PYTHONSAFEPATH", "1".to_string()),
                ("PYTHONNOUSERSITE", "1".to_string()),
            ],
        ),
        _ => {
            return asset_skipped(
                candidate,
                PlanSkipReason::new("COMMAND_NOT_ALLOWED", "不在允许的官方命令清单中"),
            );
        }
    };
    let env_vec = command_env(env, &overrides);
    let args_os: Vec<OsString> = args.iter().map(OsString::from).collect();
    let project_id = candidate
        .project_id
        .clone()
        .or_else(|| Some(crate::proc::anonymous_id("asset", &candidate.id)));
    let out = crate::proc::with_process_fields(
        "cleanup_command",
        project_id,
        None,
        Some(format!("asset.{}", candidate.kind)),
        || {
            run_command_cancellable(
                std::ffi::OsStr::new(program),
                &args_os,
                Some(env.home.as_path()),
                &env_vec,
                Duration::from_millis(COMMAND_TIMEOUT_MS),
                1024 * 1024,
                Some(cancel),
            )
        },
    );
    if out.cancelled {
        let after_summary = summarize_dir_fast(Path::new(cache_path));
        let freed = before.saturating_sub(after_summary.size.allocated_bytes);
        let mut o = combined_asset_outcome(
            candidate,
            OutcomeStatus::PartiallyCompleted,
            Some("CANCELLED".to_string()),
            Some("官方清理命令被取消，实际空间变化已重新统计".to_string()),
            freed,
            0,
            0,
            after_summary.size.files,
        );
        o.reason_code = Some("CANCELLED".to_string());
        return o;
    }
    if !out.ok() {
        let err: String = out
            .stderr_lossy()
            .trim()
            .chars()
            .take(300)
            .collect::<String>()
            + &out
                .stdout_lossy()
                .trim()
                .chars()
                .take(200)
                .collect::<String>();
        // The official tool may have removed part of the cache before
        // failing; account for the observed before/after size change.
        let after_summary = summarize_dir_fast(Path::new(cache_path));
        let freed = before.saturating_sub(after_summary.size.allocated_bytes);
        return combined_asset_outcome(
            candidate,
            OutcomeStatus::Failed,
            Some(
                if out.timed_out {
                    "TIMEOUT"
                } else {
                    "COMMAND_FAILED"
                }
                .to_string(),
            ),
            Some(format!("官方清理命令失败：{err}")),
            freed,
            0,
            0,
            after_summary.size.files,
        );
    }
    let after = summarize_dir_fast(Path::new(cache_path))
        .size
        .allocated_bytes;
    let freed = before.saturating_sub(after);
    combined_asset_outcome(
        candidate,
        OutcomeStatus::Completed,
        Some("COMPLETED".to_string()),
        Some(format!("已执行官方清理命令：{program} {}", args.join(" "))),
        freed,
        0,
        0,
        0,
    )
}

/// Execute a verified build-unit artifact candidate: each unit root deletes
/// only the planned top-level entries whose snapshot still matches, keeping
/// every unlisted (unknown/user) file untouched.
fn execute_unit_asset(candidate: &AssetCandidate, cancel: &dyn Fn() -> bool) -> ItemOutcome {
    let total_files: u64 = candidate.units.iter().map(|u| u.files).sum();
    let mut freed = 0u64;
    let mut shared = 0u64;
    let mut deleted = 0u64;
    let mut worst: Option<(OutcomeStatus, String, String, bool)> = None;
    for root in &candidate.unit_roots {
        if cancel() {
            let status = if deleted > 0 {
                OutcomeStatus::PartiallyCompleted
            } else {
                OutcomeStatus::Cancelled
            };
            return combined_asset_outcome(
                candidate,
                status,
                Some("CANCELLED".to_string()),
                Some(if deleted > 0 {
                    "清理被取消，已删除的部分不会恢复".to_string()
                } else {
                    "清理已取消，此对象未处理".to_string()
                }),
                freed,
                shared,
                deleted,
                total_files.saturating_sub(deleted),
            );
        }
        let root_key = Path::new(&root.path)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let selected: std::collections::BTreeSet<String> = candidate
            .units
            .iter()
            .flat_map(|u| u.entries.iter())
            .filter(|e| e.root == root_key)
            .map(|e| e.rel_path.clone())
            .collect();
        if selected.is_empty() {
            continue;
        }
        let outcome =
            delete_selected_entries(Path::new(&root.path), &root.snapshot, &selected, cancel);
        freed = freed.saturating_add(outcome.freed_bytes);
        shared = shared.saturating_add(outcome.shared_hardlink_bytes);
        deleted = deleted.saturating_add(outcome.files_deleted);
        if outcome.status != OutcomeStatus::Completed {
            let cancelled =
                outcome.cancelled || outcome.reason_code.as_deref() == Some("CANCELLED");
            worst = Some((
                outcome.status,
                outcome
                    .reason_code
                    .clone()
                    .unwrap_or_else(|| "DIR_CHANGED".to_string()),
                outcome
                    .reason
                    .clone()
                    .unwrap_or_else(|| "清理未完成".to_string()),
                cancelled,
            ));
            // Stop at the first failed root: continuing could delete only part
            // of a build unit spanning deps/.fingerprint/build (fail closed).
            break;
        }
    }
    let remaining = total_files.saturating_sub(deleted);
    if let Some((status, code, reason, _cancelled)) = worst {
        let final_status = if deleted > 0 && status != OutcomeStatus::Completed {
            OutcomeStatus::PartiallyCompleted
        } else {
            status
        };
        return combined_asset_outcome(
            candidate,
            final_status,
            Some(code_or(&code, "DIR_CHANGED").to_string()),
            Some(reason),
            freed,
            shared,
            deleted,
            remaining,
        );
    }
    combined_asset_outcome(
        candidate,
        OutcomeStatus::Completed,
        Some("ASSET_CLEANED".to_string()),
        Some(format!(
            "已清理 {} 个已验证构建单元（{} 个文件；未归属文件保持不动）",
            candidate.units.len(),
            deleted
        )),
        freed,
        shared,
        deleted,
        remaining,
    )
}

fn execute_tree_asset(candidate: &AssetCandidate, cancel: &dyn Fn() -> bool) -> ItemOutcome {
    let mut freed = 0u64;
    let mut shared = 0u64;
    let mut deleted = 0u64;
    let mut worst: Option<(OutcomeStatus, String, String, bool, u64)> = None;
    let mut total_remaining = 0u64;
    for target in &candidate.targets {
        if cancel() {
            let status = if deleted > 0 {
                OutcomeStatus::PartiallyCompleted
            } else {
                OutcomeStatus::Cancelled
            };
            return combined_asset_outcome(
                candidate,
                status,
                Some("CANCELLED".to_string()),
                Some(if deleted > 0 {
                    "清理被取消，已删除的部分不会恢复".to_string()
                } else {
                    "清理已取消，此对象未处理".to_string()
                }),
                freed,
                shared,
                deleted,
                total_remaining,
            );
        }
        let outcome = delete_tree(Path::new(&target.path), &target.snapshot, cancel);
        freed = freed.saturating_add(outcome.freed_bytes);
        shared = shared.saturating_add(outcome.shared_hardlink_bytes);
        deleted = deleted.saturating_add(outcome.files_deleted);
        total_remaining = total_remaining.saturating_add(outcome.files_remaining);
        if outcome.status != OutcomeStatus::Completed {
            let cancelled =
                outcome.cancelled || outcome.reason_code.as_deref() == Some("CANCELLED");
            let rec = (
                outcome.status,
                outcome
                    .reason_code
                    .clone()
                    .unwrap_or_else(|| "DIR_CHANGED".to_string()),
                outcome
                    .reason
                    .clone()
                    .unwrap_or_else(|| "清理未完成".to_string()),
                cancelled,
                outcome.files_remaining,
            );
            // Keep the last non-completed reason; aggregate status is partial
            // once any earlier target was deleted.
            worst = Some(rec);
            if cancelled {
                break;
            }
        }
    }
    if let Some((status, code, reason, _cancelled, _)) = worst {
        let final_status = if deleted > 0 && status != OutcomeStatus::Completed {
            OutcomeStatus::PartiallyCompleted
        } else {
            status
        };
        return combined_asset_outcome(
            candidate,
            final_status,
            Some(code_or(&code, "DIR_CHANGED").to_string()),
            Some(reason),
            freed,
            shared,
            deleted,
            total_remaining,
        );
    }
    combined_asset_outcome(
        candidate,
        OutcomeStatus::Completed,
        Some("ASSET_CLEANED".to_string()),
        Some(format!("已清理 {} 个资源目录", candidate.targets.len())),
        freed,
        shared,
        deleted,
        0,
    )
}

/// Execute a validated unified plan. Outcomes are reported in the fixed order:
/// Rust incremental items, asset items, then worktree items.
pub fn execute_plan(plan: &Plan, opts: &mut ExecuteOptions<'_>) -> Result<ExecReport, PlanError> {
    if plan.state != PlanState::Pending {
        return Err(PlanError::new(
            "PLAN_ALREADY_EXECUTED",
            "该计划已执行或已失效，不能重复执行",
        ));
    }
    let total = plan.total_item_count();
    if total == 0 {
        return Err(PlanError::new("INVALID_INPUT", "清理计划为空"));
    }
    if plan.is_expired(opts.now_ms) {
        return Err(PlanError::new(
            "PLAN_EXPIRED",
            "清理计划已过期，请重新扫描后生成计划",
        ));
    }
    if !plan.worktree_items.is_empty() && (!plan.items.is_empty() || !plan.asset_items.is_empty()) {
        return Err(PlanError::new(
            "INVALID_INPUT",
            "工作树操作不能与普通缓存清理混在同一计划",
        ));
    }
    if plan.has_worktree_removals() && plan.has_worktree_prunes() {
        return Err(PlanError::new(
            "INVALID_INPUT",
            "工作树移除与注册清理请分开执行",
        ));
    }

    let mut outcomes: Vec<Option<ItemOutcome>> = vec![None; total];
    let rust_count = plan.items.len();
    let asset_start = rust_count;
    let worktree_start = rust_count + plan.asset_items.len();

    // Volume free-space sampling per distinct device (reference only).
    let mut volumes: Vec<(PathBuf, u64)> = Vec::new();
    let mut seen_devs: std::collections::HashSet<u64> = std::collections::HashSet::new();
    let mut sample_paths: Vec<PathBuf> = Vec::new();
    for item in &plan.items {
        sample_paths.push(Path::new(&item.candidate.profile_dir).to_path_buf());
    }
    for item in &plan.asset_items {
        let c = &item.candidate;
        if let Some(t) = c.targets.first() {
            sample_paths.push(Path::new(&t.path).to_path_buf());
        } else if let Some(p) = &c.command_cache_path {
            sample_paths.push(Path::new(p).to_path_buf());
        } else if let Some(r) = c.unit_roots.first() {
            sample_paths.push(Path::new(&r.path).to_path_buf());
        } else if !c.path.is_empty() {
            sample_paths.push(PathBuf::from(&c.path));
        }
    }
    for item in &plan.worktree_items {
        let p = Path::new(&item.path);
        sample_paths.push(p.parent().unwrap_or(p).to_path_buf());
    }
    for p in sample_paths {
        if let Ok(meta) = std::fs::metadata(&p) {
            let dev = meta_dev(&meta);
            if seen_devs.insert(dev) {
                if let Some(avail) = volume_available_bytes(&p) {
                    volumes.push((p, avail));
                }
            }
        }
    }
    let before_total: Option<u64> = if volumes.is_empty() {
        None
    } else {
        Some(volumes.iter().map(|(_, a)| *a).sum())
    };

    let revalidate_opts = RevalidateOptions {
        policy: opts.policy,
        authorized_roots: opts.authorized_roots,
        cargo_verified: opts.cargo_verified,
        live_cargo_version: opts.live_cargo_version,
        allowed_global_trees: opts.allowed_global_trees,
        live_global_env: opts.live_global_env,
        cancel: Some(opts.cancel),
    };
    let mut counters = Counters::default();
    let mut user_cancelled = false;
    let mut cache = MetadataCache::new();

    // ---------------- Rust incremental items (R1 path preserved) ----------------
    if !plan.items.is_empty() {
        let mut group_order: Vec<String> = Vec::new();
        let mut groups: HashMap<String, Vec<usize>> = HashMap::new();
        for (idx, item) in plan.items.iter().enumerate() {
            let key = item.candidate.profile_dir.clone();
            if !groups.contains_key(&key) {
                group_order.push(key.clone());
            }
            groups.entry(key).or_default().push(idx);
        }
        for key in group_order {
            let indices = groups[&key].clone();
            let mut eligible: Vec<usize> = Vec::new();
            for idx in indices {
                let candidate = &plan.items[idx].candidate;
                emit(&mut opts.events, ExecEvent::Started(idx));
                if (opts.cancel)() {
                    user_cancelled = true;
                    let outcome = cancelled_outcome(candidate);
                    counters.count(&outcome);
                    emit(&mut opts.events, ExecEvent::Outcome(idx, outcome.clone()));
                    outcomes[idx] = Some(outcome);
                    continue;
                }
                match revalidate_candidate(candidate, &revalidate_opts, &mut cache) {
                    Ok(()) => eligible.push(idx),
                    Err(skip) => {
                        let outcome = skipped_from_reason(candidate, skip);
                        counters.count(&outcome);
                        emit(&mut opts.events, ExecEvent::Outcome(idx, outcome.clone()));
                        outcomes[idx] = Some(outcome);
                    }
                }
            }
            if eligible.is_empty() {
                let current_project = outcomes
                    .iter()
                    .flatten()
                    .last()
                    .map(|o| o.project_name.clone());
                (opts.progress)(ExecProgress {
                    plan_id: plan.id.clone(),
                    done_items: counters.done,
                    total_items: total,
                    completed_items: counters.completed + counters.partially,
                    skipped_items: counters.skipped + counters.blocked,
                    failed_items: counters.failed,
                    freed_bytes: counters.freed,
                    current_project,
                    current_path: None,
                });
                continue;
            }
            let first_candidate = &plan.items[eligible[0]].candidate;
            match acquire_group_locks(first_candidate) {
                Err(skip) => {
                    for idx in eligible {
                        let candidate = &plan.items[idx].candidate;
                        let outcome = skipped_from_reason(candidate, skip.clone());
                        counters.count(&outcome);
                        emit(&mut opts.events, ExecEvent::Outcome(idx, outcome.clone()));
                        outcomes[idx] = Some(outcome);
                    }
                    (opts.progress)(ExecProgress {
                        plan_id: plan.id.clone(),
                        done_items: counters.done,
                        total_items: total,
                        completed_items: counters.completed + counters.partially,
                        skipped_items: counters.skipped + counters.blocked,
                        failed_items: counters.failed,
                        freed_bytes: counters.freed,
                        current_project: Some(first_candidate.project_name.clone()),
                        current_path: None,
                    });
                }
                Ok(guards) => {
                    for idx in eligible {
                        let candidate = &plan.items[idx].candidate;
                        let outcome = if (opts.cancel)() {
                            user_cancelled = true;
                            cancelled_outcome(candidate)
                        } else if !lock_matches(candidate, first_candidate) {
                            let mut o = base_outcome(candidate, OutcomeStatus::Skipped);
                            o.reason_code = Some("BUILD_STATE_UNKNOWN".to_string());
                            o.reason = Some("构建锁快照不一致，已跳过".to_string());
                            o
                        } else {
                            let delete = delete_unit(
                                Path::new(&candidate.unit_path),
                                &candidate.snapshot,
                                opts.cancel,
                            );
                            if delete.cancelled {
                                user_cancelled = true;
                            }
                            from_delete(candidate, delete)
                        };
                        counters.count(&outcome);
                        (opts.progress)(ExecProgress {
                            plan_id: plan.id.clone(),
                            done_items: counters.done,
                            total_items: total,
                            completed_items: counters.completed + counters.partially,
                            skipped_items: counters.skipped + counters.blocked,
                            failed_items: counters.failed,
                            freed_bytes: counters.freed,
                            current_project: Some(candidate.project_name.clone()),
                            current_path: Some(candidate.unit_path.clone()),
                        });
                        emit(&mut opts.events, ExecEvent::Outcome(idx, outcome.clone()));
                        outcomes[idx] = Some(outcome);
                    }
                    drop(guards);
                }
            }
        }
    }

    // ---------------- Asset items ----------------
    for (local_idx, item) in plan.asset_items.iter().enumerate() {
        let idx = asset_start + local_idx;
        let candidate = &item.candidate;
        emit(&mut opts.events, ExecEvent::Started(idx));
        let outcome = if (opts.cancel)() {
            user_cancelled = true;
            asset_cancelled(candidate)
        } else if candidate.cleanable && candidate.command_action.is_some() {
            match revalidate_asset(candidate, &revalidate_opts, &mut cache) {
                Ok(()) => match opts.live_global_env {
                    Some(env) => execute_command_asset(candidate, env, opts.cancel),
                    None => asset_skipped(
                        candidate,
                        PlanSkipReason::new("BUILD_STATE_UNKNOWN", "无法确认工具缓存路径"),
                    ),
                },
                Err(skip) => asset_skipped(candidate, skip),
            }
        } else {
            match revalidate_asset_for_plan(candidate, &revalidate_opts, &mut cache) {
                Ok(exec_candidate) => {
                    let is_rust_profile = exec_candidate.kind == "rust_profile_artifacts";
                    let is_rust_units = exec_candidate.kind == "rust_build_artifacts";
                    if is_rust_profile || is_rust_units {
                        let locks = asset_locks(&exec_candidate);
                        if locks.is_empty() {
                            let o = asset_skipped(
                                &exec_candidate,
                                PlanSkipReason::new("BUILD_STATE_UNKNOWN", "缺少构建锁快照"),
                            );
                            counters.count(&o);
                            emit(&mut opts.events, ExecEvent::Outcome(idx, o.clone()));
                            outcomes[idx] = Some(o);
                            continue;
                        }
                        match acquire_locks_generic(&locks) {
                            Err(skip) => asset_skipped(&exec_candidate, skip),
                            Ok(guards) => {
                                let o = if is_rust_units {
                                    execute_unit_asset(&exec_candidate, opts.cancel)
                                } else {
                                    execute_tree_asset(&exec_candidate, opts.cancel)
                                };
                                drop(guards);
                                o
                            }
                        }
                    } else {
                        execute_tree_asset(&exec_candidate, opts.cancel)
                    }
                }
                Err(skip) => asset_skipped(candidate, skip),
            }
        };
        if outcome.status == OutcomeStatus::Cancelled
            || outcome.reason_code.as_deref() == Some("CANCELLED")
        {
            user_cancelled = true;
        }
        counters.count(&outcome);
        emit(&mut opts.events, ExecEvent::Outcome(idx, outcome.clone()));
        (opts.progress)(ExecProgress {
            plan_id: plan.id.clone(),
            done_items: counters.done,
            total_items: total,
            completed_items: counters.completed + counters.partially,
            skipped_items: counters.skipped + counters.blocked,
            failed_items: counters.failed,
            freed_bytes: counters.freed,
            current_project: Some(candidate.project_name.clone()),
            current_path: Some(candidate.path.clone()),
        });
        outcomes[idx] = Some(outcome);
    }

    // ---------------- Worktree items ----------------
    if !plan.worktree_items.is_empty() && plan.has_worktree_removals() {
        for (local_idx, item) in plan.worktree_items.iter().enumerate() {
            let idx = worktree_start + local_idx;
            emit(&mut opts.events, ExecEvent::Started(idx));
            let outcome = if (opts.cancel)() {
                user_cancelled = true;
                worktree_cancelled(item)
            } else {
                match revalidate_removal(
                    item,
                    opts.authorized_roots,
                    opts.policy,
                    opts.active_tasks,
                    opts.cancel,
                ) {
                    Err(check) => worktree_skipped(item, &check),
                    Ok(live) => {
                        let result = remove_worktree(item, &live, opts.cancel);
                        if result.status == OutcomeStatus::Cancelled {
                            user_cancelled = true;
                        }
                        let mut o = worktree_base_outcome(item, result.status);
                        o.reason_code =
                            Some(code_or(&result.reason_code, "GIT_REMOVE_FAILED").to_string());
                        o.reason = Some(result.reason);
                        o.freed_bytes = result.freed_bytes;
                        o.files_deleted = result.files_deleted;
                        if result.status == OutcomeStatus::Completed {
                            o.files_remaining = 0;
                        }
                        o
                    }
                }
            };
            counters.count(&outcome);
            emit(&mut opts.events, ExecEvent::Outcome(idx, outcome.clone()));
            (opts.progress)(ExecProgress {
                plan_id: plan.id.clone(),
                done_items: counters.done,
                total_items: total,
                completed_items: counters.completed + counters.partially,
                skipped_items: counters.skipped + counters.blocked,
                failed_items: counters.failed,
                freed_bytes: counters.freed,
                current_project: Some(item.repo_name.clone()),
                current_path: Some(item.path.clone()),
            });
            outcomes[idx] = Some(outcome);
        }
    } else if !plan.worktree_items.is_empty() {
        // repo-level prune
        let mut groups: Vec<(String, Vec<(usize, WorktreeRemovalItem)>)> = Vec::new();
        for (local_idx, item) in plan.worktree_items.iter().enumerate() {
            let global_idx = worktree_start + local_idx;
            emit(&mut opts.events, ExecEvent::Started(global_idx));
            if let Some((_, list)) = groups.iter_mut().find(|(repo, _)| repo == &item.repo_root) {
                list.push((global_idx, item.clone()));
            } else {
                groups.push((item.repo_root.clone(), vec![(global_idx, item.clone())]));
            }
        }
        for (_, list) in groups {
            let results =
                prune_repo_registrations(&list, opts.authorized_roots, opts.policy, opts.cancel);
            for result in results {
                let item = &plan.worktree_items[result.item_index - worktree_start];
                let mut o = worktree_base_outcome(item, result.status);
                o.reason_code = Some(code_or(&result.reason_code, "GIT_PRUNE_FAILED").to_string());
                o.reason = Some(result.reason);
                if result.status == OutcomeStatus::Cancelled {
                    user_cancelled = true;
                }
                counters.count(&o);
                emit(
                    &mut opts.events,
                    ExecEvent::Outcome(result.item_index, o.clone()),
                );
                outcomes[result.item_index] = Some(o);
            }
        }
    }

    let outcomes: Vec<ItemOutcome> = outcomes
        .into_iter()
        .enumerate()
        .map(|(idx, o)| {
            o.unwrap_or_else(|| {
                if idx < rust_count {
                    cancelled_outcome(&plan.items[idx].candidate)
                } else if idx < worktree_start {
                    asset_cancelled(&plan.asset_items[idx - asset_start].candidate)
                } else {
                    worktree_cancelled(&plan.worktree_items[idx - worktree_start])
                }
            })
        })
        .collect();

    let mut totals = ExecTotals {
        total,
        processed: outcomes.len(),
        ..Default::default()
    };
    for o in &outcomes {
        match o.status {
            OutcomeStatus::Completed => totals.completed += 1,
            OutcomeStatus::PartiallyCompleted => totals.partially_completed += 1,
            OutcomeStatus::Skipped => totals.skipped += 1,
            OutcomeStatus::Blocked => totals.blocked += 1,
            OutcomeStatus::Failed => totals.failed += 1,
            OutcomeStatus::Cancelled => totals.cancelled += 1,
            OutcomeStatus::Interrupted => totals.interrupted += 1,
        }
        totals.freed_bytes = totals.freed_bytes.saturating_add(o.freed_bytes);
        totals.planned_bytes = totals.planned_bytes.saturating_add(o.planned_bytes);
        totals.shared_hardlink_bytes = totals
            .shared_hardlink_bytes
            .saturating_add(o.shared_hardlink_bytes);
        match o.status {
            OutcomeStatus::Skipped | OutcomeStatus::Blocked | OutcomeStatus::Cancelled => {
                totals.skipped_bytes = totals.skipped_bytes.saturating_add(o.planned_bytes);
            }
            OutcomeStatus::Failed | OutcomeStatus::Interrupted => {
                totals.failed_bytes = totals.failed_bytes.saturating_add(o.planned_bytes);
            }
            _ => {}
        }
    }
    totals.deleted_count = totals.completed + totals.partially_completed;

    let mut after_total: Option<u64> = None;
    if !volumes.is_empty() {
        let mut sum = 0u64;
        let mut all_ok = true;
        for (path, _) in &volumes {
            let probe = if path.exists() {
                path.clone()
            } else {
                path.parent().unwrap_or(path).to_path_buf()
            };
            match volume_available_bytes(&probe) {
                Some(avail) => sum = sum.saturating_add(avail),
                None => {
                    all_ok = false;
                    break;
                }
            }
        }
        if all_ok {
            after_total = Some(sum);
        }
    }
    totals.volume_before_bytes = before_total;
    totals.volume_after_bytes = after_total;
    totals.observed_volume_delta_bytes = match (before_total, after_total) {
        (Some(b), Some(a)) => Some(a as i64 - b as i64),
        _ => None,
    };

    let status = if user_cancelled {
        PlanState::Cancelled
    } else if totals.completed + totals.partially_completed == total
        && totals.partially_completed == 0
    {
        PlanState::Completed
    } else if totals.completed > 0 || totals.partially_completed > 0 {
        PlanState::PartiallyCompleted
    } else if totals.failed > 0
        && totals.skipped == 0
        && totals.blocked == 0
        && totals.cancelled == 0
    {
        PlanState::Failed
    } else if totals.failed == 0
        && totals.skipped == 0
        && totals.blocked == 0
        && totals.cancelled == 0
    {
        PlanState::Completed
    } else {
        PlanState::PartiallyCompleted
    };

    (opts.progress)(ExecProgress {
        plan_id: plan.id.clone(),
        done_items: total,
        total_items: total,
        completed_items: totals.completed + totals.partially_completed,
        skipped_items: totals.skipped + totals.blocked,
        failed_items: totals.failed,
        freed_bytes: totals.freed_bytes,
        current_project: None,
        current_path: None,
    });

    Ok(ExecReport {
        plan_id: plan.id.clone(),
        status,
        started_at_ms: opts.now_ms,
        finished_at_ms: opts.now_ms,
        outcomes,
        totals,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use std::os::unix::fs::PermissionsExt;

    fn command_candidate(cache_path: &Path) -> AssetCandidate {
        AssetCandidate {
            id: "gc-pip-test".to_string(),
            project_id: None,
            project_name: "global".to_string(),
            root: String::new(),
            ecosystem: "pip".to_string(),
            kind: "global_pip".to_string(),
            scope: "global".to_string(),
            display_name: "pip Cache".to_string(),
            path: cache_path.to_string_lossy().to_string(),
            targets: Vec::new(),
            allocated_bytes: 0,
            reclaimable_bytes: 0,
            shared_hardlink_bytes: 0,
            logical_bytes: 0,
            files: 0,
            newest_mtime_ms: None,
            cleanable: true,
            reasons: Vec::new(),
            default_selected: false,
            requires_rebuild: false,
            requires_reinstall: false,
            requires_network: false,
            risk: "low".to_string(),
            recovery: String::new(),
            evidence: Vec::new(),
            lock: None,
            target_lock: None,
        locks: Vec::new(),
            cargo_version: None,
            manifest_path: None,
            workspace_root: None,
            target_dir: None,
            build_dir: None,
            command_action: Some("pip_cache_purge".to_string()),
            command_cache_path: Some(cache_path.to_string_lossy().to_string()),
            toolchain_pin: None,
            unit_roots: Vec::new(),
            units: Vec::new(),
            residual_unknown_bytes: 0,
            residual_unknown_files: 0,
            residual_protected_bytes: 0,
            residual_protected_files: 0,
        }
    }

    #[test]
    fn pip_purge_command_runs_with_isolated_python_mode() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let home = root.join("home");
        let cache = home.join("Library/Caches/pip");
        let bin = root.join("bin");
        fs::create_dir_all(cache.join("http-v2")).unwrap();
        fs::create_dir_all(&bin).unwrap();
        let log = root.join("args.log");
        let script = bin.join("python3");
        fs::write(
            &script,
            format!(
                "#!/bin/sh\nprintf '%s\\n' \"$@\" > \"{}\"\necho \"SITE=$PYTHONNOUSERSITE\" >> \"{}\"\n",
                log.display(),
                log.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&script, fs::Permissions::from_mode(0o755)).unwrap();
        let env = GlobalCacheEnv {
            home: home.clone(),
            pip_cache: Some(cache.clone()),
            tool_env: vec![
                (
                    "PATH".to_string(),
                    format!("{}:/usr/bin:/bin", bin.display()),
                ),
                ("HOME".to_string(), home.to_string_lossy().to_string()),
            ],
            ..Default::default()
        };
        let candidate = command_candidate(&cache);
        let outcome = execute_command_asset(&candidate, &env, &|| false);
        assert_eq!(outcome.status, OutcomeStatus::Completed, "{outcome:?}");
        let text = fs::read_to_string(&log).unwrap();
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(
            &lines[..4],
            &["-I", "-m", "pip", "cache"],
            "python must be isolated with -I: {text}"
        );
        assert!(lines.contains(&"SITE=1"), "{text}");
    }
}
