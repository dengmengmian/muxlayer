//! Immutable cleanup plans and execution-time revalidation.
//!
//! A plan is created only from backend-owned scan candidates (Rust incremental
//! units, Rust profile bundles, ecosystem assets and Git worktree actions).
//! Invalid IDs are rejected, zero selection is rejected, duplicates are deduped,
//! and every selected object is rechecked at plan creation and again right
//! before deletion. Revalidation can only shrink or block — it never adds an
//! item that was not selected. Worktree removal/prune cannot be mixed with
//! file cleanup in the same plan: high-risk operations get an independent
//! confirmation and an isolated plan.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

use crate::ecosystem::{revalidate_asset_tree, validate_command_path, GlobalCacheEnv};
use crate::fs_safety::{probe_cargo_locks, unit_snapshot, unit_snapshots_match, CargoLockState};
use crate::protection::ProtectionPolicy;
use crate::rustmod::{
    display_path, is_verified_cargo_version, path_within_roots, probe_project_cancellable, RustBase,
};
use crate::types::{
    AssetCandidate, Candidate, LockSnapshot, Plan, PlanError, PlanItem, PlanSkip, PlanState,
    PlanTotals, WorktreeInfo, WorktreeRemovalItem,
};
use crate::worktree_remove::{prune_item_from_info, removal_item_from_info};

pub type MetadataCache = HashMap<String, RustBase>;

#[derive(Debug, Clone)]
pub struct PlanSkipReason {
    pub code: &'static str,
    pub reason: String,
}

impl PlanSkipReason {
    pub fn new(code: &'static str, reason: impl Into<String>) -> Self {
        Self {
            code,
            reason: reason.into(),
        }
    }
}

pub struct RevalidateOptions<'a> {
    pub policy: &'a ProtectionPolicy,
    pub authorized_roots: &'a [PathBuf],
    pub cargo_verified: bool,
    pub live_cargo_version: &'a str,
    pub allowed_global_trees: &'a [PathBuf],
    pub live_global_env: Option<&'a GlobalCacheEnv>,
    pub cancel: Option<&'a dyn Fn() -> bool>,
}

fn static_code(code: &str) -> &'static str {
    match code {
        "PROTECTED" => "PROTECTED",
        "BUILD_IN_PROGRESS" => "BUILD_IN_PROGRESS",
        "BUILD_STATE_UNKNOWN" => "BUILD_STATE_UNKNOWN",
        "DIR_CHANGED" => "DIR_CHANGED",
        "PATH_NOT_ALLOWED" => "PATH_NOT_ALLOWED",
        "PERMISSION_DENIED" => "PERMISSION_DENIED",
        "CLEANUP_PLAN_INVALID_ITEM" => "CLEANUP_PLAN_INVALID_ITEM",
        "EMPTY_SELECTION" => "EMPTY_SELECTION",
        "MIXED_HIGH_RISK_PLAN" => "MIXED_HIGH_RISK_PLAN",
        "MIXED_WORKTREE_ACTIONS" => "MIXED_WORKTREE_ACTIONS",
        "PRUNE_REQUIRES_REPO_SELECTION" => "PRUNE_REQUIRES_REPO_SELECTION",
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
        "COVERED_BY_PARENT" => "COVERED_BY_PARENT",
        "COMMAND_NOT_ALLOWED" => "COMMAND_NOT_ALLOWED",
        "COMMAND_FAILED" => "COMMAND_FAILED",
        "TIMEOUT" => "TIMEOUT",
        "MOUNT_UNAVAILABLE" => "MOUNT_UNAVAILABLE",
        "PATH_STILL_EXISTS" => "PATH_STILL_EXISTS",
        "PARENT_UNAVAILABLE" => "PARENT_UNAVAILABLE",
        "NOT_PRUNABLE" => "NOT_PRUNABLE",
        "BRANCH_CHANGED" => "BRANCH_CHANGED",
        "VERIFY_FAILED" => "VERIFY_FAILED",
        "GIT_REMOVE_FAILED" => "GIT_REMOVE_FAILED",
        "GIT_PRUNE_FAILED" => "GIT_PRUNE_FAILED",
        "CANCELLED_UNCERTAIN" => "CANCELLED_UNCERTAIN",
        _ => "PROTECTED",
    }
}

