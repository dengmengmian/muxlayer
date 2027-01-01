//! Git worktree safe removal and stale-registration pruning (R2-B).
//!
//! Removal uses the official `git worktree remove <path>` command without
//! `--force`. Every candidate is re-inspected immediately before the command:
//! integration must be proven by commit ancestry, the worktree must be clean,
//! have zero ignored entries (Git would delete ignored files even without
//! `--force`), be unlocked, on a branch, not detached, not main, not building,
//! and not used by a known active MuxLayer-managed agent task. Branches are
//! never deleted. Prune is repo-level only and requires every prunable entry
//! of that repository to qualify and be explicitly selected.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use crate::fs_safety::{probe_lock, LockState};
use crate::protection::ProtectionPolicy;
use crate::rustmod::{display_path, path_within_roots};
use crate::types::{OutcomeStatus, WorktreeInfo, WorktreeRemovalItem};
use crate::worktree::{discover_worktrees, parse_worktree_records, run_git_command, RawWorktree};

const REMOVE_TIMEOUT_MS: u64 = 60_000;
const PRUNE_TIMEOUT_MS: u64 = 30_000;

pub const MANAGED_QUERY_SENTINEL: &str = "__managed_query_known__";

#[derive(Debug, Clone)]
pub struct RemovalCheck {
    pub status: OutcomeStatus,
    pub reason_code: String,
    pub reason: String,
}

impl RemovalCheck {
    fn block(code: &str, reason: impl Into<String>) -> Self {
        Self {
            status: OutcomeStatus::Skipped,
            reason_code: code.to_string(),
            reason: reason.into(),
        }
    }
}

pub fn managed_query_known(active_tasks: &[(PathBuf, String)]) -> bool {
    active_tasks
        .iter()
        .any(|(_, l)| l == MANAGED_QUERY_SENTINEL)
}

/// Active MuxLayer-managed task state for a worktree path.
/// External agents outside MuxLayer are always reported as unknown, never as
/// "no activity".
pub fn active_state_for(path: &Path, active_tasks: &[(PathBuf, String)]) -> (String, String) {
    let wt = crate::protection::lexical_normalize(path);
    for (task_path, label) in active_tasks {
        if label == MANAGED_QUERY_SENTINEL {
            continue;
        }
        let tp = crate::protection::lexical_normalize(task_path);
        let related = path_within_roots(&wt, std::slice::from_ref(&tp))
            || path_within_roots(&tp, std::slice::from_ref(&wt));
        if related {
            return ("active".to_string(), format!("active:{}", label));
        }
    }
    if managed_query_known(active_tasks) {
        ("managed_idle".to_string(), "none_managed".to_string())
    } else {
        ("unknown".to_string(), "unknown".to_string())
    }
}

fn path_is_missing(path: &Path) -> bool {
    match fs::symlink_metadata(path) {
        Err(e) => e.kind() == std::io::ErrorKind::NotFound,
        Ok(_) => false,
    }
}

fn unavailable_mount_path(path: &Path) -> bool {
    let lower = path.to_string_lossy().to_ascii_lowercase();
    lower == "/volumes" || lower.starts_with("/volumes/") || lower.starts_with("/net/")
}

fn parent_within_roots(path: &Path, roots: &[PathBuf]) -> bool {
    let Some(parent) = path.parent() else {
        return false;
    };
    if !parent.is_dir() {
        return false;
    }
    let canon_parent = fs::canonicalize(parent).unwrap_or_else(|_| parent.to_path_buf());
    roots.iter().any(|r| canon_parent.starts_with(r))
}