fn metadata_check_paths(
    manifest_path: &str,
    workspace_root: &str,
    target_dir: &str,
    build_dir: &str,
    expected_pin: Option<&str>,
    cache: &mut MetadataCache,
    cancel: Option<&dyn Fn() -> bool>,
) -> Result<(), PlanSkipReason> {
    let key = manifest_path.to_string();
    if !cache.contains_key(&key) {
        let manifest = Path::new(manifest_path);
        if !manifest.is_absolute() || !manifest.is_file() {
            return Err(PlanSkipReason::new(
                "DIR_CHANGED",
                "Cargo.toml 不存在或路径无效",
            ));
        }
        let cwd = manifest
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_else(|| Path::new(workspace_root).to_path_buf());
        let base = probe_project_cancellable(&cwd, manifest, cancel);
        cache.insert(key.clone(), base);
    }
    let base = &cache[&key];
    if let Some(err) = &base.error {
        return Err(PlanSkipReason::new(
            "BUILD_STATE_UNKNOWN",
            format!("无法重新确认 Cargo 构建目录：{err}"),
        ));
    }
    let target = base.target_dir.as_ref().map(|p| display_path(p));
    let build = base.build_dir.as_ref().map(|p| display_path(p));
    let workspace = display_path(&base.workspace_root);
    if target.as_deref() != Some(target_dir)
        || build.as_deref() != Some(build_dir)
        || workspace != workspace_root
    {
        return Err(PlanSkipReason::new(
            "DIR_CHANGED",
            "Cargo 配置的构建目录已变化，需要重新扫描",
        ));
    }
    if base.pin_key.as_deref() != expected_pin {
        return Err(PlanSkipReason::new(
            "DIR_CHANGED",
            "项目工具链配置（rust-toolchain）或本机可用工具链已变化，需要重新扫描",
        ));
    }
    Ok(())
}

fn metadata_check(
    candidate: &Candidate,
    opts: &RevalidateOptions<'_>,
    cache: &mut MetadataCache,
) -> Result<(), PlanSkipReason> {
    metadata_check_paths(
        &candidate.manifest_path,
        &candidate.workspace_root,
        &candidate.target_dir,
        &candidate.build_dir,
        candidate.toolchain_pin.as_deref(),
        cache,
        opts.cancel,
    )
}

/// Verify every Cargo lock file captured at scan time is still present with
/// the same identity, no extra lock appeared, and none is held by a build.
/// Lock files live in the build profile dir and/or target profile dir.
fn lock_check_generic(
    locks: &[LockSnapshot],
    build_dir: &str,
    target_dir: &str,
) -> Result<(), PlanSkipReason> {
    if locks.is_empty() {
        return Err(PlanSkipReason::new(
            "BUILD_STATE_UNKNOWN",
            "缺少 Cargo 构建锁快照",
        ));
    }
    let mut by_dir: std::collections::BTreeMap<String, Vec<&LockSnapshot>> =
        std::collections::BTreeMap::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut has_build_lock = false;
    let mut has_target_lock = false;
    for lock in locks {
        if !seen_paths.insert(lock.path.clone()) {
            return Err(PlanSkipReason::new(
                "BUILD_STATE_UNKNOWN",
                "Cargo 构建锁快照重复",
            ));
        }
        let path = Path::new(&lock.path);
        let Some(parent) = path.parent() else {
            return Err(PlanSkipReason::new("DIR_CHANGED", "构建锁路径异常"));
        };
        let parent_str = display_path(parent);
        let under_build = parent_str != build_dir && path_within_roots(parent, &[PathBuf::from(build_dir)]);
        let under_target =
            parent_str != target_dir && path_within_roots(parent, &[PathBuf::from(target_dir)]);
        if !under_build && !under_target {
            return Err(PlanSkipReason::new("DIR_CHANGED", "构建锁路径异常"));
        }
        if under_build {
            has_build_lock = true;
        }
        if under_target {
            has_target_lock = true;
        }
        by_dir.entry(parent_str).or_default().push(lock);
    }
    if !has_build_lock || (build_dir != target_dir && !has_target_lock) {
        return Err(PlanSkipReason::new(
            "BUILD_STATE_UNKNOWN",
            "构建锁快照不完整，无法确认构建状态",
        ));
    }
    for (dir, expected) in by_dir {
        match probe_cargo_locks(Path::new(&dir)) {
            CargoLockState::Building => {
                return Err(PlanSkipReason::new(
                    "BUILD_IN_PROGRESS",
                    "目标正在构建中",
                ));
            }
            CargoLockState::Unknown(message) => {
                return Err(PlanSkipReason::new(
                    "BUILD_STATE_UNKNOWN",
                    format!("无法确认构建状态：{message}"),
                ));
            }
            CargoLockState::Idle(current) => {
                let mut current_set: Vec<(String, crate::types::FileIdentity)> = current
                    .into_iter()
                    .map(|(p, id)| (display_path(&p), id))
                    .collect();
                current_set.sort_by(|a, b| a.0.cmp(&b.0));
                let mut expected_set: Vec<(String, crate::types::FileIdentity)> = expected
                    .into_iter()
                    .map(|l| (l.path.clone(), l.identity.clone()))
                    .collect();
                expected_set.sort_by(|a, b| a.0.cmp(&b.0));
                if current_set != expected_set {
                    return Err(PlanSkipReason::new(
                        "BUILD_STATE_UNKNOWN",
                        "Cargo 构建锁集合或文件身份已变化",
                    ));
                }
            }
        }
    }
    Ok(())
}

fn lock_check(candidate: &Candidate, expected_profile_dir: &str) -> Result<(), PlanSkipReason> {
    if Path::new(&candidate.profile_dir).to_str() != Some(expected_profile_dir) {
        return Err(PlanSkipReason::new("DIR_CHANGED", "Profile 目录不一致"));
    }
    lock_check_generic(
        &candidate.locks,
        &candidate.build_dir,
        &candidate.target_dir,
    )
}

fn live_cargo_ok(opts: &RevalidateOptions<'_>, candidate_version: &str) -> bool {
    opts.cargo_verified
        && is_verified_cargo_version(candidate_version)
        && !opts.live_cargo_version.is_empty()
        && is_verified_cargo_version(opts.live_cargo_version)
}

/// Full revalidation of one Rust incremental candidate.
pub fn revalidate_candidate(
    candidate: &Candidate,
    opts: &RevalidateOptions<'_>,
    cache: &mut MetadataCache,
) -> Result<(), PlanSkipReason> {
    let profile_dir = Path::new(&candidate.profile_dir);
    let unit_path = Path::new(&candidate.unit_path);
    if !path_within_roots(profile_dir, opts.authorized_roots)
        || !path_within_roots(unit_path, opts.authorized_roots)
        || !path_within_roots(Path::new(&candidate.target_dir), opts.authorized_roots)
        || !path_within_roots(Path::new(&candidate.build_dir), opts.authorized_roots)
    {
        return Err(PlanSkipReason::new(
            "PATH_NOT_ALLOWED",
            "目标已不在授权扫描范围内",
        ));
    }
    if !profile_dir.starts_with(Path::new(&candidate.build_dir))
        || profile_dir == Path::new(&candidate.build_dir)
    {
        return Err(PlanSkipReason::new(
            "DIR_CHANGED",
            "Profile 目录不在构建目录内",
        ));
    }
    if let Some(reason) = opts.policy.candidate_block_reason(profile_dir, unit_path) {
        return Err(PlanSkipReason::new(
            "PROTECTED",
            format!("命中保护规则：{reason}"),
        ));
    }
    if let Some(project_dir) = Path::new(&candidate.manifest_path).parent() {
        if let Some(reason) = opts.policy.is_protected(project_dir) {
            return Err(PlanSkipReason::new(
                "PROTECTED",
                format!("命中保护规则：{reason}"),
            ));
        }
    }
    if !live_cargo_ok(opts, &candidate.cargo_version) {
        return Err(PlanSkipReason::new(
            "BUILD_STATE_UNKNOWN",
            "未验证的 Cargo 版本，暂不开放清理",
        ));
    }
    metadata_check(candidate, opts, cache)?;
    lock_check(candidate, &candidate.profile_dir)?;
    match unit_snapshot(unit_path) {
        Ok(snapshot) => {
            if !unit_snapshots_match(&snapshot, &candidate.snapshot) {
                return Err(PlanSkipReason::new(
                    "DIR_CHANGED",
                    "增量缓存内容已变化，需要重新扫描",
                ));
            }
        }
        Err(e) => {
            return Err(PlanSkipReason::new(
                "DIR_CHANGED",
                format!("增量缓存结构已变化：{}", e.message),
            ));
        }
    }
    Ok(())
}