/// Validate removal eligibility from scan/live data.
#[allow(clippy::too_many_arguments)]
pub fn check_removable_info(
    path: &Path,
    repo_root: &Path,
    roots: &[PathBuf],
    policy: &ProtectionPolicy,
    is_main: bool,
    locked: bool,
    detached: bool,
    prunable: bool,
    outside_roots: bool,
    accessible: bool,
    git_status_unknown: bool,
    dirty: u32,
    staged: u32,
    untracked: u32,
    conflicted: u32,
    ignored_protected_count: usize,
    ignored_unknown_count: usize,
    integration: crate::types::IntegrationLevel,
    active_state: &str,
    building: bool,
    branch_present: bool,
    has_submodule: bool,
) -> Result<(), RemovalCheck> {
    use crate::types::IntegrationLevel::*;
    if is_main {
        return Err(RemovalCheck::block("PROTECTED", "主工作树不能移除"));
    }
    if has_submodule {
        return Err(RemovalCheck::block(
            "PROTECTED",
            "工作树包含 Git submodule（内部 ignored/未提交内容无法由顶层状态确认），禁止自动移除",
        ));
    }
    if locked {
        return Err(RemovalCheck::block("PROTECTED", "工作树已被锁定"));
    }
    if detached || !branch_present {
        return Err(RemovalCheck::block(
            "PROTECTED",
            "分离 HEAD 或无分支信息，不能移除",
        ));
    }
    if prunable {
        return Err(RemovalCheck::block(
            "PROTECTED",
            "失效的 Worktree 注册记录，不适用移除；请使用注册清理",
        ));
    }
    if outside_roots || !path_within_roots(path, roots) {
        return Err(RemovalCheck::block(
            "PATH_NOT_ALLOWED",
            "工作树不在授权扫描范围",
        ));
    }
    if !path_within_roots(repo_root, roots) {
        return Err(RemovalCheck::block(
            "PATH_NOT_ALLOWED",
            "主仓库不在授权扫描范围",
        ));
    }
    if let Some(reason) = policy.is_protected(path) {
        return Err(RemovalCheck::block(
            "PROTECTED",
            format!("命中保护规则：{reason}"),
        ));
    }
    if let Some(reason) = policy.is_protected(repo_root) {
        return Err(RemovalCheck::block(
            "PROTECTED",
            format!("主仓库命中保护规则：{reason}"),
        ));
    }
    if policy.is_excluded(path) {
        return Err(RemovalCheck::block("PROTECTED", "路径已被排除"));
    }
    if policy.is_excluded(repo_root) {
        return Err(RemovalCheck::block("PROTECTED", "主仓库路径已被排除"));
    }
    if !accessible {
        return Err(RemovalCheck::block("PROTECTED", "工作树目录不可访问"));
    }
    if git_status_unknown {
        return Err(RemovalCheck::block(
            "GIT_STATUS_UNKNOWN",
            "无法确认 Git 状态",
        ));
    }
    if conflicted > 0 {
        return Err(RemovalCheck::block("DIRTY", "存在冲突文件"));
    }
    if dirty > 0 || staged > 0 {
        return Err(RemovalCheck::block("DIRTY", "存在未提交或已暂存修改"));
    }
    if untracked > 0 {
        return Err(RemovalCheck::block("UNTRACKED", "存在未跟踪文件"));
    }
    if ignored_protected_count > 0 {
        return Err(RemovalCheck::block(
            "IGNORED_PROTECTED",
            "存在受保护的 Git ignored 内容（.env、密钥或个人文件）；永久阻止移除，不会自动备份或移动",
        ));
    }
    if ignored_unknown_count > 0 {
        return Err(RemovalCheck::block(
            "IGNORED_UNKNOWN",
            "存在无法确认是否可再生的 Git ignored 内容；请检查这些文件后重新扫描",
        ));
    }
    // Verified regenerable ignored content (strictly reproducible caches and a
    // fully verified Cargo target tree) may be removed with the worktree; the
    // UI still suggests the explicit pre-clean flow first.
    if building {
        return Err(RemovalCheck::block("BUILD_IN_PROGRESS", "工作树正在构建"));
    }
    if active_state == "active" {
        return Err(RemovalCheck::block(
            "ACTIVE_TASK",
            "MuxLayer 已知活跃任务正在使用该工作树",
        ));
    }
    if active_state != "managed_idle" {
        return Err(RemovalCheck::block(
            "ACTIVE_UNKNOWN",
            "无法确认 MuxLayer 活跃任务状态，保守跳过",
        ));
    }
    match integration {
        Integrated => {}
        Suspect => {
            return Err(RemovalCheck::block(
                "SUSPECT_INTEGRATION",
                "疑似已集成（仅内容证据），需人工审查，不能自动移除",
            ))
        }
        Unmerged => return Err(RemovalCheck::block("UNMERGED", "存在未合并提交")),
        Unknown => {
            return Err(RemovalCheck::block(
                "INTEGRATION_UNKNOWN",
                "合并状态无法确认",
            ))
        }
        NotApplicable => return Err(RemovalCheck::block("PROTECTED", "主工作树不参与移除判断")),
    }
    Ok(())
}

/// Build a removal plan item from a scan WorktreeInfo. Blocked worktrees are
/// returned as `Err` with a user-facing reason.
pub fn removal_item_from_info(
    info: &WorktreeInfo,
    roots: &[PathBuf],
    policy: &ProtectionPolicy,
) -> Result<WorktreeRemovalItem, RemovalCheck> {
    check_removable_info(
        Path::new(&info.path),
        Path::new(&info.repo_root),
        roots,
        policy,
        info.is_main,
        info.locked,
        info.detached,
        info.prunable,
        info.outside_roots,
        info.accessible,
        info.git_status_unknown,
        info.dirty_count,
        info.staged_count,
        info.untracked_count,
        info.conflicted_count,
        info.ignored_protected
            .iter()
            .filter(|e| e.class == "protected")
            .count(),
        info.ignored_unknown_count,
        info.integration,
        &info.active_state,
        info.building,
        info.branch.is_some(),
        info.has_submodule,
    )?;
    if info.base_ref.is_none() {
        return Err(RemovalCheck::block(
            "BASE_UNKNOWN",
            "无法确定基准分支，不能自动移除",
        ));
    }
    if info.head.is_none() {
        return Err(RemovalCheck::block("HEAD_UNKNOWN", "无法确认 HEAD"));
    }
    Ok(WorktreeRemovalItem {
        worktree_id: info.id.clone(),
        action: "remove".to_string(),
        project_id: info.project_id.clone(),
        repo_root: info.repo_root.clone(),
        repo_name: info.repo_name.clone(),
        path: info.path.clone(),
        name: info.name.clone(),
        branch: info.branch.clone(),
        branch_full: info.branch_full.clone(),
        head: info.head.clone(),
        base_ref: info.base_ref.clone(),
        integration_evidence: info.integration_evidence.clone(),
        git_dir: info.git_dir.clone(),
        common_git_dir: info.common_git_dir.clone(),
        total_bytes: info.total_bytes,
        reclaimable_bytes: info.total_bytes,
        active_state: info.active_state.clone(),
        branch_preserved: true,
        verified_regen_roots: info.verified_regen_roots.clone(),
    })
}