/// Revalidate one ecosystem / Rust profile asset candidate.
pub fn revalidate_asset(
    candidate: &AssetCandidate,
    opts: &RevalidateOptions<'_>,
    cache: &mut MetadataCache,
) -> Result<(), PlanSkipReason> {
    if !candidate.cleanable {
        return Err(PlanSkipReason::new(
            "PROTECTED",
            "该资产在扫描时已被标记为不可清理",
        ));
    }
    if let Some(action) = &candidate.command_action {
        let Some(cache_path) = &candidate.command_cache_path else {
            return Err(PlanSkipReason::new("DIR_CHANGED", "官方命令目标路径缺失"));
        };
        let Some(env) = opts.live_global_env else {
            return Err(PlanSkipReason::new(
                "BUILD_STATE_UNKNOWN",
                "无法确认工具缓存路径",
            ));
        };
        if let Err(reason) = validate_command_path(action, cache_path, env) {
            return Err(PlanSkipReason::new("DIR_CHANGED", reason));
        }
        let cache_path_ref = Path::new(cache_path);
        if let Some(reason) = opts.policy.is_protected(cache_path_ref) {
            return Err(PlanSkipReason::new(
                "PROTECTED",
                format!("命中保护规则：{reason}"),
            ));
        }
        if opts.policy.is_excluded(cache_path_ref) {
            return Err(PlanSkipReason::new("PROTECTED", "路径已被排除"));
        }
        return Ok(());
    }
    if candidate.kind == "rust_profile_artifacts" || candidate.kind == "rust_build_artifacts" {
        rust_profile_asset_prechecks(candidate, opts, cache)?;
        if candidate.kind == "rust_profile_artifacts" {
            revalidate_asset_tree(
                candidate,
                opts.policy,
                opts.authorized_roots,
                opts.allowed_global_trees,
            )
            .map_err(|(code, reason)| PlanSkipReason::new(static_code(&code), reason))?;
            return Ok(());
        }
        crate::rustunits::revalidate_unit_artifact_candidate(
            candidate,
            opts.policy,
            opts.authorized_roots,
            opts.cancel,
        )
        .map(|_| ())
        .map_err(|(code, reason)| PlanSkipReason::new(static_code(&code), reason))?;
        return Ok(());
    }
    // Tree-based project / global asset.
    if candidate.scope == "project" {
        if let Some(pid_root) = candidate.targets.first() {
            if !path_within_roots(Path::new(&pid_root.path), opts.authorized_roots) {
                return Err(PlanSkipReason::new(
                    "PATH_NOT_ALLOWED",
                    "目标不在授权扫描范围",
                ));
            }
        }
    }
    // Re-check Git tracking right before planning/execution for regenerable
    // dependencies: a file can become tracked after the scan that produced the
    // candidate.
    if candidate.kind == "node_modules" {
        if let Some(project_dir) = Path::new(&candidate.path).parent() {
            match crate::ecosystem::node_modules_git_state(project_dir, opts.cancel) {
                crate::ecosystem::NodeModulesGitState::Tracked => {
                    return Err(PlanSkipReason::new(
                        "PROTECTED",
                        "node_modules 现已被 Git 跟踪，禁止清理",
                    ));
                }
                crate::ecosystem::NodeModulesGitState::Unknown => {
                    return Err(PlanSkipReason::new(
                        "BUILD_STATE_UNKNOWN",
                        "无法确认 node_modules 的 Git 跟踪状态",
                    ));
                }
                crate::ecosystem::NodeModulesGitState::NotRepo
                | crate::ecosystem::NodeModulesGitState::Untracked => {}
            }
        }
    }
    revalidate_asset_tree(
        candidate,
        opts.policy,
        opts.authorized_roots,
        opts.allowed_global_trees,
    )
    .map_err(|(code, reason)| PlanSkipReason::new(static_code(&code), reason))?;
    Ok(())
}

/// Shared pre-checks for Rust profile-level assets (`rust_profile_artifacts`
/// whole-bundle cleanup and `rust_build_artifacts` unit-level cleanup):
/// authorization, Cargo version/toolchain pin, protection policy and build
/// lock state.
fn rust_profile_asset_prechecks(
    candidate: &AssetCandidate,
    opts: &RevalidateOptions<'_>,
    cache: &mut MetadataCache,
) -> Result<(), PlanSkipReason> {
    if candidate.kind == "rust_profile_artifacts" || candidate.kind == "rust_build_artifacts" {
        let profile_dir = Path::new(&candidate.path);
        let (Some(manifest_path), Some(workspace_root), Some(target_dir), Some(build_dir)) = (
            candidate.manifest_path.as_deref(),
            candidate.workspace_root.as_deref(),
            candidate.target_dir.as_deref(),
            candidate.build_dir.as_deref(),
        ) else {
            return Err(PlanSkipReason::new(
                "DIR_CHANGED",
                "Rust Profile 资产缺少 Cargo 目录证据",
            ));
        };
        if candidate.scope != "project" {
            return Err(PlanSkipReason::new(
                "PATH_NOT_ALLOWED",
                "Rust Profile 资产范围异常",
            ));
        }
        if !path_within_roots(profile_dir, opts.authorized_roots)
            || !path_within_roots(Path::new(build_dir), opts.authorized_roots)
            || !path_within_roots(Path::new(target_dir), opts.authorized_roots)
        {
            return Err(PlanSkipReason::new(
                "PATH_NOT_ALLOWED",
                "Rust Profile 目录不在授权范围",
            ));
        }
        if !profile_dir.starts_with(Path::new(build_dir)) || profile_dir == Path::new(build_dir) {
            return Err(PlanSkipReason::new(
                "DIR_CHANGED",
                "Profile 目录不在构建目录内",
            ));
        }
        if !live_cargo_ok(opts, candidate.cargo_version.as_deref().unwrap_or("")) {
            return Err(PlanSkipReason::new(
                "BUILD_STATE_UNKNOWN",
                "未验证的 Cargo 版本，暂不开放清理",
            ));
        }
        metadata_check_paths(
            manifest_path,
            workspace_root,
            target_dir,
            build_dir,
            candidate.toolchain_pin.as_deref(),
            cache,
            opts.cancel,
        )?;
        if let Some(reason) = opts.policy.candidate_block_reason(profile_dir, profile_dir) {
            return Err(PlanSkipReason::new(
                "PROTECTED",
                format!("命中保护规则：{reason}"),
            ));
        }
        if let Some(project_dir) = Path::new(manifest_path).parent() {
            if let Some(reason) = opts.policy.is_protected(project_dir) {
                return Err(PlanSkipReason::new(
                    "PROTECTED",
                    format!("命中保护规则：{reason}"),
                ));
            }
        }
        if candidate.locks.is_empty() && candidate.lock.is_none() {
            return Err(PlanSkipReason::new(
                "BUILD_STATE_UNKNOWN",
                "缺少 Cargo 构建锁快照",
            ));
        }
        lock_check_generic(&candidate.locks, build_dir, target_dir)?;
        Ok(())
    } else {
        Err(PlanSkipReason::new("PROTECTED", "资产类型不匹配"))
    }
}

/// Revalidate an asset for plan creation / execution and return the candidate
/// actually allowed to execute (may be narrowed for build-unit artifacts).
pub fn revalidate_asset_for_plan(
    candidate: &AssetCandidate,
    opts: &RevalidateOptions<'_>,
    cache: &mut MetadataCache,
) -> Result<AssetCandidate, PlanSkipReason> {
    if !candidate.cleanable {
        return Err(PlanSkipReason::new(
            "PROTECTED",
            "该资产在扫描时已被标记为不可清理",
        ));
    }
    if candidate.kind == "rust_build_artifacts" {
        rust_profile_asset_prechecks(candidate, opts, cache)?;
        let pruned = crate::rustunits::revalidate_unit_artifact_candidate(
            candidate,
            opts.policy,
            opts.authorized_roots,
            opts.cancel,
        )
        .map_err(|(code, reason)| PlanSkipReason::new(static_code(&code), reason))?;
        return Ok(pruned);
    }
    revalidate_asset(candidate, opts, cache)?;
    Ok(candidate.clone())
}