/// Exclusive primary operation state for one worktree record. This is the
/// single source of truth for UI filters, metrics and `ScanTotals`; secondary
/// tags (dirty, locked, ignored classes, detached, ...) remain non-exclusive.
pub fn worktree_removable_state(
    info: &WorktreeInfo,
    roots: &[PathBuf],
    policy: &ProtectionPolicy,
) -> &'static str {
    use crate::types::IntegrationLevel::*;
    if info.is_main {
        return "not_applicable";
    }
    if info.outside_roots {
        return "inaccessible";
    }
    if info.prunable {
        return "prunable";
    }
    if !info.accessible {
        return "inaccessible";
    }
    let protected_ignored = info
        .ignored_protected
        .iter()
        .filter(|e| e.class == "protected")
        .count();
    let unknown_ignored = if info.ignored_unknown_count > 0 {
        info.ignored_unknown_count
    } else {
        info.ignored_protected
            .iter()
            .filter(|e| e.class != "protected")
            .count()
    };
    if info.locked
        || info.conflicted_count > 0
        || info.dirty_count > 0
        || info.staged_count > 0
        || info.untracked_count > 0
        || protected_ignored > 0
        || info.building
        || info.active_state == "active"
        || info.has_submodule
    {
        return "blocked";
    }
    if info.detached || info.branch_full.is_none() || info.branch.is_none() {
        return "needs_review";
    }
    match info.integration {
        Suspect | Unknown => return "needs_review",
        Unmerged => return "blocked",
        NotApplicable => return "not_applicable",
        Integrated => {}
    }
    if info.git_status_unknown {
        return "needs_review";
    }
    if unknown_ignored > 0 {
        // Blocked by ignorable build/cache artifacts that the explicit
        // cleanup flow can remove first, then a rescan allows removal.
        if info.build_candidates > 0 {
            return "pre_clean";
        }
        return "blocked";
    }
    match removal_item_from_info(info, roots, policy) {
        Ok(_) => "removable",
        Err(check) => match check.reason_code.as_str() {
            "IGNORED_UNKNOWN" if info.build_candidates > 0 => "pre_clean",
            "SUSPECT_INTEGRATION"
            | "INTEGRATION_UNKNOWN"
            | "BASE_UNKNOWN"
            | "HEAD_UNKNOWN"
            | "ACTIVE_UNKNOWN"
            | "GIT_STATUS_UNKNOWN" => "needs_review",
            _ => "blocked",
        },
    }
}

/// Build a stale-registration prune item. Only a missing directory whose
/// parent still exists inside an authorized root qualifies; mount roots and
/// external volumes are never treated as permanently deleted.
pub fn prune_item_from_info(
    info: &WorktreeInfo,
    roots: &[PathBuf],
    policy: &ProtectionPolicy,
) -> Result<WorktreeRemovalItem, RemovalCheck> {
    if !info.prunable {
        return Err(RemovalCheck::block("NOT_PRUNABLE", "不是失效注册记录"));
    }
    if !path_within_roots(Path::new(&info.repo_root), roots) {
        return Err(RemovalCheck::block(
            "PATH_NOT_ALLOWED",
            "主仓库不在授权扫描范围",
        ));
    }
    if let Some(reason) = policy.is_protected(Path::new(&info.repo_root)) {
        return Err(RemovalCheck::block(
            "PROTECTED",
            format!("主仓库命中保护规则：{reason}"),
        ));
    }
    if policy.is_excluded(Path::new(&info.repo_root)) || policy.is_excluded(Path::new(&info.path)) {
        return Err(RemovalCheck::block("PROTECTED", "路径已被排除"));
    }
    if info.is_main {
        return Err(RemovalCheck::block("PROTECTED", "主工作树注册不能 prune"));
    }
    if info.locked {
        return Err(RemovalCheck::block(
            "PROTECTED",
            "已锁定的工作树不会被 prune",
        ));
    }
    let path = Path::new(&info.path);
    if info.outside_roots || !path_within_roots(path, roots) {
        return Err(RemovalCheck::block(
            "PATH_NOT_ALLOWED",
            "注册路径不在授权范围",
        ));
    }
    if let Some(reason) = policy.is_protected(path) {
        return Err(RemovalCheck::block(
            "PROTECTED",
            format!("命中保护规则：{reason}"),
        ));
    }
    if unavailable_mount_path(path) {
        return Err(RemovalCheck::block(
            "MOUNT_UNAVAILABLE",
            "路径位于外部卷/网络挂载，可能只是暂时不可用，禁止 prune",
        ));
    }
    if !path_is_missing(path) {
        return Err(RemovalCheck::block(
            "PATH_STILL_EXISTS",
            "目录仍然存在，不能当作失效注册清理",
        ));
    }
    if !parent_within_roots(path, roots) {
        return Err(RemovalCheck::block(
            "PARENT_UNAVAILABLE",
            "上级目录不存在或不在授权范围，可能为卷未挂载，禁止 prune",
        ));
    }
    if let Some(parent) = path.parent() {
        if let Ok(c) = fs::canonicalize(parent) {
            if unavailable_mount_path(&c) {
                return Err(RemovalCheck::block(
                    "MOUNT_UNAVAILABLE",
                    "路径位于外部卷/网络挂载，禁止 prune",
                ));
            }
        }
    }
    Ok(WorktreeRemovalItem {
        worktree_id: info.id.clone(),
        action: "prune".to_string(),
        project_id: info.project_id.clone(),
        repo_root: info.repo_root.clone(),
        repo_name: info.repo_name.clone(),
        path: info.path.clone(),
        name: info.name.clone(),
        branch: info.branch.clone(),
        branch_full: info.branch_full.clone(),
        head: info.head.clone(),
        base_ref: info.base_ref.clone(),
        integration_evidence: "失效注册记录（目录不存在）".to_string(),
        git_dir: info.git_dir.clone(),
        common_git_dir: info.common_git_dir.clone(),
        total_bytes: 0,
        reclaimable_bytes: 0,
        active_state: "unknown".to_string(),
        branch_preserved: true,
        verified_regen_roots: Vec::new(),
    })
}