pub struct CreatePlanInput<'a> {
    pub plan_id: &'a str,
    pub scan_id: &'a str,
    pub generation: u64,
    pub confirm_token: &'a str,
    pub selected_ids: &'a [String],
    pub candidates: &'a HashMap<String, Candidate>,
    pub asset_candidates: &'a HashMap<String, AssetCandidate>,
    pub worktrees: &'a [WorktreeInfo],
    pub policy: &'a ProtectionPolicy,
    pub authorized_roots: &'a [PathBuf],
    pub now_ms: i64,
    pub ttl_ms: i64,
    pub cargo_verified: bool,
    pub live_cargo_version: &'a str,
    pub allowed_global_trees: &'a [PathBuf],
    pub live_global_env: Option<&'a GlobalCacheEnv>,
}

fn check_worktree_prune_selection(
    worktrees: &[WorktreeInfo],
    selected_prune: &HashSet<String>,
) -> HashMap<String, String> {
    // For every repo with any selected prune id, every prunable registration
    // in that repo must also be selected (repo-level explicit confirmation).
    let mut missing_repos: HashMap<String, String> = HashMap::new();
    for info in worktrees {
        if !info.prunable {
            continue;
        }
        let selected_repo = selected_prune
            .iter()
            .filter_map(|id| worktrees.iter().find(|w| &w.id == id))
            .any(|w| w.repo_root == info.repo_root);
        if selected_repo && !selected_prune.contains(&info.id) {
            missing_repos.insert(
                info.repo_root.clone(),
                format!(
                    "仓库 {} 还有未选择的失效注册（{}），prune 只能按仓库整体确认",
                    info.repo_name, info.path
                ),
            );
        }
    }
    missing_repos
}

pub fn create_plan(input: &CreatePlanInput<'_>) -> Result<Plan, PlanError> {
    if input.selected_ids.is_empty() {
        return Err(PlanError::new("EMPTY_SELECTION", "未选择任何清理对象"));
    }
    let opts = RevalidateOptions {
        policy: input.policy,
        authorized_roots: input.authorized_roots,
        cargo_verified: input.cargo_verified,
        live_cargo_version: input.live_cargo_version,
        allowed_global_trees: input.allowed_global_trees,
        live_global_env: input.live_global_env,
        cancel: None,
    };
    let mut seen: HashSet<&str> = HashSet::new();
    let mut rust_ids: Vec<&str> = Vec::new();
    let mut asset_ids: Vec<&str> = Vec::new();
    let mut remove_wt_ids: Vec<&str> = Vec::new();
    let mut prune_wt_ids: Vec<&str> = Vec::new();
    for raw_id in input.selected_ids {
        if !seen.insert(raw_id.as_str()) {
            continue;
        }
        if let Some(id) = raw_id.strip_prefix("wt:") {
            remove_wt_ids.push(id);
        } else if let Some(id) = raw_id.strip_prefix("wtp:") {
            prune_wt_ids.push(id);
        } else if input.candidates.contains_key(raw_id) {
            rust_ids.push(raw_id);
        } else if input.asset_candidates.contains_key(raw_id) {
            asset_ids.push(raw_id);
        } else {
            return Err(PlanError::new(
                "CLEANUP_PLAN_INVALID_ITEM",
                format!("候选对象不存在或已失效：{raw_id}"),
            ));
        }
    }
    let has_worktree_actions = !remove_wt_ids.is_empty() || !prune_wt_ids.is_empty();
    let has_file_actions = !rust_ids.is_empty() || !asset_ids.is_empty();
    if has_worktree_actions && has_file_actions {
        return Err(PlanError::new(
            "MIXED_HIGH_RISK_PLAN",
            "工作树移除与普通缓存清理必须分开生成计划并分别确认",
        ));
    }
    if !remove_wt_ids.is_empty() && !prune_wt_ids.is_empty() {
        return Err(PlanError::new(
            "MIXED_WORKTREE_ACTIONS",
            "工作树移除与失效注册清理请分开生成计划",
        ));
    }

    let mut cache: MetadataCache = HashMap::new();
    let mut items: Vec<PlanItem> = Vec::new();
    let mut asset_items = Vec::new();
    let mut worktree_items: Vec<WorktreeRemovalItem> = Vec::new();
    let mut skipped: Vec<PlanSkip> = Vec::new();
    let mut freed_bytes = 0u64;

    let push_skip = |skipped: &mut Vec<PlanSkip>,
                     id: &str,
                     project_name: &str,
                     path: &str,
                     code: &str,
                     reason: &str| {
        skipped.push(PlanSkip {
            candidate_id: id.to_string(),
            project_name: project_name.to_string(),
            path: path.to_string(),
            reason_code: static_code(code).to_string(),
            reason: reason.to_string(),
        });
    };

    if has_worktree_actions {
        if !remove_wt_ids.is_empty() {
            for id in remove_wt_ids {
                let Some(info) = input.worktrees.iter().find(|w| w.id == id) else {
                    return Err(PlanError::new(
                        "CLEANUP_PLAN_INVALID_ITEM",
                        "工作树不存在或已失效，请重新扫描",
                    ));
                };
                match removal_item_from_info(info, input.authorized_roots, input.policy) {
                    Ok(item) => {
                        freed_bytes = freed_bytes.saturating_add(item.reclaimable_bytes);
                        worktree_items.push(item);
                    }
                    Err(check) => {
                        push_skip(
                            &mut skipped,
                            &format!("wt:{id}"),
                            &info.name,
                            &info.path,
                            &check.reason_code,
                            &check.reason,
                        );
                    }
                }
            }
        } else {
            let selected: HashSet<String> = prune_wt_ids.iter().map(|s| s.to_string()).collect();
            let missing_repos = check_worktree_prune_selection(input.worktrees, &selected);
            for id in prune_wt_ids {
                let Some(info) = input.worktrees.iter().find(|w| w.id == id) else {
                    return Err(PlanError::new(
                        "CLEANUP_PLAN_INVALID_ITEM",
                        "失效注册记录不存在或已失效，请重新扫描",
                    ));
                };
                if let Some(reason) = missing_repos.get(&info.repo_root) {
                    push_skip(
                        &mut skipped,
                        &format!("wtp:{id}"),
                        &info.repo_name,
                        &info.path,
                        "PRUNE_REQUIRES_REPO_SELECTION",
                        reason,
                    );
                    continue;
                }
                match prune_item_from_info(info, input.authorized_roots, input.policy) {
                    Ok(item) => worktree_items.push(item),
                    Err(check) => push_skip(
                        &mut skipped,
                        &format!("wtp:{id}"),
                        &info.repo_name,
                        &info.path,
                        &check.reason_code,
                        &check.reason,
                    ),
                }
            }
        }
    } else {
        // ---- file / cache items ----
        // Overlap resolution against selected asset target paths: selecting a
        // parent never bypasses protection because each target snapshot was
        // validated at scan time and is revalidated below; child items are
        // skipped to avoid double deletion/accounting.
        let mut selected_target_paths: Vec<PathBuf> = Vec::new();
        for id in &asset_ids {
            if let Some(a) = input.asset_candidates.get(*id) {
                for t in &a.targets {
                    selected_target_paths.push(PathBuf::from(&t.path));
                }
            }
        }
        let is_covered = |p: &Path| -> bool {
            selected_target_paths
                .iter()
                .any(|parent| p != parent && p.starts_with(parent))
        };
        for id in rust_ids {
            let candidate = &input.candidates[id];
            if is_covered(Path::new(&candidate.unit_path)) {
                push_skip(
                    &mut skipped,
                    &candidate.id,
                    &candidate.project_name,
                    &candidate.unit_path,
                    "COVERED_BY_PARENT",
                    "目标已被更上层所选清理对象覆盖，已跳过以避免重复删除",
                );
                continue;
            }
            match revalidate_candidate(candidate, &opts, &mut cache) {
                Ok(()) => {
                    freed_bytes = freed_bytes.saturating_add(candidate.reclaimable_bytes);
                    items.push(PlanItem {
                        candidate: candidate.clone(),
                    });
                }
                Err(skip) => push_skip(
                    &mut skipped,
                    &candidate.id,
                    &candidate.project_name,
                    &candidate.unit_path,
                    skip.code,
                    &skip.reason,
                ),
            }
        }
        for id in asset_ids {
            let candidate = &input.asset_candidates[id];
            let covered = candidate
                .targets
                .iter()
                .all(|t| is_covered(Path::new(&t.path)));
            if covered && !candidate.targets.is_empty() {
                push_skip(
                    &mut skipped,
                    &candidate.id,
                    &candidate.project_name,
                    &candidate.path,
                    "COVERED_BY_PARENT",
                    "目标已被更上层所选清理对象覆盖，已跳过以避免重复删除",
                );
                continue;
            }
            match revalidate_asset_for_plan(candidate, &opts, &mut cache) {
                Ok(pruned) => {
                    freed_bytes = freed_bytes.saturating_add(pruned.reclaimable_bytes);
                    asset_items.push(crate::types::AssetPlanItem { candidate: pruned });
                }
                Err(skip) => push_skip(
                    &mut skipped,
                    &candidate.id,
                    &candidate.project_name,
                    &candidate.path,
                    skip.code,
                    &skip.reason,
                ),
            }
        }
    }

    let item_count = items.len() + asset_items.len() + worktree_items.len();
    if item_count == 0 {
        let first = skipped
            .first()
            .map(|s| static_code(&s.reason_code))
            .unwrap_or("EMPTY_SELECTION");
        let message = skipped
            .first()
            .map(|s| s.reason.clone())
            .unwrap_or_else(|| "所选对象当前不可清理".to_string());
        return Err(PlanError::new(first, message));
    }
    Ok(Plan {
        id: input.plan_id.to_string(),
        scan_id: input.scan_id.to_string(),
        generation: input.generation,
        created_at_ms: input.now_ms,
        expires_at_ms: input.now_ms.saturating_add(input.ttl_ms),
        confirm_token: input.confirm_token.to_string(),
        totals: PlanTotals {
            item_count,
            freed_bytes,
        },
        items,
        asset_items,
        worktree_items,
        skipped,
        state: PlanState::Pending,
    })
}