/// Result of checking Cargo build locks relevant to a worktree removal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WorktreeBuildState {
    Idle,
    Building,
    Unknown(String),
}

fn dir_has_cargo_profile_markers(dir: &Path) -> bool {
    crate::fs_safety::cargo_lock_path(dir).is_some()
        || ["incremental", ".fingerprint", "deps", "build"]
            .iter()
            .any(|name| fs::symlink_metadata(dir.join(name)).is_ok())
}

/// Probe Cargo build locks for a worktree using cargo metadata (custom /
/// split target-dir and build-dir included) plus the default target dir.
/// Missing/unreadable locks are reported as Unknown, never as idle.
pub fn worktree_build_state(path: &Path, cancel: &dyn Fn() -> bool) -> WorktreeBuildState {
    if cancel() {
        return WorktreeBuildState::Unknown("已取消".to_string());
    }
    let mut dirs: Vec<PathBuf> = Vec::new();
    let manifest = path.join("Cargo.toml");
    let has_manifest = fs::symlink_metadata(&manifest)
        .map(|m| m.file_type().is_file())
        .unwrap_or(false);
    if has_manifest {
        let base = crate::rustmod::probe_project_cancellable(path, &manifest, Some(cancel));
        if let Some(err) = &base.error {
            return WorktreeBuildState::Unknown(format!("无法解析 Cargo 构建目录：{err}"));
        }
        for d in [base.build_dir, base.target_dir].into_iter().flatten() {
            if !dirs.contains(&d) {
                dirs.push(d);
            }
        }
    }
    let default_target = path.join("target");
    if default_target.is_dir() && !dirs.iter().any(|d| d == &default_target) {
        dirs.push(default_target);
    }
    let mut worst: Option<String> = None;
    for root in dirs {
        if cancel() {
            return WorktreeBuildState::Unknown("已取消".to_string());
        }
        if !root.is_dir() {
            continue;
        }
        // Profile directories live at depth 1 (debug/release/custom) or
        // depth 2 (triple/profile) under the build directory; target_dir can
        // also contain the profile dirs for split build-dir layouts.
        let mut candidates: Vec<PathBuf> = Vec::new();
        let mut add = |dir: PathBuf| {
            if candidates.len() < 128 {
                candidates.push(dir);
            }
        };
        if let Ok(entries) = fs::read_dir(&root) {
            for e in entries.flatten() {
                if let Ok(ft) = e.file_type() {
                    if !ft.is_dir() {
                        continue;
                    }
                    let d1 = e.path();
                    if !d1.file_name().is_some_and(|n| n == "build" || n == "deps") {
                        add(d1.clone());
                    }
                    if let Ok(sub) = fs::read_dir(&d1) {
                        for c in sub.flatten() {
                            if let Ok(cft) = c.file_type() {
                                if cft.is_dir() {
                                    add(c.path());
                                }
                            }
                        }
                    }
                }
            }
        }
        if dir_has_cargo_profile_markers(&root) {
            add(root.clone());
        }
        for d in candidates {
            if cancel() {
                return WorktreeBuildState::Unknown("已取消".to_string());
            }
            if !dir_has_cargo_profile_markers(&d) {
                continue;
            }
            match probe_lock(&d) {
                LockState::Idle(_) => {}
                LockState::Building => return WorktreeBuildState::Building,
                LockState::Unknown(msg) => {
                    if worst.is_none() {
                        worst = Some(msg);
                    }
                }
            }
        }
    }
    match worst {
        Some(msg) => WorktreeBuildState::Unknown(msg),
        None => WorktreeBuildState::Idle,
    }
}

pub struct LiveInspection {
    pub raw: RawWorktree,
    pub other_worktrees: Vec<String>,
}

/// Re-inspect a worktree from live Git/filesystem state. Uses the same
/// read-only discovery pipeline as scanning, with cancellation.
pub fn revalidate_removal(
    item: &WorktreeRemovalItem,
    roots: &[PathBuf],
    policy: &ProtectionPolicy,
    active_tasks: &[(PathBuf, String)],
    cancel: &dyn Fn() -> bool,
) -> Result<LiveInspection, RemovalCheck> {
    if item.action != "remove" {
        return Err(RemovalCheck::block("INVALID_INPUT", "不是移除操作"));
    }
    let path = Path::new(&item.path);
    let repo_root = Path::new(&item.repo_root);
    if cancel() {
        return Err(RemovalCheck {
            status: OutcomeStatus::Cancelled,
            reason_code: "CANCELLED".to_string(),
            reason: "已取消".to_string(),
        });
    }
    if !path_within_roots(path, roots) || !path_within_roots(repo_root, roots) {
        return Err(RemovalCheck::block("PATH_NOT_ALLOWED", "目标不在授权范围"));
    }
    let mut errors = Vec::new();
    let repos = discover_worktrees(
        &[repo_root.to_path_buf()],
        roots,
        policy,
        active_tasks,
        cancel,
        &mut errors,
    );
    let Some(repo) = repos.first() else {
        return Err(RemovalCheck::block(
            "DIR_CHANGED",
            format!(
                "无法重新检查仓库：{}",
                errors.first().cloned().unwrap_or_default()
            ),
        ));
    };
    let Some(raw) = repo
        .worktrees
        .iter()
        .find(|w| w.path == path || display_path(&w.path) == item.path)
        .cloned()
    else {
        return Err(RemovalCheck::block(
            "DIR_CHANGED",
            "工作树已不在 Git 注册中，请重新扫描",
        ));
    };
    if raw.branch_full != item.branch_full || raw.head != item.head {
        return Err(RemovalCheck::block(
            "DIR_CHANGED",
            "工作树分支或 HEAD 已变化，请重新扫描",
        ));
    }
    // The repository/worktree Git metadata identity must still match the scan
    // evidence; a repository replaced at the same path must not be acted on.
    if raw.common_git_dir != item.common_git_dir
        || (!item.git_dir.is_empty() && raw.git_dir != item.git_dir)
    {
        return Err(RemovalCheck::block(
            "DIR_CHANGED",
            "仓库 Worktree 元数据身份已变化，请重新扫描",
        ));
    }
    let (active_state, _active_agent) = active_state_for(&raw.path, active_tasks);
    match worktree_build_state(&raw.path, cancel) {
        WorktreeBuildState::Idle => {}
        WorktreeBuildState::Building => {
            return Err(RemovalCheck::block(
                "BUILD_IN_PROGRESS",
                "工作树正在构建（检测到被占用的 Cargo 构建锁）",
            ));
        }
        WorktreeBuildState::Unknown(msg) => {
            return Err(RemovalCheck::block(
                "BUILD_STATE_UNKNOWN",
                format!("无法确认工作树构建锁状态：{msg}"),
            ));
        }
    }
    // Recompute ignored classification live. A root may only authorize removal
    // if it was proven regenerable at scan time AND still verifies now, so
    // live revalidation can never expand the regenerable scope (no shared/
    // custom target loosening).
    let allowed_regen: HashSet<String> = item.verified_regen_roots.iter().cloned().collect();
    let live_regens = crate::worktree::regen_roots_for_worktree(&raw.path, policy, roots, cancel)
        .unwrap_or_default();
    let regen_roots: Vec<PathBuf> = live_regens
        .into_iter()
        .filter(|p| allowed_regen.contains(&display_path(p)))
        .collect();
    let classified = crate::worktree::classify_ignored(&raw.path, &raw.ignored_items, &regen_roots);
    check_removable_info(
        &raw.path,
        &raw.repo_root,
        roots,
        policy,
        raw.is_main,
        raw.locked,
        raw.detached,
        raw.prunable,
        raw.outside_roots,
        raw.accessible,
        raw.git_status_unknown,
        raw.dirty_count,
        raw.staged_count,
        raw.untracked_count,
        raw.conflicted_count,
        classified.protected_count,
        classified.unknown_count,
        raw.integration,
        &active_state,
        false,
        raw.branch_full.is_some(),
        raw.has_submodule,
    )?;
    if raw.base_ref.is_none() {
        return Err(RemovalCheck::block("BASE_UNKNOWN", "基准分支已不可解析"));
    }
    let other_worktrees: Vec<String> = repo
        .worktrees
        .iter()
        .filter(|w| w.path != raw.path)
        .map(|w| display_path(&w.path))
        .collect();
    Ok(LiveInspection {
        raw,
        other_worktrees,
    })
}

fn list_worktree_paths(repo_root: &Path, cancel: &dyn Fn() -> bool) -> Option<Vec<String>> {
    let out = run_git_command(
        &["worktree", "list", "--porcelain", "-z"],
        Some(repo_root),
        REMOVE_TIMEOUT_MS,
        Some(cancel),
    );
    if !out.ok() || out.truncated {
        return None;
    }
    Some(
        parse_worktree_records(&out.stdout)
            .into_iter()
            .map(|r| {
                let c = crate::rustmod::canon_path(Path::new(&r.path));
                display_path(&c)
            })
            .collect(),
    )
}

fn branch_still_at(
    repo_root: &Path,
    branch_full: &str,
    head: &str,
    cancel: &dyn Fn() -> bool,
) -> bool {
    let rev = format!("{branch_full}^{{commit}}");
    match crate::worktree::git_ok_cancel(&["rev-parse", "--verify", &rev], repo_root, cancel) {
        Some(actual) => actual == head,
        None => false,
    }
}

fn branch_exists(repo_root: &Path, branch_full: &str, cancel: &dyn Fn() -> bool) -> bool {
    let rev = format!("{branch_full}^{{commit}}");
    crate::worktree::git_ok_cancel(&["rev-parse", "--verify", &rev], repo_root, cancel).is_some()
}

fn verify_removed(
    repo_root: &Path,
    item: &WorktreeRemovalItem,
    other_before: &[String],
    cancel: &dyn Fn() -> bool,
) -> Result<(), RemovalCheck> {
    if !path_is_missing(Path::new(&item.path)) {
        return Err(RemovalCheck::block(
            "VERIFY_FAILED",
            "移除后目标目录仍然存在",
        ));
    }
    let Some(after) = list_worktree_paths(repo_root, cancel) else {
        return Err(RemovalCheck::block(
            "VERIFY_FAILED",
            "移除后无法读取仓库 Worktree 注册状态",
        ));
    };
    let target_canon = display_path(&crate::rustmod::canon_path(Path::new(&item.path)));
    if after.iter().any(|p| p == &target_canon || p == &item.path) {
        return Err(RemovalCheck::block(
            "VERIFY_FAILED",
            "移除后 Git 注册中仍存在目标工作树",
        ));
    }
    let before_set: HashSet<&String> = other_before.iter().collect();
    let after_set: HashSet<&String> = after.iter().collect();
    let missing: Vec<&String> = before_set.difference(&after_set).copied().collect();
    let added: Vec<&String> = after_set.difference(&before_set).copied().collect();
    if !missing.is_empty() || !added.is_empty() {
        return Err(RemovalCheck::block(
            "VERIFY_FAILED",
            format!(
                "移除后其他 Worktree 注册发生变化（缺失 {:?}，新增 {:?}）",
                missing, added
            ),
        ));
    }
    if let (Some(branch), Some(head)) = (&item.branch_full, &item.head) {
        if !branch_exists(repo_root, branch, cancel) {
            return Err(RemovalCheck::block("VERIFY_FAILED", "移除后关联分支不存在"));
        }
        if !branch_still_at(repo_root, branch, head, cancel) {
            return Err(RemovalCheck {
                status: OutcomeStatus::PartiallyCompleted,
                reason_code: "BRANCH_CHANGED".to_string(),
                reason: "工作树已移除且分支存在，但分支指向已被外部修改；请复核".to_string(),
            });
        }
    }
    Ok(())
}