/// In-memory plan registry enforcing one-shot execution and expiry.
pub struct PlanStore {
    plans: HashMap<String, Plan>,
    max: usize,
}

impl Default for PlanStore {
    fn default() -> Self {
        Self::new()
    }
}

impl PlanStore {
    pub fn new() -> Self {
        Self {
            plans: HashMap::new(),
            max: 20,
        }
    }

    pub fn insert(&mut self, plan: Plan) {
        if self.plans.len() >= self.max && !self.plans.contains_key(&plan.id) {
            if let Some(oldest) = self
                .plans
                .values()
                .min_by_key(|p| p.created_at_ms)
                .map(|p| p.id.clone())
            {
                self.plans.remove(&oldest);
            }
        }
        self.plans.insert(plan.id.clone(), plan);
    }

    pub fn get(&self, id: &str) -> Option<&Plan> {
        self.plans.get(id)
    }

    pub fn remove(&mut self, id: &str) {
        self.plans.remove(id);
    }

    pub fn begin_execute(&mut self, id: &str, token: &str, now_ms: i64) -> Result<Plan, PlanError> {
        let Some(plan) = self.plans.get_mut(id) else {
            return Err(PlanError::new(
                "PLAN_EXPIRED",
                "清理计划不存在或已失效，请重新扫描后生成计划",
            ));
        };
        if plan.state == PlanState::Pending && now_ms > plan.expires_at_ms {
            plan.state = PlanState::Expired;
        }
        match plan.state {
            PlanState::Pending => {}
            PlanState::Expired => {
                return Err(PlanError::new(
                    "PLAN_EXPIRED",
                    "清理计划已过期，请重新扫描后生成计划",
                ));
            }
            _ => {
                return Err(PlanError::new(
                    "PLAN_ALREADY_EXECUTED",
                    "该计划已执行，不能重复执行",
                ));
            }
        }
        if token != plan.confirm_token {
            return Err(PlanError::new("INVALID_INPUT", "确认凭据不匹配"));
        }
        let snapshot = plan.clone();
        plan.state = PlanState::Running;
        Ok(snapshot)
    }

    pub fn finish(&mut self, id: &str, status: PlanState) {
        if let Some(plan) = self.plans.get_mut(id) {
            plan.state = status;
        }
    }

    pub fn mark_interrupted(&mut self) {
        for plan in self.plans.values_mut() {
            if plan.state == PlanState::Running {
                plan.state = PlanState::RecoveryRequired;
            }
        }
    }
}