#[derive(Debug)]
pub struct RemovalOutcome {
    pub status: OutcomeStatus,
    pub reason_code: String,
    pub reason: String,
    pub freed_bytes: u64,
    pub files_deleted: u64,
}

/// Execute the official removal for one already-revalidated worktree.
pub fn remove_worktree(
    item: &WorktreeRemovalItem,
    live: &LiveInspection,
    cancel: &dyn Fn() -> bool,
) -> RemovalOutcome {
    if cancel() {
        return RemovalOutcome {
            status: OutcomeStatus::Cancelled,
            reason_code: "CANCELLED".to_string(),
            reason: "清理已取消，此工作树未处理".to_string(),
            freed_bytes: 0,
            files_deleted: 0,
        };
    }
    if live.raw.path != Path::new(&item.path) {
        return RemovalOutcome {
            status: OutcomeStatus::Skipped,
            reason_code: "DIR_CHANGED".to_string(),
            reason: "复核路径与计划不一致".to_string(),
            freed_bytes: 0,
            files_deleted: 0,
        };
    }
    let repo_root = Path::new(&item.repo_root);
    let out = run_git_command(
        &["worktree", "remove", &item.path],
        Some(repo_root),
        REMOVE_TIMEOUT_MS,
        Some(cancel),
    );
    if out.cancelled {
        // Result is uncertain: verify instead of claiming success/failure.
        if verify_removed(repo_root, item, &live.other_worktrees, &|| false).is_ok() {
            return RemovalOutcome {
                status: OutcomeStatus::Completed,
                reason_code: "WORKTREE_REMOVED".to_string(),
                reason: "工作树已移除并保留分支（命令取消发生在完成后）".to_string(),
                freed_bytes: item.reclaimable_bytes,
                files_deleted: 0,
            };
        }
        return RemovalOutcome {
            status: OutcomeStatus::Cancelled,
            reason_code: "CANCELLED_UNCERTAIN".to_string(),
            reason: "移除命令被取消，目标状态需重新检查；不会自动重试".to_string(),
            freed_bytes: 0,
            files_deleted: 0,
        };
    }
    if !out.ok() {
        let err = out.stderr_lossy();
        let spawn_err = out.spawn_error.clone();
        let msg: String = err.trim().chars().take(300).collect();
        // A failed / timed-out / unknown-outcome Git command must never be
        // reported blindly: verify the actual filesystem + registration state
        // first (never auto-retry or force).
        match verify_removed(repo_root, item, &live.other_worktrees, &|| false) {
            Ok(()) => {
                let detail = if out.spawn_error.is_some() {
                    format!("无法启动 git 命令（{}）", spawn_err.unwrap_or_default())
                } else if out.timed_out {
                    "移除命令超时".to_string()
                } else {
                    format!("移除命令返回错误：{msg}")
                };
                return RemovalOutcome {
                    status: OutcomeStatus::Completed,
                    reason_code: "WORKTREE_REMOVED".to_string(),
                    reason: format!("{detail}，但复核确认目录与注册已移除且分支保留；不会自动重试"),
                    freed_bytes: item.reclaimable_bytes,
                    files_deleted: 0,
                };
            }
            Err(check) => {
                if path_is_missing(Path::new(&item.path)) {
                    // Directory gone but post-verification failed (for example
                    // the registration still exists or the branch changed):
                    // report the partial state honestly instead of "nothing happened".
                    return RemovalOutcome {
                        status: OutcomeStatus::PartiallyCompleted,
                        reason_code: check.reason_code,
                        reason: format!(
                            "移除命令未成功，目录已不存在但复核未通过：{}；请重新扫描（不会自动重试）",
                            check.reason
                        ),
                        freed_bytes: item.reclaimable_bytes,
                        files_deleted: 0,
                    };
                }
            }
        }
        // Match Git's own failure lines, never a substring of the worktree
        // path: a directory named e.g. "locked-parent" must not turn a real
        // permission failure into a protected skip.
        let is_dirty_error = err.to_ascii_lowercase().lines().any(|line| {
            let l = line.trim();
            l.starts_with("fatal: '") && l.contains("' contains modified or untracked files")
        });
        let is_locked_error = err.to_ascii_lowercase().lines().any(|line| {
            let l = line.trim();
            l.starts_with("fatal: cannot remove a locked working tree")
                || (l.starts_with("fatal: '") && l.contains("' is a locked working tree"))
        });
        let (status, code) = if is_dirty_error {
            (OutcomeStatus::Skipped, "DIR_CHANGED")
        } else if is_locked_error {
            (OutcomeStatus::Skipped, "PROTECTED")
        } else if out.timed_out {
            (OutcomeStatus::Failed, "TIMEOUT")
        } else {
            (OutcomeStatus::Failed, "GIT_REMOVE_FAILED")
        };
        let reason = if let Some(sp) = &out.spawn_error {
            format!("无法启动 git worktree remove：{sp}；目录仍存在，请重新扫描确认")
        } else if out.timed_out {
            format!("git worktree remove 超时：{msg}；目录仍存在，可能已被部分修改，请重新扫描确认（不会自动重试）")
        } else {
            format!("git worktree remove 失败：{msg}；目录仍存在，可能已被部分修改，请重新扫描确认（不会自动重试）")
        };
        return RemovalOutcome {
            status,
            reason_code: code.to_string(),
            reason,
            freed_bytes: 0,
            files_deleted: 0,
        };
    }
    match verify_removed(repo_root, item, &live.other_worktrees, &|| false) {
        Ok(()) => RemovalOutcome {
            status: OutcomeStatus::Completed,
            reason_code: "WORKTREE_REMOVED".to_string(),
            reason: "工作树已移除，关联分支已保留".to_string(),
            freed_bytes: item.reclaimable_bytes,
            files_deleted: 0,
        },
        Err(check) => RemovalOutcome {
            // The official command succeeded, so the directory is gone and
            // space was freed even though post-verification needs review.
            status: OutcomeStatus::PartiallyCompleted,
            reason_code: check.reason_code,
            reason: check.reason,
            freed_bytes: item.reclaimable_bytes,
            files_deleted: 0,
        },
    }
}

#[derive(Debug)]
pub struct PruneOutcome {
    pub item_index: usize,
    pub status: OutcomeStatus,
    pub reason_code: String,
    pub reason: String,
}

/// Execute repo-level prune for selected items after verifying every prunable
/// registration in the repo is selected and eligible. Returns one outcome per
/// item in `items` (same order).
pub fn prune_repo_registrations(
    items: &[(usize, WorktreeRemovalItem)],
    roots: &[PathBuf],
    policy: &ProtectionPolicy,
    cancel: &dyn Fn() -> bool,
) -> Vec<PruneOutcome> {
    let make = |idx: usize, status: OutcomeStatus, code: &str, reason: &str| PruneOutcome {
        item_index: idx,
        status,
        reason_code: code.to_string(),
        reason: reason.to_string(),
    };
    if items.is_empty() {
        return Vec::new();
    }
    if cancel() {
        return items
            .iter()
            .map(|(idx, _)| {
                make(
                    *idx,
                    OutcomeStatus::Cancelled,
                    "CANCELLED",
                    "已取消，未处理",
                )
            })
            .collect();
    }
    let repo_root = PathBuf::from(&items[0].1.repo_root);
    if let Some(reason) = policy.is_protected(&repo_root) {
        return items
            .iter()
            .map(|(idx, _)| {
                make(
                    *idx,
                    OutcomeStatus::Skipped,
                    "PROTECTED",
                    &format!("主仓库命中保护规则：{reason}"),
                )
            })
            .collect();
    }
    if policy.is_excluded(&repo_root) {
        return items
            .iter()
            .map(|(idx, _)| {
                make(
                    *idx,
                    OutcomeStatus::Skipped,
                    "PROTECTED",
                    "主仓库路径已被排除",
                )
            })
            .collect();
    }
    if items
        .iter()
        .any(|(_, i)| i.repo_root != items[0].1.repo_root)
    {
        return items
            .iter()
            .map(|(idx, _)| {
                make(
                    *idx,
                    OutcomeStatus::Failed,
                    "INVALID_INPUT",
                    "同一批次只能操作一个仓库",
                )
            })
            .collect();
    }
    // Re-list live registrations (read-only, cancellation-aware).
    let listed = run_git_command(
        &["worktree", "list", "--porcelain", "-z"],
        Some(&repo_root),
        PRUNE_TIMEOUT_MS,
        Some(cancel),
    );
    if !listed.ok() {
        return items
            .iter()
            .map(|(idx, _)| {
                make(
                    *idx,
                    OutcomeStatus::Skipped,
                    "DIR_CHANGED",
                    "无法重新读取仓库注册信息",
                )
            })
            .collect();
    }
    let live_records = parse_worktree_records(&listed.stdout);
    let live_main = live_records
        .first()
        .map(|r| display_path(&crate::rustmod::canon_path(Path::new(&r.path))));
    let repository_id = crate::rustmod::stable_id("repo", items[0].1.common_git_dir.as_bytes());
    let selected_ids: HashSet<&str> = items.iter().map(|(_, i)| i.worktree_id.as_str()).collect();
    let live_prunable: Vec<_> = live_records
        .iter()
        .filter(|r| r.prunable.is_some())
        .map(|r| {
            let path = crate::rustmod::canon_path(Path::new(&r.path));
            let id = crate::worktree::raw_id(&repository_id, &path);
            (id, path, r.locked.is_some())
        })
        .collect();
    // Require every live prunable record to be selected; otherwise abort all.
    let all_selected = live_prunable
        .iter()
        .all(|(id, _, _)| selected_ids.contains(id.as_str()));
    if !all_selected {
        return items
            .iter()
            .map(|(idx, _)| {
                make(
                    *idx,
                    OutcomeStatus::Skipped,
                    "PRUNE_REQUIRES_REPO_SELECTION",
                    "仓库中存在未选择的失效注册；prune 只能按仓库整体执行，已全部跳过",
                )
            })
            .collect();
    }
    // Every selected item must still refer to a live prunable record whose
    // path is missing and safely inside authorized roots.
    let mut eligible_ids: HashSet<String> = HashSet::new();
    for (idx, item) in items {
        let Some((id, path, locked)) = live_prunable
            .iter()
            .find(|(id, _, _)| id == &item.worktree_id)
        else {
            return items
                .iter()
                .map(|(i, _)| {
                    make(
                        *i,
                        OutcomeStatus::Skipped,
                        "DIR_CHANGED",
                        "失效注册记录已变化，请重新扫描",
                    )
                })
                .collect();
        };
        if let Some(reason) = policy.is_protected(path) {
            return items
                .iter()
                .map(|(i, _)| {
                    make(
                        *i,
                        OutcomeStatus::Skipped,
                        "PROTECTED",
                        &format!("失效注册路径命中保护规则：{reason}"),
                    )
                })
                .collect();
        }
        if policy.is_excluded(path) {
            return items
                .iter()
                .map(|(i, _)| make(*i, OutcomeStatus::Skipped, "PROTECTED", "路径已被排除"))
                .collect();
        }
        if *locked
            || !path_is_missing(path)
            || unavailable_mount_path(path)
            || !parent_within_roots(path, roots)
        {
            let reason = if *locked {
                "该注册已锁定，不能 prune"
            } else if !path_is_missing(path) {
                "目录仍然存在，不能按失效注册清理"
            } else if unavailable_mount_path(path) {
                "位于外部卷/网络挂载，可能只是暂时不可用"
            } else {
                "上级目录不存在或不在授权范围，可能为卷未挂载"
            };
            return items
                .iter()
                .map(|(i, _)| make(*i, OutcomeStatus::Skipped, "PROTECTED", reason))
                .collect();
        }
        eligible_ids.insert(id.clone());
        let _ = idx;
    }
    if eligible_ids.len() != live_prunable.len() {
        return items
            .iter()
            .map(|(i, _)| {
                make(
                    *i,
                    OutcomeStatus::Skipped,
                    "PRUNE_REQUIRES_REPO_SELECTION",
                    "存在未选择的失效注册记录，已全部跳过",
                )
            })
            .collect();
    }
    let other_before: HashSet<String> = live_records
        .iter()
        .filter(|r| r.prunable.is_none())
        .map(|r| display_path(&crate::rustmod::canon_path(Path::new(&r.path))))
        .collect();
    let branches_before = crate::worktree::git_ok_cancel(
        &[
            "for-each-ref",
            "--format=%(refname) %(objectname)",
            "refs/heads",
        ],
        &repo_root,
        cancel,
    );
    let out = run_git_command(
        &["worktree", "prune", "--expire", "now"],
        Some(&repo_root),
        PRUNE_TIMEOUT_MS,
        Some(cancel),
    );
    let command_ok = out.ok();
    let was_cancelled = out.cancelled;
    let timed_out = out.timed_out;
    let spawn_error = out.spawn_error.clone();
    let msg: String = out.stderr_lossy().trim().chars().take(200).collect();
    // Verify actual state regardless of the command exit status: target
    // registrations gone, all other registrations and branches unchanged.
    // Verification itself ignores cancellation so the true post-state is
    // always observed instead of guessing.
    let after_out = run_git_command(
        &["worktree", "list", "--porcelain", "-z"],
        Some(&repo_root),
        PRUNE_TIMEOUT_MS,
        None,
    );
    let verified = if after_out.ok() {
        let after_records = parse_worktree_records(&after_out.stdout);
        let after_other: HashSet<String> = after_records
            .iter()
            .filter(|r| r.prunable.is_none())
            .map(|r| display_path(&crate::rustmod::canon_path(Path::new(&r.path))))
            .collect();
        let no_prunable_left = after_records.iter().all(|r| r.prunable.is_none());
        let main_ok = live_main.as_ref().is_none_or(|m| after_other.contains(m));
        let branches_after = crate::worktree::git_ok_cancel(
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname)",
                "refs/heads",
            ],
            &repo_root,
            &|| false,
        );
        no_prunable_left
            && other_before == after_other
            && main_ok
            && branches_before == branches_after
    } else {
        false
    };
    if verified {
        let reason = if command_ok {
            "已移除失效的 Worktree 注册记录；其他注册与所有分支保持不变".to_string()
        } else if was_cancelled {
            "prune 命令被取消，但复核确认失效注册已移除；其他注册与分支保持不变".to_string()
        } else {
            "prune 命令返回错误，但复核确认失效注册已移除；其他注册与分支保持不变".to_string()
        };
        return items
            .iter()
            .map(|(idx, _)| make(*idx, OutcomeStatus::Completed, "WORKTREE_PRUNED", &reason))
            .collect();
    }
    if was_cancelled {
        return items
            .iter()
            .map(|(i, _)| {
                make(
                    *i,
                    OutcomeStatus::Cancelled,
                    "CANCELLED_UNCERTAIN",
                    "prune 命令被取消，结果需重新检查；不会自动重试",
                )
            })
            .collect();
    }
    if !command_ok {
        let reason = if spawn_error.is_some() {
            format!(
                "无法启动 git worktree prune：{}；目标状态需重新检查",
                spawn_error.unwrap_or_default()
            )
        } else if timed_out {
            format!("git worktree prune 超时：{msg}；目标状态需重新检查")
        } else {
            format!("git worktree prune 失败：{msg}；目标状态需重新检查")
        };
        return items
            .iter()
            .map(|(i, _)| make(*i, OutcomeStatus::Failed, "GIT_PRUNE_FAILED", &reason))
            .collect();
    }
    items
        .iter()
        .map(|(idx, _)| {
            make(
                *idx,
                OutcomeStatus::PartiallyCompleted,
                "VERIFY_FAILED",
                "prune 已执行，但移除后复核失败；请重新扫描检查",
            )
        })
        .collect()
}
