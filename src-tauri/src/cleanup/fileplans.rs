//! Shared file-plan lifecycle for R3–R6: immutable plan snapshots built from
//! backend scan results, global single execution, per-item revalidation,
//! two-phase quarantine journal, duplicate keep-copy protection, restore and
//! explicit purge. Plans only ever contain paths that the backend itself
//! derived from a scan; the frontend sends item ids + scan ids, never raw
//! arbitrary paths for recursive deletion.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::AppError;

use muxlayer_cleanup::dupes::{
    verify_duplicate_copy, verify_duplicate_keep, verify_duplicate_keep_present, DupKeepRef,
};
use muxlayer_cleanup::fileops::{
    capture_target, purge_quarantined, quarantine_move, remove_empty_dirs, restore_quarantined,
    PlanTarget,
};
use muxlayer_cleanup::fs_safety::volume_available_bytes;
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::types::{FileIdentity, OutcomeStatus, ScanIdentity};

use super::manager::CleanupManager;
use super::shared::{CleanupShared, OpGuard};
use super::store::{self, QuarantineEntry};

// ---------------------------------------------------------------------------
// Plan model
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePlanItem {
    pub id: String,
    pub title: String,
    pub path: String,
    /// file | dir
    pub kind: String,
    /// smart | app_uninstall | leftovers | large_files | duplicates | quarantine_purge | trash_purge
    pub source: String,
    pub rule_id: String,
    pub category: String,
    pub risk: String,
    pub tier: String,
    pub reason: String,
    pub evidence: String,
    pub recoverable: bool,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    /// quarantine | purge
    pub mode: String,
    pub target: PlanTarget,
    #[serde(default)]
    pub group_id: Option<String>,
    #[serde(default)]
    pub group_keep: Option<DupKeepRef>,
    #[serde(default)]
    pub sha256: Option<String>,
    #[serde(default)]
    pub copy_identity: Option<FileIdentity>,
    #[serde(default)]
    pub entry_id: Option<String>,
    #[serde(default)]
    pub quarantine_path: Option<String>,
    #[serde(default)]
    pub app_bundle_id: Option<String>,
    #[serde(default)]
    pub app_path: Option<String>,
    #[serde(default)]
    pub app_must_be_stopped: bool,
    #[serde(default)]
    pub allow_system_paths: bool,
    /// Developer artifact snapshot revalidated (Cargo locks, git state,
    /// toolchain) immediately before quarantine; backend-only.
    #[serde(skip)]
    pub dev_candidate: Option<muxlayer_cleanup::types::Candidate>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePlanTotals {
    pub items: usize,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePlan {
    pub id: String,
    pub token: String,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
    pub source: String,
    pub title: String,
    pub items: Vec<FilePlanItem>,
    pub totals: FilePlanTotals,
    /// pending | running | completed | partially_completed | failed | cancelled | expired
    pub state: String,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePlanItemView {
    pub id: String,
    pub title: String,
    pub path: String,
    pub kind: String,
    pub source: String,
    pub rule_id: String,
    pub category: String,
    pub risk: String,
    pub tier: String,
    pub reason: String,
    pub evidence: String,
    pub recoverable: bool,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub mode: String,
    pub group_id: Option<String>,
    pub app_bundle_id: Option<String>,
    pub entry_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePlanView {
    pub id: String,
    pub token: String,
    pub created_at_ms: i64,
    pub expires_at_ms: i64,
    pub source: String,
    pub title: String,
    pub state: String,
    pub items: Vec<FilePlanItemView>,
    pub totals: FilePlanTotals,
    pub notes: Vec<String>,
}

impl FilePlan {
    pub fn to_view(&self) -> FilePlanView {
        FilePlanView {
            id: self.id.clone(),
            token: self.token.clone(),
            created_at_ms: self.created_at_ms,
            expires_at_ms: self.expires_at_ms,
            source: self.source.clone(),
            title: self.title.clone(),
            state: self.state.clone(),
            items: self
                .items
                .iter()
                .map(|i| FilePlanItemView {
                    id: i.id.clone(),
                    title: i.title.clone(),
                    path: i.path.clone(),
                    kind: i.kind.clone(),
                    source: i.source.clone(),
                    rule_id: i.rule_id.clone(),
                    category: i.category.clone(),
                    risk: i.risk.clone(),
                    tier: i.tier.clone(),
                    reason: i.reason.clone(),
                    evidence: i.evidence.clone(),
                    recoverable: i.recoverable,
                    allocated_bytes: i.allocated_bytes,
                    logical_bytes: i.logical_bytes,
                    files: i.files,
                    mode: i.mode.clone(),
                    group_id: i.group_id.clone(),
                    app_bundle_id: i.app_bundle_id.clone(),
                    entry_id: i.entry_id.clone(),
                })
                .collect(),
            totals: self.totals.clone(),
            notes: self.notes.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePlanOutcome {
    pub seq: usize,
    pub item_id: String,
    pub title: String,
    pub path: String,
    pub action: String,
    pub status: String,
    pub freed_bytes: u64,
    pub quarantined_bytes: u64,
    pub files_deleted: u64,
    pub reason_code: Option<String>,
    pub reason: Option<String>,
    pub entry_id: Option<String>,
    pub group_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePlanResultTotals {
    pub items: usize,
    pub completed: u32,
    pub partially_completed: u32,
    pub skipped: u32,
    pub blocked: u32,
    pub failed: u32,
    pub cancelled: u32,
    pub freed_bytes: u64,
    pub quarantined_bytes: u64,
    pub skipped_bytes: u64,
    pub failed_bytes: u64,
    pub files_deleted: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePlanResult {
    pub plan_id: String,
    pub source: String,
    pub title: String,
    pub status: String,
    pub started_at_ms: i64,
    pub finished_at_ms: i64,
    pub outcomes: Vec<FilePlanOutcome>,
    pub totals: FilePlanResultTotals,
    pub observed_volume_delta_bytes: Option<i64>,
    pub history_error: Option<String>,
    pub error_message: Option<String>,
}

#[derive(Default)]
pub struct FilePlanStore {
    plans: HashMap<String, FilePlan>,
    results: HashMap<String, FilePlanResult>,
    active: Option<String>,
}

/// Backend-built request for one plan item. Modules construct this from their
/// own scan snapshots; callers outside the adapter cannot submit raw paths for
/// recursive deletion through IPC.
#[derive(Debug, Clone)]
/// Optional scan identity (`ScanIdentity` from the cleanup crate) is carried
/// on specs so plan creation rejects paths changed after scanning.
pub struct FilePlanItemSpec {
    pub id: String,
    pub title: String,
    pub path: String,
    pub source: String,
    pub rule_id: String,
    pub category: String,
    pub risk: String,
    pub tier: String,
    pub reason: String,
    pub evidence: String,
    pub mode: String,
    pub allow_system_paths: bool,
    pub app_bundle_id: Option<String>,
    pub app_path: Option<String>,
    pub app_must_be_stopped: bool,
    pub group_id: Option<String>,
    pub group_keep: Option<DupKeepRef>,
    pub sha256: Option<String>,
    pub copy_identity: Option<FileIdentity>,
    pub scan_identity: Option<ScanIdentity>,
    pub entry: Option<QuarantineEntry>,
    /// Present when the plan item comes from the global developer candidate
    /// registry and must pass the developer revalidation before execution.
    pub dev_candidate: Option<muxlayer_cleanup::types::Candidate>,
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn now_rfc() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn map_plan_revalidate(message: impl Into<String>) -> AppError {
    AppError::new("PLAN_REVALIDATION_FAILED", message.into())
}

fn basename(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "item".to_string())
}

// ---------------------------------------------------------------------------
// Creation
// ---------------------------------------------------------------------------

/// Create an immutable file plan from backend scan-derived item specs.
/// Captures fresh identity snapshots now, enforces protection/exclusion
/// rules, validates duplicate keeps and quarantine entries, and never adds
/// anything beyond the submitted specs.
pub fn create_file_plan(
    shared: &CleanupShared,
    source: &str,
    title: &str,
    specs: Vec<FilePlanItemSpec>,
    notes: Vec<String>,
) -> Result<FilePlanView, AppError> {
    if specs.is_empty() {
        return Err(AppError::new("INVALID_INPUT", "请先选择要处理的项目"));
    }
    if specs.len() > 2000 {
        return Err(AppError::new("INVALID_INPUT", "单次计划最多 2000 项"));
    }
    if title.trim().is_empty() || title.len() > 200 {
        return Err(AppError::new("INVALID_INPUT", "计划标题无效"));
    }
    if source.len() > 40 {
        return Err(AppError::new("INVALID_INPUT", "计划来源无效"));
    }
    shared.ensure_quarantine_root()?;
    let settings = shared.load_settings()?;
    // R7: a failed protection-rule read must abort plan creation, never fall
    // back to an empty rule set that silently drops user protections.
    let policy = shared.try_policy_now()?;
    let mut items: Vec<FilePlanItem> = Vec::with_capacity(specs.len());
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut seen_ids: HashSet<String> = HashSet::new();
    let mut group_keep: HashMap<String, DupKeepRef> = HashMap::new();

    for spec in specs {
        if !seen_ids.insert(spec.id.clone()) {
            return Err(AppError::new("INVALID_INPUT", "计划项 ID 重复"));
        }
        if !matches!(spec.mode.as_str(), "quarantine" | "purge") {
            return Err(AppError::new("INVALID_INPUT", "不支持的计划动作"));
        }
        if spec.mode == "quarantine" && !seen_paths.insert(spec.path.clone()) {
            return Err(AppError::new("INVALID_INPUT", "计划项路径重复"));
        }
        match spec.mode.as_str() {
            "quarantine" => {
                // Conservative special-path guard: a lossy U+FFFD path could
                // collide with a real file using that literal character.
                if spec.path.contains('\u{FFFD}') || spec.path.contains('\0') {
                    return Err(AppError::new(
                        "SPECIAL_PATH_UNSUPPORTED",
                        "路径包含无法可靠表示的字符，已拒绝清理操作",
                    ));
                }
                let path = Path::new(&spec.path);
                if path.to_str().is_none() {
                    return Err(AppError::new(
                        "SPECIAL_PATH_UNSUPPORTED",
                        "路径不是有效的 UTF-8，已拒绝清理操作",
                    ));
                }
                let norm = muxlayer_cleanup::fs_safety::normalize_absolute(path)
                    .map_err(|m| AppError::new("INVALID_INPUT", m))?;
                if norm == Path::new("/") {
                    return Err(AppError::new("INVALID_INPUT", "不能处理磁盘根目录"));
                }
                if policy.is_excluded(&norm) {
                    return Err(AppError::new(
                        "PROTECTED",
                        format!("包含已排除路径：{}", spec.path),
                    ));
                }
                let blocked = if spec.allow_system_paths {
                    policy.user_protection_reason(&norm)
                } else {
                    policy
                        .is_protected(&norm)
                        .or_else(|| policy.user_protection_reason(&norm))
                };
                if let Some(reason) = blocked {
                    return Err(AppError::new(
                        "PROTECTED",
                        format!("包含受保护路径（{}）：{}", reason, spec.path),
                    ));
                }
                // Re-check after resolving symlinked parents: a swapped parent
                // directory must not redirect the move into a protected path.
                if let (Some(parent), Some(name)) = (norm.parent(), norm.file_name()) {
                    if let Ok(canon_parent) = std::fs::canonicalize(parent) {
                        let resolved = canon_parent.join(name);
                        let resolved_blocked = if spec.allow_system_paths {
                            policy.user_protection_reason(&resolved).or_else(|| {
                                if resolved.starts_with("/Applications") {
                                    None
                                } else {
                                    policy.is_protected(&resolved)
                                }
                            })
                        } else {
                            policy
                                .is_protected(&resolved)
                                .or_else(|| policy.user_protection_reason(&resolved))
                        };
                        if let Some(reason) = resolved_blocked {
                            return Err(AppError::new(
                                "PROTECTED",
                                format!("解析后的目标路径受保护（{}）：{}", reason, spec.path),
                            ));
                        }
                        if policy.is_excluded(&resolved) {
                            return Err(AppError::new(
                                "PROTECTED",
                                format!("解析后的目标路径位于排除范围：{}", spec.path),
                            ));
                        }
                        if spec.scan_identity.is_some() && resolved != norm {
                            return Err(map_plan_revalidate(format!(
                                "目标路径解析后发生变化（父目录被替换或符号链接），已拒绝创建计划：{}",
                                spec.path
                            )));
                        }
                    }
                }
                // Duplicate group validation: every selected copy must have a
                // verified keep copy with identical content.
                if let Some(group) = spec.group_id.as_deref() {
                    let Some(keep) = spec.group_keep.as_ref() else {
                        return Err(map_plan_revalidate("重复文件分组缺少保留副本信息"));
                    };
                    let Some(sha) = spec.sha256.as_deref() else {
                        return Err(map_plan_revalidate("重复文件分组缺少内容校验值"));
                    };
                    let Some(copy_identity) = spec.copy_identity.as_ref() else {
                        return Err(map_plan_revalidate("重复文件分组缺少文件身份"));
                    };
                    if Path::new(&keep.path) == norm {
                        return Err(AppError::new(
                            "INVALID_INPUT",
                            "每个重复组必须至少保留一份，保留副本不能被选中清理",
                        ));
                    }
                    match group_keep.get(group) {
                        Some(existing) if existing.path != keep.path || existing.sha256 != sha => {
                            return Err(AppError::new(
                                "INVALID_INPUT",
                                "同一重复组必须使用同一个保留副本",
                            ));
                        }
                        Some(_) => {}
                        None => {
                            verify_duplicate_keep(keep, &|| false).map_err(|e| {
                                map_plan_revalidate(format!("保留副本校验失败：{e}"))
                            })?;
                            group_keep.insert(group.to_string(), keep.clone());
                        }
                    }
                    verify_duplicate_copy(&norm, copy_identity, sha, &|| false)
                        .map_err(|e| map_plan_revalidate(format!("待清理副本校验失败：{e}")))?;
                }
                let (target, meta) = capture_target(&norm).map_err(|e| {
                    map_plan_revalidate(format!(
                        "目标已变化或不可访问（{}）：{}",
                        e.kind, spec.path
                    ))
                })?;
                if let Some(exp) = spec.scan_identity.as_ref() {
                    let cur = &target.identity;
                    let cap_mtime_ms = cur.mtime_ns.div_euclid(1_000_000);
                    if exp.dev != cur.dev
                        || exp.ino != cur.ino
                        || exp.regular != cur.regular
                        || exp.size != cur.size
                        || exp.blocks != cur.blocks
                        || exp.mtime_ms != cap_mtime_ms
                    {
                        return Err(map_plan_revalidate(format!(
                            "目标在扫描后已变化，已拒绝创建计划：{}",
                            spec.path
                        )));
                    }
                }
                items.push(FilePlanItem {
                    id: spec.id,
                    title: spec.title,
                    path: target.path.clone(),
                    kind: target.kind.clone(),
                    source: spec.source.clone(),
                    rule_id: spec.rule_id,
                    category: spec.category,
                    risk: spec.risk,
                    tier: spec.tier,
                    reason: spec.reason,
                    evidence: spec.evidence,
                    recoverable: true,
                    allocated_bytes: meta.allocated_bytes,
                    logical_bytes: meta.logical_bytes,
                    files: meta.files,
                    mode: "quarantine".to_string(),
                    target,
                    group_id: spec.group_id,
                    group_keep: spec.group_keep,
                    sha256: spec.sha256,
                    copy_identity: spec.copy_identity,
                    entry_id: None,
                    quarantine_path: None,
                    app_bundle_id: spec.app_bundle_id,
                    app_path: spec.app_path,
                    app_must_be_stopped: spec.app_must_be_stopped,
                    allow_system_paths: spec.allow_system_paths,
                    dev_candidate: spec.dev_candidate,
                });
            }
            "purge" => {
                let entry_id = spec
                    .entry
                    .as_ref()
                    .map(|e| e.entry_id.clone())
                    .ok_or_else(|| AppError::new("INVALID_INPUT", "缺少隔离条目"))?;
                let entry = shared
                    .with_conn(|c| store::quarantine_get(c, &entry_id))?
                    .ok_or_else(|| AppError::new("NOT_FOUND", "隔离条目不存在"))?;
                if entry.state != "quarantined" {
                    return Err(AppError::new("INVALID_INPUT", "隔离条目当前状态不可清空"));
                }
                let qpath = PathBuf::from(&entry.quarantine_path);
                let (target, meta) = capture_target(&qpath)
                    .map_err(|e| map_plan_revalidate(format!("隔离文件已变化：{}", e.message)))?;
                if target.identity.dev != entry.dev as u64
                    || target.identity.ino != entry.ino as u64
                    || target.kind != entry.kind
                {
                    return Err(map_plan_revalidate("隔离文件身份与记录不一致"));
                }
                items.push(FilePlanItem {
                    id: spec.id,
                    title: spec.title,
                    path: entry.original_path.clone(),
                    kind: entry.kind.clone(),
                    source: "quarantine_purge".to_string(),
                    rule_id: "quarantine.purge.v1".to_string(),
                    category: "quarantine".to_string(),
                    risk: "high".to_string(),
                    tier: "E".to_string(),
                    reason: "cleanup.quarantine.why.purge".to_string(),
                    evidence: "quarantine_journal".to_string(),
                    recoverable: false,
                    allocated_bytes: meta.allocated_bytes.max(entry.bytes as u64),
                    logical_bytes: meta.logical_bytes.max(entry.logical_bytes as u64),
                    files: meta.files.max(entry.files as u64),
                    mode: "purge".to_string(),
                    target,
                    group_id: None,
                    group_keep: None,
                    sha256: None,
                    copy_identity: None,
                    entry_id: Some(entry.entry_id.clone()),
                    quarantine_path: Some(entry.quarantine_path.clone()),
                    app_bundle_id: None,
                    app_path: None,
                    app_must_be_stopped: false,
                    allow_system_paths: true,
                    dev_candidate: None,
                });
            }
            _ => unreachable!(),
        }
    }

    // ---- Candidate overlap and duplicate-keep safety (R9-105 / P16 / D32) ----
    // A selected directory covers everything below it. Keep the ancestor and
    // drop nested selected items so estimated space is never double counted.
    // Any selected directory containing a duplicate-group keep copy is
    // rejected because deleting the tree would destroy the required keep.
    let keep_paths: Vec<PathBuf> = {
        let mut v: Vec<PathBuf> = items
            .iter()
            .filter_map(|i| i.group_keep.as_ref().map(|k| PathBuf::from(&k.path)))
            .collect();
        v.sort();
        v.dedup();
        v
    };
    for item in &items {
        if item.mode != "quarantine" {
            continue;
        }
        let ip = PathBuf::from(&item.path);
        for keep in &keep_paths {
            if keep == &ip || ip.starts_with(keep) || (item.kind == "dir" && keep.starts_with(&ip)) {
                return Err(AppError::new(
                    "PROTECTED",
                    format!(
                        "所选清理项与重复组保留副本冲突，已拒绝创建计划：{}",
                        item.path
                    ),
                ));
            }
        }
    }
    let mut quarantine_idx: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, i)| i.mode == "quarantine")
        .map(|(idx, _)| idx)
        .collect();
    quarantine_idx.sort_by(|a, b| {
        let pa = PathBuf::from(&items[*a].path);
        let pb = PathBuf::from(&items[*b].path);
        pa.components()
            .count()
            .cmp(&pb.components().count())
            .then_with(|| pa.cmp(&pb))
    });
    let mut retained_roots: Vec<PathBuf> = Vec::new();
    let mut drop_idx: HashSet<usize> = HashSet::new();
    for idx in quarantine_idx {
        let p = PathBuf::from(&items[idx].path);
        if retained_roots.iter().any(|root| p != *root && p.starts_with(root)) {
            drop_idx.insert(idx);
        } else {
            retained_roots.push(p);
        }
    }
    if !drop_idx.is_empty() {
        items = items
            .into_iter()
            .enumerate()
            .filter(|(idx, _)| !drop_idx.contains(idx))
            .map(|(_, item)| item)
            .collect();
    }
    let totals = FilePlanTotals {
        items: items.len(),
        allocated_bytes: items.iter().map(|i| i.allocated_bytes).sum(),
        logical_bytes: items.iter().map(|i| i.logical_bytes).sum(),
        files: items.iter().map(|i| i.files).sum(),
    };
    let created = now_ms();
    let plan = FilePlan {
        id: Uuid::new_v4().to_string(),
        token: Uuid::new_v4().simple().to_string(),
        created_at_ms: created,
        expires_at_ms: created + i64::from(settings.plan_ttl_minutes) * 60_000,
        source: source.to_string(),
        title: title.to_string(),
        items,
        totals,
        state: "pending".to_string(),
        notes,
    };
    let view = plan.to_view();
    {
        let mut store = shared
            .plans
            .lock()
            .map_err(|_| AppError::internal("计划存储不可用"))?;
        // Drop expired plans to bound memory.
        let t = now_ms();
        store
            .plans
            .retain(|_, p| p.expires_at_ms > t || p.state == "running");
        if store.plans.len() >= 20 {
            if let Some(oldest) = store
                .plans
                .iter()
                .filter(|(_, p)| p.state != "running")
                .min_by_key(|(_, p)| p.created_at_ms)
                .map(|(id, _)| id.clone())
            {
                store.plans.remove(&oldest);
            }
        }
        store.plans.insert(plan.id.clone(), plan);
    }
    Ok(view)
}

// ---------------------------------------------------------------------------
// Execution
// ---------------------------------------------------------------------------

fn map_move_error(kind: &str, message: &str) -> (&'static str, &'static str, Option<String>) {
    match kind {
        "changed" | "not_found" | "symlink" | "not_directory" => {
            ("skipped", "DIR_CHANGED", Some(message.to_string()))
        }
        "cross_volume" => (
            "blocked",
            "CROSS_VOLUME_UNSUPPORTED",
            Some(message.to_string()),
        ),
        "permission_denied" => ("blocked", "PERMISSION_DENIED", Some(message.to_string())),
        "already_exists" => ("failed", "QUARANTINE_EXISTS", Some(message.to_string())),
        _ => ("failed", "QUARANTINE_FAILED", Some(message.to_string())),
    }
}

fn prepare_file_plan_execution(
    shared: &Arc<CleanupShared>,
    plan_id: &str,
    confirm_token: &str,
) -> Result<(FilePlan, OpGuard, Arc<AtomicBool>, i64), AppError> {
    let plan = {
        let mut store = shared
            .plans
            .lock()
            .map_err(|_| AppError::internal("计划存储不可用"))?;
        if store.active.is_some() {
            return Err(AppError::new(
                "CLEANUP_PLAN_ALREADY_STARTED",
                "已有清理任务正在执行，请等待完成",
            ));
        }
        let Some(plan) = store.plans.get_mut(plan_id) else {
            return Err(AppError::new("NOT_FOUND", "清理计划不存在或已过期"));
        };
        if plan.state != "pending" {
            return Err(AppError::new(
                "PLAN_ALREADY_STARTED",
                "该计划已经执行或已失效，请重新生成计划",
            ));
        }
        if confirm_token != plan.token {
            return Err(AppError::new("INVALID_TOKEN", "确认令牌无效，请重新确认"));
        }
        if now_ms() > plan.expires_at_ms {
            plan.state = "expired".to_string();
            return Err(AppError::new(
                "PLAN_EXPIRED",
                "清理计划已过期，请重新扫描并生成计划",
            ));
        }
        plan.state = "running".to_string();
        plan.clone()
    };
    // Global lock: also blocks the developer cleanup executor.
    let guard = match OpGuard::acquire(shared) {
        Ok(g) => g,
        Err(e) => {
            if let Ok(mut store) = shared.plans.lock() {
                if let Some(p) = store.plans.get_mut(plan_id) {
                    p.state = "pending".to_string();
                }
            }
            return Err(e);
        }
    };
    let started_rfc = now_rfc();
    let started_ms = now_ms();
    let history_items: Vec<store::FileHistoryItemInput> = plan
        .items
        .iter()
        .map(|i| store::FileHistoryItemInput {
            item_id: i.id.clone(),
            title: i.title.clone(),
            source: i.source.clone(),
            action: i.mode.clone(),
            path: i.path.clone(),
            planned_bytes: i.allocated_bytes,
        })
        .collect();
    if let Err(e) = shared.with_conn(|c| {
        store::insert_file_history_running(c, &plan.id, &plan.source, &started_rfc, &history_items)
    }) {
        if let Ok(mut store) = shared.plans.lock() {
            if let Some(p) = store.plans.get_mut(plan_id) {
                p.state = "pending".to_string();
            }
        }
        return Err(e);
    }
    let cancel = Arc::new(AtomicBool::new(false));
    if let Ok(mut slot) = shared.op_cancel.lock() {
        *slot = Some(cancel.clone());
    }
    if let Ok(mut store) = shared.plans.lock() {
        store.active = Some(plan.id.clone());
    }
    Ok((plan, guard, cancel, started_ms))
}

pub fn begin_file_plan_execute(
    manager: &Arc<CleanupManager>,
    plan_id: &str,
    confirm_token: &str,
) -> Result<bool, AppError> {
    let shared = manager.shared.clone();
    let (plan, guard, cancel, started_ms) =
        prepare_file_plan_execution(&shared, plan_id, confirm_token)?;
    let manager_clone = manager.clone();
    let dev_manager = manager.clone();
    let shared_run = shared.clone();
    let plan_for_run = plan.clone();
    tauri::async_runtime::spawn_blocking(move || {
        run_file_plan(
            &shared_run,
            plan_for_run,
            cancel,
            guard,
            started_ms,
            move || {
                manager_clone.mark_dev_stale();
            },
            move |cand| dev_manager.validate_global_dev_candidate(cand),
        );
    });
    Ok(true)
}

fn run_file_plan(
    shared: &Arc<CleanupShared>,
    plan: FilePlan,
    cancel: Arc<AtomicBool>,
    guard: OpGuard,
    started_ms: i64,
    on_finish: impl FnOnce(),
    dev_revalidate: impl Fn(&muxlayer_cleanup::types::Candidate) -> Result<(), (String, String)>,
) {
    let cancel_fn = || cancel.load(Ordering::SeqCst);
    let before_avail = volume_available_bytes(&shared.quarantine_root);
    let policy_load = shared.try_policy_now();
    let policy_ref = policy_load.as_ref().ok();
    let total = plan.items.len();
    let mut outcomes: Vec<FilePlanOutcome> = Vec::with_capacity(total);
    let mut cancelled = false;
    let mut noted_running: Option<(Vec<muxlayer_cleanup::app::RunningApp>, bool)> = None;

    #[derive(Default, Clone)]
    struct GroupState {
        keep_ok: bool,
        keep_error: Option<String>,
        copy_errors: HashMap<String, String>,
    }
    let mut groups: HashMap<String, GroupState> = HashMap::new();
    let history_item_errors: std::cell::RefCell<Vec<String>> = std::cell::RefCell::new(Vec::new());

    let item_outcome = |seq: usize,
                        item: &FilePlanItem,
                        status: &str,
                        freed: u64,
                        quar: u64,
                        files_deleted: u64,
                        code: Option<&str>,
                        reason: Option<&str>,
                        entry_id: Option<&str>|
     -> FilePlanOutcome {
        if let Ok(conn) = shared.db.get() {
            if let Err(e) = store::update_file_history_item(
                &conn,
                &plan.id,
                seq,
                &store::FileHistoryOutcome {
                    status: match status {
                        "completed" => "Completed",
                        "partially_completed" => "PartiallyCompleted",
                        "skipped" => "Skipped",
                        "blocked" => "Blocked",
                        "failed" => "Failed",
                        "cancelled" => "Cancelled",
                        _ => "Failed",
                    },
                    freed_bytes: freed,
                    quarantined_bytes: quar,
                    files_deleted,
                    reason_code: code.map(|s| s.to_string()),
                    reason: reason.map(|s| s.to_string()),
                },
            ) {
                history_item_errors
                    .borrow_mut()
                    .push(format!("历史明细写入失败：{}", e.message));
            }
        } else {
            history_item_errors
                .borrow_mut()
                .push("历史明细写入失败：数据库连接不可用".to_string());
        }
        FilePlanOutcome {
            seq,
            item_id: item.id.clone(),
            title: item.title.clone(),
            path: item.path.clone(),
            action: item.mode.clone(),
            status: status.to_string(),
            freed_bytes: freed,
            quarantined_bytes: quar,
            files_deleted,
            reason_code: code.map(|s| s.to_string()),
            reason: reason.map(|s| s.to_string()),
            entry_id: entry_id.map(|s| s.to_string()),
            group_id: item.group_id.clone(),
        }
    };

    for (seq, item) in plan.items.iter().enumerate() {
        if cancel_fn() {
            cancelled = true;
        }
        if cancelled {
            outcomes.push(item_outcome(
                seq,
                item,
                "cancelled",
                0,
                0,
                0,
                Some("CANCELLED"),
                Some("已取消，未执行"),
                None,
            ));
            continue;
        }
        if let Ok(conn) = shared.db.get() {
            if let Err(e) = store::mark_file_history_item_running(&conn, &plan.id, seq) {
                history_item_errors
                    .borrow_mut()
                    .push(format!("历史明细状态写入失败：{}", e.message));
            }
        } else {
            history_item_errors
                .borrow_mut()
                .push("历史明细状态写入失败：数据库连接不可用".to_string());
        }
        // R7: if protection rules could not be read, abort every item instead
        // of proceeding with an empty policy.
        let Some(policy) = policy_ref else {
            let msg = policy_load
                .as_ref()
                .err()
                .map(|e| e.message.clone())
                .unwrap_or_else(|| "保护规则不可用".to_string());
            outcomes.push(item_outcome(
                seq,
                item,
                "failed",
                0,
                0,
                0,
                Some("PROTECTION_UNAVAILABLE"),
                Some(&format!("保护规则读取失败，已中止执行：{msg}")),
                None,
            ));
            continue;
        };
        // --- protection / exclusion re-check ---
        // Purge only deletes already-quarantined copies inside the app's own
        // quarantine root; the original path may legitimately sit under the
        // app-data protection (or another protected location), so policy
        // checks apply to quarantine-mode moves, not to purge mode.
        if item.mode != "purge" {
            let path = Path::new(&item.target.path);
            if policy.is_excluded(path) {
                outcomes.push(item_outcome(
                    seq,
                    item,
                    "skipped",
                    0,
                    0,
                    0,
                    Some("EXCLUDED"),
                    Some("路径已被排除"),
                    None,
                ));
                continue;
            }
            let blocked = if item.allow_system_paths {
                policy.user_protection_reason(path)
            } else {
                policy
                    .is_protected(path)
                    .or_else(|| policy.user_protection_reason(path))
            };
            if let Some(reason) = blocked {
                outcomes.push(item_outcome(
                    seq,
                    item,
                    "skipped",
                    0,
                    0,
                    0,
                    Some("PROTECTED"),
                    Some(&format!("受保护：{reason}")),
                    None,
                ));
                continue;
            }
        }
        // --- developer artifact revalidation (global candidate path) ---
        if item.mode != "purge" {
            if let Some(dev) = item.dev_candidate.as_ref() {
                if let Err((code, reason)) = dev_revalidate(dev) {
                    outcomes.push(item_outcome(
                        seq,
                        item,
                        "skipped",
                        0,
                        0,
                        0,
                        Some(&code),
                        Some(&reason),
                        None,
                    ));
                    continue;
                }
            }
        }
        // --- running application guard (app uninstall / associated data) ---
        if item.app_must_be_stopped {
            if noted_running.is_none() || item.mode == "quarantine" && item.app_bundle_id.is_some()
            {
                noted_running = Some(super::platform::running_apps());
            }
            let (running, known) = noted_running.as_ref().expect("running cache");
            if !*known {
                outcomes.push(item_outcome(
                    seq,
                    item,
                    "skipped",
                    0,
                    0,
                    0,
                    Some("APP_STATUS_UNKNOWN"),
                    Some("无法确认应用是否正在运行，保守跳过"),
                    None,
                ));
                continue;
            }
            let app_running = running.iter().any(|r| {
                if let (Some(rb), Some(b)) = (r.bundle_id.as_deref(), item.app_bundle_id.as_deref())
                {
                    if rb.eq_ignore_ascii_case(b) {
                        return true;
                    }
                }
                if let (Some(rp), Some(ap)) = (r.path.as_deref(), item.app_path.as_deref()) {
                    if Path::new(rp).starts_with(Path::new(ap))
                        || Path::new(ap).starts_with(Path::new(rp))
                    {
                        return true;
                    }
                }
                false
            });
            if app_running {
                outcomes.push(item_outcome(
                    seq,
                    item,
                    "skipped",
                    0,
                    0,
                    0,
                    Some("APP_RUNNING"),
                    Some("应用正在运行，请先退出后重试"),
                    None,
                ));
                continue;
            }
        }
        // --- duplicate group verification ---
        if item.mode == "quarantine" {
            if let Some(group_id) = item.group_id.as_deref() {
                let entry = groups.entry(group_id.to_string()).or_insert_with(|| {
                    let mut gs = GroupState {
                        keep_ok: true,
                        keep_error: None,
                        copy_errors: HashMap::new(),
                    };
                    match item.group_keep.as_ref() {
                        None => {
                            gs.keep_ok = false;
                            gs.keep_error = Some("MISSING_KEEP".to_string());
                        }
                        Some(keep) => {
                            if let Err(e) = verify_duplicate_keep(keep, &cancel_fn) {
                                gs.keep_ok = false;
                                gs.keep_error = Some(e);
                            }
                        }
                    }
                    let sha = item.sha256.as_deref().unwrap_or("");
                    for other in plan
                        .items
                        .iter()
                        .filter(|o| o.group_id.as_deref() == Some(group_id))
                    {
                        if let Some(ident) = other.copy_identity.as_ref() {
                            if let Some(keep) = other.group_keep.as_ref() {
                                if keep.path == other.path {
                                    gs.copy_errors
                                        .insert(other.path.clone(), "KEEP_IS_TARGET".to_string());
                                    continue;
                                }
                            }
                            if let Err(e) = verify_duplicate_copy(
                                Path::new(&other.path),
                                ident,
                                sha,
                                &cancel_fn,
                            ) {
                                gs.copy_errors.insert(other.path.clone(), e);
                            }
                        }
                    }
                    gs
                });
                if !entry.keep_ok {
                    let code = match entry.keep_error.as_deref() {
                        Some("hash_mismatch") => "GROUP_KEEP_HASH_MISMATCH",
                        Some("cancelled") => "CANCELLED",
                        _ => "GROUP_KEEP_INVALID",
                    };
                    outcomes.push(item_outcome(
                        seq,
                        item,
                        "skipped",
                        0,
                        0,
                        0,
                        Some(code),
                        Some("保留副本已变化或不可用，整组停止清理"),
                        None,
                    ));
                    continue;
                }
                if let Some(err) = entry.copy_errors.get(&item.path).cloned() {
                    let (code, reason) = match err.as_str() {
                        "hash_mismatch" => {
                            ("COPY_HASH_MISMATCH", "待清理副本内容与扫描时不一致，已跳过")
                        }
                        "cancelled" => ("CANCELLED", "已取消"),
                        _ => ("COPY_CHANGED", "待清理副本已变化，已跳过"),
                    };
                    outcomes.push(item_outcome(
                        seq,
                        item,
                        "skipped",
                        0,
                        0,
                        0,
                        Some(code),
                        Some(reason),
                        None,
                    ));
                    continue;
                }
            }
        }
        match item.mode.as_str() {
            "quarantine" => {
                // Duplicate groups: the keep copy was fully SHA-verified once
                // when the group state was initialized. Before each move only
                // re-check its cheap identity (dev/ino/size/mtime/blocks); a
                // full re-hash happens only if that identity changed.
                if let (Some(group_id), Some(keep)) =
                    (item.group_id.as_deref(), item.group_keep.as_ref())
                {
                    if let Err(present_err) = verify_duplicate_keep_present(keep) {
                        let e = verify_duplicate_keep(keep, &cancel_fn)
                            .err()
                            .unwrap_or(present_err);
                        if let Some(gs) = groups.get_mut(group_id) {
                            gs.keep_ok = false;
                            gs.keep_error = Some(e.clone());
                        }
                        let code = if e == "cancelled" {
                            "CANCELLED"
                        } else if e == "hash_mismatch" {
                            "GROUP_KEEP_HASH_MISMATCH"
                        } else {
                            "GROUP_KEEP_INVALID"
                        };
                        outcomes.push(item_outcome(
                            seq,
                            item,
                            "skipped",
                            0,
                            0,
                            0,
                            Some(code),
                            Some("保留副本已变化或不可用，整组停止清理"),
                            None,
                        ));
                        continue;
                    }
                }
                // Identity/tree snapshot is re-verified inside `quarantine_move`
                // through the open parent fd immediately before renameat.
                let entry_id = Uuid::new_v4().to_string();
                let planned_qpath = shared
                    .quarantine_root
                    .join(&plan.id)
                    .join(&entry_id)
                    .join(basename(&item.path));
                let moving = QuarantineEntry {
                    entry_id: entry_id.clone(),
                    plan_id: plan.id.clone(),
                    item_id: item.id.clone(),
                    kind: item.target.kind.clone(),
                    source: item.source.clone(),
                    title: item.title.clone(),
                    category: item.category.clone(),
                    rule_id: item.rule_id.clone(),
                    risk: item.risk.clone(),
                    reason: item.reason.clone(),
                    original_path: item.target.path.clone(),
                    quarantine_path: planned_qpath.to_string_lossy().into_owned(),
                    dev: item.target.identity.dev as i64,
                    ino: item.target.identity.ino as i64,
                    bytes: item.allocated_bytes as i64,
                    logical_bytes: item.logical_bytes as i64,
                    files: item.files as i64,
                    state: "moving".to_string(),
                    error: None,
                    created_at: now_rfc(),
                    restored_at: None,
                    purged_at: None,
                    lossy: false,
                };
                if let Err(e) = shared.with_conn(|c| store::insert_quarantine(c, &moving)) {
                    outcomes.push(item_outcome(
                        seq,
                        item,
                        "failed",
                        0,
                        0,
                        0,
                        Some("HISTORY_DB_FAILED"),
                        Some(&format!("隔离记录写入失败：{}", e.message)),
                        None,
                    ));
                    continue;
                }
                match quarantine_move(
                    &PathBuf::from(&item.target.path),
                    &shared.quarantine_root,
                    &plan.id,
                    &entry_id,
                    &item.target,
                ) {
                    Ok(moved) => {
                        // Duplicate groups: stop the rest of the group if the
                        // keep copy vanished or changed while we moved a copy.
                        if let (Some(group_id), Some(keep)) =
                            (item.group_id.as_deref(), item.group_keep.as_ref())
                        {
                            if verify_duplicate_keep_present(keep).is_err() {
                                if let Some(gs) = groups.get_mut(group_id) {
                                    gs.keep_ok = false;
                                    gs.keep_error = Some("changed".to_string());
                                }
                            }
                        }
                        let mark = shared.with_conn(|c| {
                            store::quarantine_mark_quarantined(
                                c,
                                &entry_id,
                                &moved.quarantine_path,
                                moved.dev as i64,
                                moved.ino as i64,
                                moved.allocated_bytes as i64,
                                moved.logical_bytes as i64,
                                moved.files as i64,
                            )
                        });
                        if let Err(e) = mark {
                            // File is safely in quarantine but its journal state
                            // could not be persisted. Keep the intermediate
                            // `moving` row so reconciliation can advance it from
                            // disk facts instead of pinning a dead state.
                            outcomes.push(item_outcome(
                                seq,
                                item,
                                "failed",
                                0,
                                moved.allocated_bytes,
                                moved.files,
                                Some("QUARANTINE_STATE_WRITE_FAILED"),
                                Some(&format!(
                                    "文件已移入隔离区，但隔离记录状态写入失败，待对账确认：{}",
                                    e.message
                                )),
                                Some(&entry_id),
                            ));
                        } else {
                            outcomes.push(item_outcome(
                                seq,
                                item,
                                "completed",
                                0,
                                moved.allocated_bytes,
                                moved.files,
                                Some("QUARANTINED"),
                                Some("已移入隔离区（尚未释放空间，可在隔离区恢复）"),
                                Some(&entry_id),
                            ));
                        }
                    }
                    Err(e) => {
                        let (status, code, reason) = map_move_error(e.kind, &e.message);
                        let mark_err = shared
                            .with_conn(|c| {
                                store::quarantine_mark_state(
                                    c,
                                    &entry_id,
                                    "failed",
                                    Some(&e.message),
                                )
                            })
                            .err();
                        let reason_text = match mark_err {
                            Some(me) => Some(format!(
                                "{}；状态写入失败：{}",
                                reason.as_deref().unwrap_or(&e.message),
                                me.message
                            )),
                            None => reason.clone(),
                        };
                        outcomes.push(item_outcome(
                            seq,
                            item,
                            status,
                            0,
                            0,
                            0,
                            Some(code),
                            reason_text.as_deref(),
                            Some(&entry_id),
                        ));
                    }
                }
            }
            "purge" => {
                let Some(entry_id) = item.entry_id.as_deref() else {
                    outcomes.push(item_outcome(
                        seq,
                        item,
                        "failed",
                        0,
                        0,
                        0,
                        Some("ENTRY_MISSING"),
                        Some("缺少隔离条目"),
                        None,
                    ));
                    continue;
                };
                let entry = match shared.with_conn(|c| store::quarantine_get(c, entry_id)) {
                    Ok(Some(e)) => e,
                    Ok(None) => {
                        outcomes.push(item_outcome(
                            seq,
                            item,
                            "skipped",
                            0,
                            0,
                            0,
                            Some("ENTRY_GONE"),
                            Some("隔离条目不存在"),
                            None,
                        ));
                        continue;
                    }
                    Err(e) => {
                        outcomes.push(item_outcome(
                            seq,
                            item,
                            "failed",
                            0,
                            0,
                            0,
                            Some("HISTORY_DB_FAILED"),
                            Some(&e.message),
                            None,
                        ));
                        continue;
                    }
                };
                if entry.state != "quarantined" {
                    outcomes.push(item_outcome(
                        seq,
                        item,
                        "skipped",
                        0,
                        0,
                        0,
                        Some("ENTRY_STATE_CHANGED"),
                        Some("隔离条目状态已变化，未清空"),
                        Some(entry_id),
                    ));
                    continue;
                }
                if let Err(e) =
                    shared.with_conn(|c| store::quarantine_mark_state(c, entry_id, "purging", None))
                {
                    outcomes.push(item_outcome(
                        seq,
                        item,
                        "failed",
                        0,
                        0,
                        0,
                        Some("HISTORY_DB_FAILED"),
                        Some(&format!("隔离记录状态写入失败：{}", e.message)),
                        Some(entry_id),
                    ));
                    continue;
                }
                let qpath = PathBuf::from(&entry.quarantine_path);
                match purge_quarantined(
                    &shared.quarantine_root,
                    &qpath,
                    entry.dev as u64,
                    entry.ino as u64,
                    &entry.kind,
                    &cancel_fn,
                ) {
                    Ok(res) => match res.status {
                        OutcomeStatus::Completed => {
                            remove_empty_dirs(
                                &shared.quarantine_root,
                                &[&entry.plan_id, &entry.entry_id],
                            );
                            let mark = shared.with_conn(|c| {
                                store::quarantine_mark_purged(c, entry_id, &now_rfc())
                            });
                            if let Err(e) = mark {
                                // Keep `purging`; reconciliation checks whether
                                // the quarantined path is gone and finishes the
                                // purged transition (or flags manual review).
                                outcomes.push(item_outcome(
                                    seq,
                                    item,
                                    "failed",
                                    res.freed_bytes,
                                    0,
                                    res.files_deleted,
                                    Some("PURGE_STATE_WRITE_FAILED"),
                                    Some(&format!(
                                        "内容已删除，但隔离记录状态写入失败，待对账确认：{}",
                                        e.message
                                    )),
                                    Some(entry_id),
                                ));
                            } else {
                                outcomes.push(item_outcome(
                                    seq,
                                    item,
                                    "completed",
                                    res.freed_bytes,
                                    0,
                                    res.files_deleted,
                                    Some("PURGED"),
                                    Some("已彻底删除，不可恢复"),
                                    Some(entry_id),
                                ));
                            }
                        }
                        OutcomeStatus::Cancelled => {
                            cancelled = true;
                            let mark = shared.with_conn(|c| {
                                if res.files_deleted > 0 {
                                    store::quarantine_mark_state(
                                        c,
                                        entry_id,
                                        "recovery_required",
                                        Some("清空中途取消，已删除部分内容，需人工检查"),
                                    )
                                } else {
                                    store::quarantine_mark_state(c, entry_id, "quarantined", None)
                                }
                            });
                            let note = mark.err().map(|e| format!("；状态写入失败：{}", e.message));
                            outcomes.push(item_outcome(
                                seq,
                                item,
                                "cancelled",
                                res.freed_bytes,
                                0,
                                res.files_deleted,
                                Some("CANCELLED"),
                                Some(&format!(
                                    "已取消，已删除部分不恢复{}",
                                    note.unwrap_or_default()
                                )),
                                Some(entry_id),
                            ));
                        }
                        OutcomeStatus::PartiallyCompleted => {
                            let mark = shared.with_conn(|c| {
                                store::quarantine_mark_state(
                                    c,
                                    entry_id,
                                    "recovery_required",
                                    Some("清空过程中部分完成，请检查隔离区"),
                                )
                            });
                            let note = mark.err().map(|e| format!("；状态写入失败：{}", e.message));
                            outcomes.push(item_outcome(
                                seq,
                                item,
                                "partially_completed",
                                res.freed_bytes,
                                0,
                                res.files_deleted,
                                Some("PARTIAL"),
                                Some(&format!(
                                    "部分内容未能删除，已保留剩余内容{}",
                                    note.unwrap_or_default()
                                )),
                                Some(entry_id),
                            ));
                        }
                        _ => {
                            let mark = shared.with_conn(|c| {
                                if res.files_deleted > 0 {
                                    store::quarantine_mark_state(
                                        c,
                                        entry_id,
                                        "recovery_required",
                                        Some("清空未完成且已删除部分内容，需人工检查"),
                                    )
                                } else {
                                    store::quarantine_mark_state(c, entry_id, "quarantined", None)
                                }
                            });
                            let note = mark.err().map(|e| format!("；状态写入失败：{}", e.message));
                            outcomes.push(item_outcome(
                                seq,
                                item,
                                "failed",
                                res.freed_bytes,
                                0,
                                res.files_deleted,
                                Some("PURGE_FAILED"),
                                Some(&format!(
                                    "{}{}",
                                    res.reason.as_deref().unwrap_or("清空失败"),
                                    note.unwrap_or_default()
                                )),
                                Some(entry_id),
                            ));
                        }
                    },
                    Err(e) => {
                        // Determine the real on-disk state instead of leaving
                        // the journal stuck in `purging` (invisible to active
                        // usage/counts): if the quarantine path still exists
                        // restore `quarantined`; otherwise mark recovery_required.
                        let q_exists = std::fs::symlink_metadata(&qpath).is_ok();
                        let next_state = if e.kind == "changed" || !q_exists {
                            "recovery_required"
                        } else {
                            "quarantined"
                        };
                        let mark = shared.with_conn(|c| {
                            store::quarantine_mark_state(c, entry_id, next_state, Some(&e.message))
                        });
                        let note = mark.err().map(|e| format!("；状态写入失败：{}", e.message));
                        let (status, code) = match e.kind {
                            "changed" => ("skipped", "ENTRY_CHANGED"),
                            "permission_denied" => ("blocked", "PERMISSION_DENIED"),
                            "invalid_path" => ("blocked", "INVALID_PATH"),
                            _ => ("failed", "PURGE_FAILED"),
                        };
                        outcomes.push(item_outcome(
                            seq,
                            item,
                            status,
                            0,
                            0,
                            0,
                            Some(code),
                            Some(&format!("{}{}", e.message, note.unwrap_or_default())),
                            Some(entry_id),
                        ));
                    }
                }
            }
            _ => {
                outcomes.push(item_outcome(
                    seq,
                    item,
                    "failed",
                    0,
                    0,
                    0,
                    Some("UNSUPPORTED"),
                    Some("不支持的动作"),
                    None,
                ));
            }
        }
    }

    // ---- totals / final status ----
    let mut totals = FilePlanResultTotals {
        items: total,
        ..Default::default()
    };
    for o in &outcomes {
        match o.status.as_str() {
            "completed" => totals.completed += 1,
            "partially_completed" => totals.partially_completed += 1,
            "skipped" => totals.skipped += 1,
            "blocked" => totals.blocked += 1,
            "failed" => totals.failed += 1,
            "cancelled" => totals.cancelled += 1,
            _ => totals.failed += 1,
        }
        totals.freed_bytes = totals.freed_bytes.saturating_add(o.freed_bytes);
        totals.quarantined_bytes = totals.quarantined_bytes.saturating_add(o.quarantined_bytes);
        totals.files_deleted = totals.files_deleted.saturating_add(o.files_deleted);
        if matches!(o.status.as_str(), "skipped" | "blocked" | "cancelled") {
            if let Some(it) = plan.items.get(o.seq) {
                totals.skipped_bytes = totals.skipped_bytes.saturating_add(it.allocated_bytes);
            }
        }
        if o.status == "failed" {
            if let Some(it) = plan.items.get(o.seq) {
                totals.failed_bytes = totals.failed_bytes.saturating_add(it.allocated_bytes);
            }
        }
    }
    let success = totals.completed + totals.partially_completed;
    // A plan where every item was conservatively skipped/blocked (e.g. files
    // changed after scanning or protected right before execution) is not a
    // failure: nothing was attempted. Record it as partially_completed with
    // zero completed items so the UI and history show “Skipped”.
    let all_skipped = !cancelled
        && total > 0
        && success == 0
        && totals.failed == 0
        && (totals.skipped > 0 || totals.blocked > 0);
    let status = if cancelled {
        "cancelled"
    } else if success as usize == total {
        "completed"
    } else if success > 0 || all_skipped {
        "partially_completed"
    } else {
        "failed"
    };
    let after_avail = volume_available_bytes(&shared.quarantine_root);
    let observed = match (before_avail, after_avail) {
        (Some(a), Some(b)) => Some(b as i64 - a as i64),
        _ => None,
    };
    let finished_ms = now_ms();
    let item_history_failed = !history_item_errors.borrow().is_empty();
    let history_status = if item_history_failed {
        // Per-item outcome rows could not be persisted: never finalize the
        // header as Completed/PartiallyCompleted. Mark it for recovery so the
        // next reconcile recomputes counters from the item rows.
        "RecoveryRequired"
    } else {
        match status {
            "completed" => "Completed",
            "partially_completed" => "PartiallyCompleted",
            "cancelled" => "Cancelled",
            _ => "Failed",
        }
    };
    let summary = format!(
        "{}：完成 {} 项，部分完成 {}，跳过 {}，阻塞 {}，失败 {}，取消 {}；移入隔离区 {:.2} MB，永久释放 {:.2} MB",
        plan.title,
        totals.completed,
        totals.partially_completed,
        totals.skipped,
        totals.blocked,
        totals.failed,
        totals.cancelled,
        totals.quarantined_bytes as f64 / 1_048_576.0,
        totals.freed_bytes as f64 / 1_048_576.0,
    );
    let mut history_errors: Vec<String> = Vec::new();
    if let Err(e) = shared.with_conn(|c| {
        store::finish_file_history(
            c,
            &plan.id,
            history_status,
            &now_rfc(),
            observed,
            Some(&summary),
        )
    }) {
        history_errors.push(format!("清理历史写入失败：{}", e.message));
    }
    history_errors.extend(history_item_errors.borrow().iter().cloned());
    let history_error = if history_errors.is_empty() {
        None
    } else {
        Some(history_errors.join("；"))
    };
    if let Some(e) = &history_error {
        eprintln!("[cleanup] file history state write failed: {e}");
    }
    let result = FilePlanResult {
        plan_id: plan.id.clone(),
        source: plan.source.clone(),
        title: plan.title.clone(),
        status: status.to_string(),
        started_at_ms: started_ms,
        finished_at_ms: finished_ms,
        outcomes,
        totals,
        observed_volume_delta_bytes: observed,
        history_error,
        error_message: None,
    };
    {
        if let Ok(mut store) = shared.plans.lock() {
            if let Some(p) = store.plans.get_mut(&plan.id) {
                p.state = status.to_string();
            }
            store.active = None;
            store.results.insert(plan.id.clone(), result);
            // Keep recent results bounded; the dialog only needs the latest few.
            while store.results.len() > 8 {
                let oldest = store
                    .results
                    .iter()
                    .filter(|(k, _)| k.as_str() != plan.id.as_str())
                    .min_by_key(|(_, r)| r.finished_at_ms)
                    .map(|(k, _)| k.clone());
                match oldest {
                    Some(k) => {
                        store.results.remove(&k);
                    }
                    None => break,
                }
            }
        }
    }
    if let Ok(mut slot) = shared.op_cancel.lock() {
        *slot = None;
    }
    shared.bump_generation();
    on_finish();
    drop(guard);
}

pub fn cancel_file_plan(shared: &CleanupShared, plan_id: &str) -> Result<bool, AppError> {
    let store = shared
        .plans
        .lock()
        .map_err(|_| AppError::internal("计划存储不可用"))?;
    if store.active.as_deref() == Some(plan_id) {
        if let Ok(slot) = shared.op_cancel.lock() {
            if let Some(flag) = slot.as_ref() {
                flag.store(true, Ordering::SeqCst);
                return Ok(true);
            }
        }
    }
    drop(store);
    // Pending plan can be cancelled directly.
    let mut store = shared
        .plans
        .lock()
        .map_err(|_| AppError::internal("计划存储不可用"))?;
    if let Some(p) = store.plans.get_mut(plan_id) {
        if p.state == "pending" {
            p.state = "cancelled".to_string();
            return Ok(true);
        }
    }
    Err(AppError::new("NOT_FOUND", "没有可取消的清理计划"))
}

pub fn file_plan_result(
    shared: &CleanupShared,
    plan_id: &str,
) -> Result<Option<FilePlanResult>, AppError> {
    let store = shared
        .plans
        .lock()
        .map_err(|_| AppError::internal("计划存储不可用"))?;
    if let Some(r) = store.results.get(plan_id) {
        return Ok(Some(r.clone()));
    }
    if let Some(p) = store.plans.get(plan_id) {
        if p.state == "cancelled" {
            return Ok(Some(FilePlanResult {
                plan_id: p.id.clone(),
                source: p.source.clone(),
                title: p.title.clone(),
                status: "cancelled".to_string(),
                started_at_ms: p.created_at_ms,
                finished_at_ms: now_ms(),
                outcomes: Vec::new(),
                totals: FilePlanResultTotals {
                    items: p.items.len(),
                    cancelled: p.items.len() as u32,
                    ..Default::default()
                },
                observed_volume_delta_bytes: None,
                history_error: None,
                error_message: Some("计划已取消".to_string()),
            }));
        }
        if p.state == "expired" {
            return Err(AppError::new(
                "PLAN_EXPIRED",
                "清理计划已过期，请重新生成计划",
            ));
        }
        return Ok(None);
    }
    Err(AppError::new("NOT_FOUND", "清理计划不存在或已失效"))
}

// ---------------------------------------------------------------------------
// Quarantine: reconcile, list, restore, purge
// ---------------------------------------------------------------------------

fn lstat_kind(path: &Path) -> Option<(String, u64, u64)> {
    use muxlayer_cleanup::fsmeta::MetaExt;
    let meta = std::fs::symlink_metadata(path).ok()?;
    let ft = meta.file_type();
    let kind = if ft.is_file() {
        "file"
    } else if ft.is_dir() {
        "dir"
    } else if ft.is_symlink() {
        "symlink"
    } else {
        "other"
    };
    Some((kind.to_string(), meta.dev(), meta.ino()))
}

/// Startup reconciliation of the two-phase quarantine journal. Read-only
/// checks; never deletes anything.
pub fn reconcile_quarantine(shared: &CleanupShared) -> Result<(), AppError> {
    let entries = shared.with_conn(store::quarantine_list_all)?;
    for e in entries {
        match e.state.as_str() {
            "moving" | "failed" => {
                let orig = lstat_kind(Path::new(&e.original_path));
                let quar = lstat_kind(Path::new(&e.quarantine_path));
                match (orig, quar) {
                    (Some(_), None) => {
                        if e.state == "moving" {
                            shared.with_conn(|c| {
                                store::quarantine_mark_state(
                                    c,
                                    &e.entry_id,
                                    "failed",
                                    Some("上次移动未完成，原文件保持原样"),
                                )
                            })?;
                        }
                    }
                    (None, Some((kind, dev, ino))) => {
                        if dev == e.dev as u64 && ino == e.ino as u64 && kind == e.kind {
                            shared.with_conn(|c| {
                                store::quarantine_mark_state(c, &e.entry_id, "quarantined", None)
                            })?;
                        } else {
                            shared.with_conn(|c| {
                                store::quarantine_mark_state(
                                    c,
                                    &e.entry_id,
                                    "recovery_required",
                                    Some("隔离文件身份与记录不一致"),
                                )
                            })?;
                        }
                    }
                    (Some(_), Some(_)) => {
                        shared.with_conn(|c| {
                            store::quarantine_mark_state(
                                c,
                                &e.entry_id,
                                "recovery_required",
                                Some("原路径与隔离区同时存在，需人工检查"),
                            )
                        })?;
                    }
                    (None, None) => {
                        shared.with_conn(|c| {
                            store::quarantine_mark_state(
                                c,
                                &e.entry_id,
                                "recovery_required",
                                Some("原路径与隔离文件均不存在"),
                            )
                        })?;
                    }
                }
            }
            "restoring" => {
                let orig = lstat_kind(Path::new(&e.original_path));
                let quar = lstat_kind(Path::new(&e.quarantine_path));
                match (orig, quar) {
                    (Some((kind, dev, ino)), None)
                        if dev == e.dev as u64 && ino == e.ino as u64 && kind == e.kind =>
                    {
                        shared.with_conn(|c| {
                            store::quarantine_mark_restored(c, &e.entry_id, &now_rfc())
                        })?;
                    }
                    (None, Some((kind, dev, ino)))
                        if dev == e.dev as u64 && ino == e.ino as u64 && kind == e.kind =>
                    {
                        shared.with_conn(|c| {
                            store::quarantine_mark_state(c, &e.entry_id, "quarantined", None)
                        })?;
                    }
                    _ => {
                        shared.with_conn(|c| {
                            store::quarantine_mark_state(
                                c,
                                &e.entry_id,
                                "recovery_required",
                                Some("上次恢复未完成，原路径与隔离文件状态需人工检查"),
                            )
                        })?;
                    }
                }
            }
            "quarantined" => match lstat_kind(Path::new(&e.quarantine_path)) {
                Some((kind, dev, ino)) => {
                    if dev != e.dev as u64 || ino != e.ino as u64 || kind != e.kind {
                        shared.with_conn(|c| {
                            store::quarantine_mark_state(
                                c,
                                &e.entry_id,
                                "recovery_required",
                                Some("隔离文件身份与记录不一致"),
                            )
                        })?;
                    }
                }
                None => {
                    shared.with_conn(|c| {
                        store::quarantine_mark_state(
                            c,
                            &e.entry_id,
                            "recovery_required",
                            Some("隔离文件缺失"),
                        )
                    })?;
                }
            },
            "purging" => {
                // If the quarantined object is gone, the purge actually
                // completed before the crash; otherwise require manual review.
                match lstat_kind(Path::new(&e.quarantine_path)) {
                    None => {
                        shared.with_conn(|c| {
                            store::quarantine_mark_purged(c, &e.entry_id, &now_rfc())
                        })?;
                    }
                    Some(_) => {
                        shared.with_conn(|c| {
                            store::quarantine_mark_state(
                                c,
                                &e.entry_id,
                                "recovery_required",
                                Some("上次清空未完成且隔离文件仍存在，需人工检查"),
                            )
                        })?;
                    }
                }
            }
            _ => {}
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuarantineEntryView {
    pub entry_id: String,
    pub plan_id: String,
    pub item_id: String,
    pub kind: String,
    pub source: String,
    pub title: String,
    pub category: String,
    pub rule_id: String,
    pub risk: String,
    pub reason: String,
    pub original_path: String,
    pub quarantine_path: String,
    pub bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub state: String,
    pub error: Option<String>,
    pub created_at: String,
    pub restored_at: Option<String>,
    pub purged_at: Option<String>,
    pub present: bool,
    pub recoverable: bool,
}

impl QuarantineEntryView {
    fn from_entry(e: QuarantineEntry) -> Self {
        let active = matches!(
            e.state.as_str(),
            "quarantined" | "moving" | "recovery_required"
        );
        let present = if matches!(
            e.state.as_str(),
            "quarantined" | "moving" | "recovery_required"
        ) {
            match lstat_kind(Path::new(&e.quarantine_path)) {
                Some((kind, dev, ino)) => {
                    dev == e.dev as u64 && ino == e.ino as u64 && kind == e.kind
                }
                None => false,
            }
        } else {
            false
        };
        let recoverable = e.state == "quarantined" && present;
        Self {
            entry_id: e.entry_id,
            plan_id: e.plan_id,
            item_id: e.item_id,
            kind: e.kind,
            source: e.source,
            title: e.title,
            category: e.category,
            rule_id: e.rule_id,
            risk: e.risk,
            reason: e.reason,
            original_path: e.original_path,
            quarantine_path: e.quarantine_path,
            bytes: e.bytes.max(0) as u64,
            logical_bytes: e.logical_bytes.max(0) as u64,
            files: e.files.max(0) as u64,
            state: if active && e.state == "quarantined" && !present {
                "recovery_required".to_string()
            } else {
                e.state
            },
            error: e.error,
            created_at: e.created_at,
            restored_at: e.restored_at,
            purged_at: e.purged_at,
            present,
            recoverable,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuarantineListView {
    pub entries: Vec<QuarantineEntryView>,
    pub count: u32,
    pub total_count: u32,
    pub active_count: u32,
    pub active_bytes: u64,
    pub auto_purge_days: u32,
}

pub fn list_quarantine(
    shared: &CleanupShared,
    offset: u32,
    limit: u32,
) -> Result<QuarantineListView, AppError> {
    let limit = limit.clamp(1, 500);
    let (entries, total_count) = shared.with_conn(|c| {
        Ok::<_, AppError>((
            store::quarantine_list_page(c, offset, limit)?,
            store::quarantine_count(c)?,
        ))
    })?;
    let (active_count, active_bytes) = shared.with_conn(store::quarantine_usage)?;
    let auto_purge_days = shared
        .load_settings()
        .map(|s| s.quarantine_auto_purge_days)
        .unwrap_or(0);
    let count = entries.len() as u32;
    Ok(QuarantineListView {
        entries: entries
            .into_iter()
            .map(QuarantineEntryView::from_entry)
            .collect(),
        count,
        total_count,
        active_count,
        active_bytes,
        auto_purge_days,
    })
}

/// Restore one quarantined entry to its original path. Never overwrites an
/// existing file; conflict keeps the entry safely in quarantine.
pub fn restore_entry(
    manager: &Arc<CleanupManager>,
    entry_id: &str,
) -> Result<QuarantineEntryView, AppError> {
    let shared = manager.shared.clone();
    let manager = manager.clone();
    restore_entry_inner(&shared, entry_id, &move || manager.mark_dev_stale())
}

fn restore_entry_inner(
    shared: &Arc<CleanupShared>,
    entry_id: &str,
    on_stale: &dyn Fn(),
) -> Result<QuarantineEntryView, AppError> {
    let guard = OpGuard::acquire(shared)?;
    let entry = shared
        .with_conn(|c| store::quarantine_get(c, entry_id))?
        .ok_or_else(|| AppError::new("NOT_FOUND", "隔离条目不存在"))?;
    if entry.state != "quarantined" {
        return Err(AppError::new(
            "INVALID_STATE",
            match entry.state.as_str() {
                "restored" => "该条目已恢复",
                "purged" => "该条目已彻底删除，无法恢复",
                "recovery_required" => "该条目需要人工检查，禁止自动恢复",
                "restoring" => "该条目正在恢复中",
                _ => "该条目当前状态不可恢复",
            },
        ));
    }
    shared.ensure_quarantine_root()?;
    let expected = PlanTarget {
        path: entry.quarantine_path.clone(),
        kind: entry.kind.clone(),
        identity: FileIdentity {
            dev: entry.dev as u64,
            ino: entry.ino as u64,
            ino_hi: 0,
            size: 0,
            mtime_ns: 0,
            nlink: 0,
            blocks: 0,
            regular: entry.kind == "file",
        },
        tree: None,
    };
    let mut allowed_roots: Vec<PathBuf> = vec![shared.home.clone(), PathBuf::from("/Applications")];
    if let Ok(settings) = shared.load_settings() {
        for d in settings.app_extra_dirs {
            allowed_roots.push(PathBuf::from(d));
        }
    }
    let qpath = PathBuf::from(&entry.quarantine_path);
    let original = PathBuf::from(&entry.original_path);
    let history_id = Uuid::new_v4().to_string();
    // R7 two-phase restore intent: crash before the rename leaves the entry
    // in `restoring`; startup reconcile resolves it by checking whether the
    // original file reappeared with the recorded identity.
    if let Err(e) =
        shared.with_conn(|c| store::quarantine_mark_state(c, entry_id, "restoring", None))
    {
        return Err(AppError::new(
            "RESTORE_STATE_WRITE_FAILED",
            format!("无法写入恢复意图，已取消恢复：{}", e.message),
        ));
    }
    match restore_quarantined(
        &shared.quarantine_root,
        &qpath,
        &original,
        &expected,
        true,
        &allowed_roots,
    ) {
        Ok(moved) => {
            let at = now_rfc();
            if let Err(e) = shared.with_conn(|c| store::quarantine_mark_restored(c, entry_id, &at))
            {
                // Keep `restoring`; reconciliation sees the original present
                // (matching identity) and the quarantine path gone, and marks
                // the entry restored instead of pinning a dead state.
                shared.bump_generation();
                on_stale();
                drop(guard);
                return Err(AppError::new(
                    "RESTORE_STATE_WRITE_FAILED",
                    format!(
                        "文件已恢复到原路径，但隔离记录状态写入失败，待对账确认：{}",
                        e.message
                    ),
                ));
            }
            remove_empty_dirs(&shared.quarantine_root, &[&entry.plan_id, &entry.entry_id]);
            let history_res = shared.with_conn(|c| {
                store::insert_restore_history(
                    c,
                    &history_id,
                    "Completed",
                    &entry.original_path,
                    &entry.title,
                    Some("RESTORED"),
                    Some("已恢复到原路径"),
                    Some(&format!(
                        "已恢复：{} → {}",
                        entry.title, entry.original_path
                    )),
                    &at,
                )
            });
            shared.bump_generation();
            on_stale();
            drop(guard);
            let _ = moved;
            if let Err(e) = history_res {
                return Err(AppError::new(
                    "HISTORY_DB_FAILED",
                    format!("文件已恢复到原路径，但恢复历史写入失败：{}", e.message),
                ));
            }
            let updated = shared
                .with_conn(|c| store::quarantine_get(c, entry_id))?
                .ok_or_else(|| AppError::new("NOT_FOUND", "隔离条目不存在"))?;
            Ok(QuarantineEntryView::from_entry(updated))
        }
        Err(e) => {
            let at = now_rfc();
            let (code, msg, history_code, state) = match e.kind {
                "restore_conflict" => (
                    "RESTORE_CONFLICT",
                    "原位置已存在同名文件或目录，未覆盖任何内容；隔离副本已保留".to_string(),
                    "RESTORE_CONFLICT",
                    Some("quarantined"),
                ),
                "cross_volume" => (
                    "CROSS_VOLUME_UNSUPPORTED",
                    "原位置所在卷与隔离区不同，无法安全恢复".to_string(),
                    "CROSS_VOLUME_UNSUPPORTED",
                    Some("quarantined"),
                ),
                "parent_missing" | "parent_forbidden" => (
                    "RESTORE_PARENT_UNAVAILABLE",
                    "原位置的父目录不存在或不允许自动创建".to_string(),
                    "RESTORE_PARENT_UNAVAILABLE",
                    Some("quarantined"),
                ),
                "symlink" | "invalid_path" => (
                    "RESTORE_UNSAFE_PATH",
                    "原位置路径不安全（疑似符号链接或非法路径），已拒绝恢复".to_string(),
                    "RESTORE_UNSAFE_PATH",
                    Some("quarantined"),
                ),
                "changed" => (
                    "ENTRY_CHANGED",
                    "隔离文件身份与记录不一致，请人工检查".to_string(),
                    "ENTRY_CHANGED",
                    Some("recovery_required"),
                ),
                "permission_denied" => (
                    "PERMISSION_DENIED",
                    "没有权限恢复到此位置".to_string(),
                    "PERMISSION_DENIED",
                    Some("quarantined"),
                ),
                "recovery_required" => (
                    "RESTORE_VERIFY_FAILED",
                    "恢复已执行但结果校验失败，需重启对账".to_string(),
                    "RECOVERY_REQUIRED",
                    Some("recovery_required"),
                ),
                _ => (
                    "RESTORE_FAILED",
                    format!("恢复失败：{}", e.message),
                    "RESTORE_FAILED",
                    Some("quarantined"),
                ),
            };
            let mut state_note = String::new();
            if let Some(st) = state {
                if let Err(me) = shared
                    .with_conn(|c| store::quarantine_mark_state(c, entry_id, st, Some(&e.message)))
                {
                    state_note = format!("（状态写入失败：{}）", me.message);
                }
            }
            let mut hist_note = String::new();
            if let Err(he) = shared.with_conn(|c| {
                store::insert_restore_history(
                    c,
                    &history_id,
                    if code == "ENTRY_CHANGED" {
                        "RecoveryRequired"
                    } else {
                        "Failed"
                    },
                    &entry.original_path,
                    &entry.title,
                    Some(history_code),
                    Some(&msg),
                    Some(&format!("恢复失败：{}（{}）", entry.title, history_code)),
                    &at,
                )
            }) {
                hist_note = format!("；历史写入失败：{}", he.message);
            }
            Err(AppError::new(code, format!("{msg}{state_note}{hist_note}")))
        }
    }
}

/// Create a purge plan for explicit user-confirmed emptying of quarantine
/// entries. Deletion still happens only after the user confirms the plan.
pub fn create_purge_plan(
    shared: &CleanupShared,
    entry_ids: Vec<String>,
) -> Result<FilePlanView, AppError> {
    if entry_ids.is_empty() {
        return Err(AppError::new("INVALID_INPUT", "请选择要清空的隔离条目"));
    }
    if entry_ids.len() > 500 {
        return Err(AppError::new("INVALID_INPUT", "单次最多清空 500 项"));
    }
    let mut entries: Vec<QuarantineEntry> = Vec::new();
    for id in &entry_ids {
        let e = shared
            .with_conn(|c| store::quarantine_get(c, id))?
            .ok_or_else(|| AppError::new("NOT_FOUND", "隔离条目不存在"))?;
        if e.state != "quarantined" {
            return Err(AppError::new(
                "INVALID_INPUT",
                "所选条目中包含不可清空的状态",
            ));
        }
        entries.push(e);
    }
    let specs: Vec<FilePlanItemSpec> = entries
        .into_iter()
        .map(|e| FilePlanItemSpec {
            id: format!("purge:{}", e.entry_id),
            title: e.title.clone(),
            path: e.original_path.clone(),
            source: "quarantine_purge".to_string(),
            rule_id: "quarantine.purge.v1".to_string(),
            category: "quarantine".to_string(),
            risk: "high".to_string(),
            tier: "E".to_string(),
            reason: "cleanup.quarantine.why.purge".to_string(),
            evidence: "quarantine_journal".to_string(),
            mode: "purge".to_string(),
            allow_system_paths: true,
            app_bundle_id: None,
            app_path: None,
            app_must_be_stopped: false,
            group_id: None,
            group_keep: None,
            sha256: None,
            copy_identity: None,
            scan_identity: None,
            entry: Some(e),
            dev_candidate: None,
        })
        .collect();
    create_file_plan(
        shared,
        "quarantine_purge",
        "清空隔离区",
        specs,
        vec!["清空后将彻底删除所选隔离条目且不可恢复".to_string()],
    )
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TrashPurgeHistory {
    pub id: String,
    pub status: String,
    pub freed_bytes: u64,
    pub skipped: u32,
    pub failed: u32,
    pub cancelled: bool,
    pub entries: usize,
}

/// Explicit user-confirmed permanent deletion of `home/.Trash` contents.
/// Never runs automatically; caller must hold the global op lock.
pub fn purge_trash_explicit(manager: &Arc<CleanupManager>) -> Result<TrashPurgeHistory, AppError> {
    let shared = &manager.shared;
    let guard = OpGuard::acquire(shared)?;
    let home = shared.home.clone();
    let cancel = Arc::new(AtomicBool::new(false));
    if let Ok(mut slot) = shared.op_cancel.lock() {
        *slot = Some(cancel.clone());
    }
    let cancel_ref = cancel.clone();
    let started_rfc = now_rfc();
    let history_id = Uuid::new_v4().to_string();
    let result = muxlayer_cleanup::rules::purge_trash(&home, &|| cancel_ref.load(Ordering::SeqCst));
    let at = now_rfc();
    let status_sql = match result.status.as_str() {
        "completed" => "Completed",
        "partially_completed" => "PartiallyCompleted",
        "cancelled" => "Cancelled",
        _ => "Failed",
    };
    let history_res = shared.with_conn(|c| {
        let tx = crate::storage::db::begin_write(c).map_err(AppError::database)?;
        tx.execute(
            "INSERT INTO cleanup_history
                (id, kind, status, items_total, items_completed, items_skipped, items_failed,
                 freed_bytes, quarantined_bytes, skipped_bytes, failed_bytes, observed_volume_delta_bytes,
                 hardlink_shared_bytes, started_at, finished_at, summary)
             VALUES (?1, 'trash_purge', ?2, ?3, ?4, ?5, ?6, ?7, 0, 0, 0, NULL, 0, ?8, ?9, ?10)",
            rusqlite::params![
                history_id,
                status_sql,
                result.entries.len() as i64,
                result.entries.iter().filter(|e| e.status == "completed").count() as i64,
                result.skipped as i64,
                result.failed as i64,
                result.freed_bytes as i64,
                started_rfc,
                at,
                format!(
                    "清空废纸篓：永久删除 {:.2} MB，跳过 {} 项，失败 {} 项",
                    result.freed_bytes as f64 / 1_048_576.0,
                    result.skipped,
                    result.failed
                ),
            ],
        )
        .map_err(AppError::database)?;
        for (seq, e) in result.entries.iter().enumerate() {
            tx.execute(
                "INSERT INTO cleanup_history_items
                    (history_id, seq, candidate_id, project_name, profile_label, path, status,
                     freed_bytes, planned_bytes, files_deleted, quarantined_bytes, action, source,
                     reason_code, reason)
                 VALUES (?1, ?2, ?3, ?4, 'purge', ?5, ?6, ?7, 0, 0, 0, 'purge', 'trash', ?8, ?9)",
                rusqlite::params![
                    history_id,
                    seq as i64,
                    format!("trash:{seq}"),
                    e.path,
                    e.path,
                    e.status,
                    e.freed_bytes as i64,
                    e.reason.as_deref().unwrap_or(""),
                    e.reason,
                ],
            )
            .map_err(AppError::database)?;
        }
        tx.commit().map_err(AppError::database)?;
        Ok(())
    });
    if let Err(e) = history_res {
        shared.bump_generation();
        manager.mark_dev_stale();
        drop(guard);
        return Err(AppError::new(
            "HISTORY_DB_FAILED",
            format!(
                "废纸篓已清空（永久释放 {} 字节），但清理历史写入失败：{}",
                result.freed_bytes, e.message
            ),
        ));
    }
    if let Ok(mut slot) = shared.op_cancel.lock() {
        *slot = None;
    }
    shared.bump_generation();
    manager.mark_dev_stale();
    drop(guard);
    Ok(TrashPurgeHistory {
        id: history_id,
        status: result.status,
        freed_bytes: result.freed_bytes,
        skipped: result.skipped,
        failed: result.failed,
        cancelled: result.cancelled,
        entries: result.entries.len(),
    })
}

/// Quarantine footprint for the overview page.
pub fn quarantine_overview(shared: &CleanupShared) -> (u32, u64) {
    shared.with_conn(store::quarantine_usage).unwrap_or((0, 0))
}

/// Check that a path is currently protected by user rules (helper for
/// modules to filter UI candidates consistently).
pub fn user_protected(policy: &ProtectionPolicy, path: &Path) -> Option<String> {
    policy.user_protection_reason(path).or_else(|| {
        if policy.is_excluded(path) {
            Some("excluded".to_string())
        } else {
            None
        }
    })
}

#[cfg(test)]
mod closure_fault_tests {
    use super::*;
    use crate::storage::db::init_database;
    use std::fs;
    use std::sync::Mutex;

    static ENV_LOCK: Mutex<()> = Mutex::new(());

    fn setup() -> (tempfile::TempDir, Arc<CleanupShared>) {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        fs::create_dir_all(&home).unwrap();
        std::env::set_var("HOME", &home);
        let data = home.join("Library/Application Support/com.mengmian.r7fault");
        let pool = init_database(&data).unwrap();
        let shared = Arc::new(CleanupShared::new(
            pool,
            data.clone(),
            vec![data.clone()],
        ));
        (tmp, shared)
    }

    fn simple_spec(path: &Path, id: &str, scan_identity: Option<ScanIdentity>) -> FilePlanItemSpec {
        FilePlanItemSpec {
            id: id.into(),
            title: path.file_name().unwrap().to_string_lossy().into_owned(),
            path: path.to_string_lossy().into_owned(),
            source: "large_files".into(),
            rule_id: "r".into(),
            category: "other".into(),
            risk: "high".into(),
            tier: "E".into(),
            reason: "r".into(),
            evidence: "e".into(),
            mode: "quarantine".into(),
            allow_system_paths: false,
            app_bundle_id: None,
            app_path: None,
            app_must_be_stopped: false,
            group_id: None,
            group_keep: None,
            sha256: None,
            copy_identity: None,
            scan_identity,
            entry: None,
            dev_candidate: None,
        }
    }

    fn take_plan(shared: &Arc<CleanupShared>, view: &FilePlanView) -> FilePlan {
        shared
            .plans
            .lock()
            .unwrap()
            .plans
            .get(&view.id)
            .cloned()
            .unwrap()
    }

    fn execute(shared: &Arc<CleanupShared>, view: &FilePlanView) -> FilePlanResult {
        let mut plan = take_plan(shared, view);
        plan.state = "running".to_string();
        let items: Vec<store::FileHistoryItemInput> = plan
            .items
            .iter()
            .map(|i| store::FileHistoryItemInput {
                item_id: i.id.clone(),
                title: i.title.clone(),
                source: i.source.clone(),
                action: i.mode.clone(),
                path: i.path.clone(),
                planned_bytes: i.allocated_bytes,
            })
            .collect();
        let started = now_rfc();
        shared
            .with_conn(|c| store::insert_file_history_running(c, &plan.id, &plan.source, &started, &items))
            .unwrap();
        let guard = OpGuard::acquire(shared).unwrap();
        let cancel = Arc::new(AtomicBool::new(false));
        if let Ok(mut slot) = shared.op_cancel.lock() {
            *slot = Some(cancel.clone());
        }
        let plan_id = plan.id.clone();
        let started_ms = now_ms();
        run_file_plan(shared, plan, cancel, guard, started_ms, || {}, |_| Ok(()));
        file_plan_result(shared, &plan_id).unwrap().unwrap()
    }

    fn exec_sql(shared: &Arc<CleanupShared>, sql: &str) {
        let conn = shared.db.get().unwrap();
        conn.execute_batch(sql).unwrap();
    }

    fn entry_state(shared: &Arc<CleanupShared>, id: &str) -> String {
        shared
            .with_conn(|c| store::quarantine_get(c, id))
            .unwrap()
            .unwrap()
            .state
    }

    #[test]
    fn quarantine_mark_failure_keeps_moving_and_reconcile_heals_it() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, shared) = setup();
        let work = tmp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        let f = work.join("q.bin");
        fs::write(&f, vec![5u8; 2048]).unwrap();
        let view = create_file_plan(
            shared.as_ref(),
            "large_files",
            "t",
            vec![simple_spec(&f, "i1", None)],
            vec![],
        )
        .unwrap();
        exec_sql(
            &shared,
            "CREATE TRIGGER block_q BEFORE UPDATE OF state ON cleanup_quarantine \
             WHEN NEW.state = 'quarantined' BEGIN SELECT RAISE(ABORT, 'injected'); END;",
        );
        let res = execute(&shared, &view);
        assert_eq!(res.outcomes[0].status, "failed");
        assert_eq!(
            res.outcomes[0].reason_code.as_deref(),
            Some("QUARANTINE_STATE_WRITE_FAILED")
        );
        let entry_id = res.outcomes[0].entry_id.clone().unwrap();
        assert!(!f.exists(), "file really moved into quarantine");
        assert_eq!(
            entry_state(&shared, &entry_id),
            "moving",
            "must keep intermediate state, never recovery_required"
        );
        exec_sql(&shared, "DROP TRIGGER block_q;");
        reconcile_quarantine(shared.as_ref()).unwrap();
        assert_eq!(entry_state(&shared, &entry_id), "quarantined");
        restore_entry_inner(&shared, &entry_id, &|| {}).expect("recovered entry restorable");
        assert_eq!(fs::read(&f).unwrap(), vec![5u8; 2048]);
    }

    #[test]
    fn purge_mark_failure_keeps_purging_and_reconcile_heals_it() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, shared) = setup();
        let work = tmp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        let f = work.join("p.bin");
        fs::write(&f, vec![6u8; 4096]).unwrap();
        let view = create_file_plan(
            shared.as_ref(),
            "large_files",
            "t",
            vec![simple_spec(&f, "i1", None)],
            vec![],
        )
        .unwrap();
        let res = execute(&shared, &view);
        let entry_id = res.outcomes[0].entry_id.clone().unwrap();
        let entry = shared
            .with_conn(|c| store::quarantine_get(c, &entry_id))
            .unwrap()
            .unwrap();
        assert_eq!(entry.state, "quarantined");
        let purge_view = create_purge_plan(shared.as_ref(), vec![entry_id.clone()]).unwrap();
        exec_sql(
            &shared,
            "CREATE TRIGGER block_p BEFORE UPDATE OF state ON cleanup_quarantine \
             WHEN NEW.state = 'purged' BEGIN SELECT RAISE(ABORT, 'injected'); END;",
        );
        let pres = execute(&shared, &purge_view);
        assert_eq!(pres.outcomes[0].status, "failed");
        assert_eq!(
            pres.outcomes[0].reason_code.as_deref(),
            Some("PURGE_STATE_WRITE_FAILED")
        );
        assert_eq!(entry_state(&shared, &entry_id), "purging");
        assert!(!Path::new(&entry.quarantine_path).exists());
        exec_sql(&shared, "DROP TRIGGER block_p;");
        reconcile_quarantine(shared.as_ref()).unwrap();
        assert_eq!(entry_state(&shared, &entry_id), "purged");
    }

    #[test]
    fn restore_mark_failure_keeps_restoring_and_reconcile_heals_it() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, shared) = setup();
        let work = tmp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        let f = work.join("r.bin");
        fs::write(&f, vec![7u8; 1024]).unwrap();
        let view = create_file_plan(
            shared.as_ref(),
            "large_files",
            "t",
            vec![simple_spec(&f, "i1", None)],
            vec![],
        )
        .unwrap();
        let res = execute(&shared, &view);
        let entry_id = res.outcomes[0].entry_id.clone().unwrap();
        let entry = shared
            .with_conn(|c| store::quarantine_get(c, &entry_id))
            .unwrap()
            .unwrap();
        exec_sql(
            &shared,
            "CREATE TRIGGER block_r BEFORE UPDATE OF state ON cleanup_quarantine \
             WHEN NEW.state = 'restored' BEGIN SELECT RAISE(ABORT, 'injected'); END;",
        );
        let err = restore_entry_inner(&shared, &entry_id, &|| {}).unwrap_err();
        assert_eq!(err.code, "RESTORE_STATE_WRITE_FAILED");
        assert_eq!(entry_state(&shared, &entry_id), "restoring");
        assert!(f.exists(), "file restored on disk");
        assert!(!Path::new(&entry.quarantine_path).exists());
        exec_sql(&shared, "DROP TRIGGER block_r;");
        reconcile_quarantine(shared.as_ref()).unwrap();
        assert_eq!(entry_state(&shared, &entry_id), "restored");
        assert_eq!(fs::read(&f).unwrap(), vec![7u8; 1024]);
    }

    #[test]
    fn item_history_write_failure_never_finalizes_completed_and_recovery_recomputes() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, shared) = setup();
        let work = tmp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        let f = work.join("h.bin");
        fs::write(&f, vec![8u8; 1024]).unwrap();
        let view = create_file_plan(
            shared.as_ref(),
            "large_files",
            "t",
            vec![simple_spec(&f, "i1", None)],
            vec![],
        )
        .unwrap();
        exec_sql(
            &shared,
            "CREATE TRIGGER block_hi BEFORE UPDATE OF status ON cleanup_history_items \
             WHEN NEW.status = 'Completed' BEGIN SELECT RAISE(ABORT, 'injected'); END;",
        );
        let res = execute(&shared, &view);
        assert!(res.history_error.is_some(), "item history error surfaced");
        let hid = view.id.clone();
                let conn_h = shared.db.get().unwrap();
        let header = conn_h
            .query_row(
                "select status, items_completed, items_failed, quarantined_bytes from cleanup_history where id=?1",
                [&hid],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(header.0, "RecoveryRequired");
        assert_eq!(header.1, 0, "counters derive from item rows, not memory");
        assert_eq!(header.3, 0);
        exec_sql(&shared, "DROP TRIGGER block_hi;");
        let conn = shared.db.get().unwrap();
        let finished = now_rfc();
        store::mark_interrupted_history(&conn, &finished).unwrap();
        let header2 = conn
            .query_row(
                "select status, items_completed, items_failed from cleanup_history where id=?1",
                [&hid],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?)),
            )
            .unwrap();
        assert_eq!(header2.0, "RecoveryRequired");
        assert_eq!(header2.1, 0);
        assert_eq!(header2.2, 1, "unwritten item is Interrupted after recovery");
    }

    #[test]
    fn interrupted_history_recovery_recomputes_quarantined_bytes() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (_tmp, shared) = setup();
        let id = "h-q";
        let items = vec![
            store::FileHistoryItemInput {
                item_id: "a".into(),
                title: "a".into(),
                source: "large_files".into(),
                action: "quarantine".into(),
                path: "/tmp/a".into(),
                planned_bytes: 1000,
            },
            store::FileHistoryItemInput {
                item_id: "b".into(),
                title: "b".into(),
                source: "large_files".into(),
                action: "quarantine".into(),
                path: "/tmp/b".into(),
                planned_bytes: 2000,
            },
        ];
        shared
            .with_conn(|c| store::insert_file_history_running(c, id, "large_files", "t0", &items))
            .unwrap();
        shared
            .with_conn(|c| {
                store::update_file_history_item(
                    c,
                    id,
                    0,
                    &store::FileHistoryOutcome {
                        status: "Completed",
                        freed_bytes: 0,
                        quarantined_bytes: 500,
                        files_deleted: 0,
                        reason_code: Some("QUARANTINED".into()),
                        reason: None,
                    },
                )
            })
            .unwrap();
        let conn = shared.db.get().unwrap();
        store::mark_interrupted_history(&conn, "t1").unwrap();
        let row = conn
            .query_row(
                "select status, items_completed, items_failed, quarantined_bytes from cleanup_history where id=?1",
                [id],
                |r| {
                    Ok((
                        r.get::<_, String>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                    ))
                },
            )
            .unwrap();
        assert_eq!(row.0, "RecoveryRequired");
        assert_eq!(row.1, 1);
        assert_eq!(row.2, 1);
        assert_eq!(row.3, 500, "quarantined_bytes rebuilt from item rows");
    }

    #[test]
    fn scan_identity_rejects_replaced_file_and_excluded_resolved_parent() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, shared) = setup();
        let base = fs::canonicalize(tmp.path()).unwrap();
        let work = base.join("work");
        fs::create_dir_all(&work).unwrap();
        let f = work.join("swap.bin");
        fs::write(&f, vec![1u8; 512]).unwrap();
        let ident = muxlayer_cleanup::fileops::stat_target_identity(&f).unwrap();
        let scan_ident = ScanIdentity {
            dev: ident.dev,
            ino: ident.ino,
            ino_hi: ident.ino_hi,
            size: ident.size,
            blocks: ident.blocks,
            mtime_ms: ident.mtime_ns.div_euclid(1_000_000),
            regular: ident.regular,
        };
        // Baseline accepted with matching scan identity.
        create_file_plan(
            shared.as_ref(),
            "large_files",
            "t",
            vec![simple_spec(&f, "ok", Some(scan_ident))],
            vec![],
        )
        .expect("matching scan identity accepted");
        // Replace with a new file: identity mismatch must reject before planning.
        let tmpf = work.join("swap.new");
        fs::write(&tmpf, vec![2u8; 512]).unwrap();
        fs::rename(&tmpf, &f).unwrap();
        let err = create_file_plan(
            shared.as_ref(),
            "large_files",
            "t2",
            vec![simple_spec(&f, "swap", Some(scan_ident))],
            vec![],
        )
        .unwrap_err();
        assert_eq!(err.code, "PLAN_REVALIDATION_FAILED");
        assert_eq!(fs::read(&f).unwrap(), vec![2u8; 512]);

        // Parent replaced by a symlink pointing into an excluded directory:
        // lexical path passes, canonical resolved path must be excluded.
        let private = shared.home.join("Private");
        fs::create_dir_all(&private).unwrap();
        let real_dir = work.join("real");
        fs::create_dir_all(&real_dir).unwrap();
        let victim = private.join("victim.bin");
        fs::write(&victim, b"do-not-touch").unwrap();
        fs::remove_dir(&real_dir).unwrap();
        std::os::unix::fs::symlink(&private, &real_dir).unwrap();
        shared
            .with_conn(|c| store::add_protection(c, "exclude", &private.to_string_lossy(), None))
            .unwrap();
        let err = create_file_plan(
            shared.as_ref(),
            "large_files",
            "t3",
            vec![simple_spec(&real_dir.join("victim.bin"), "excluded", None)],
            vec![],
        )
        .unwrap_err();
        assert_eq!(err.code, "PROTECTED");
        assert_eq!(fs::read(&victim).unwrap(), b"do-not-touch");
    }

    #[test]
    fn execution_keep_copy_change_blocks_move_negative_control() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, shared) = setup();
        let base = fs::canonicalize(tmp.path()).unwrap();
        let work = base.join("dupes");
        fs::create_dir_all(&work).unwrap();
        let keep = work.join("keep.bin");
        let copy = work.join("copy.bin");
        let payload = vec![9u8; 2048];
        fs::write(&keep, &payload).unwrap();
        fs::write(&copy, &payload).unwrap();
        let sha = {
            use std::process::Command;
            let out = Command::new("/usr/bin/shasum")
                .args(["-a", "256", keep.to_str().unwrap()])
                .output()
                .unwrap();
            String::from_utf8_lossy(&out.stdout).split_whitespace().next().unwrap().to_string()
        };
        let keep_id = muxlayer_cleanup::fileops::stat_target_identity(&keep).unwrap();
        let copy_id = muxlayer_cleanup::fileops::stat_target_identity(&copy).unwrap();
        let keep_ref = DupKeepRef {
            path: keep.to_string_lossy().into_owned(),
            identity: keep_id,
            sha256: sha.clone(),
            size_bytes: payload.len() as u64,
        };
        let mut spec = simple_spec(&copy, "c1", None);
        spec.group_id = Some("g1".into());
        spec.group_keep = Some(keep_ref);
        spec.sha256 = Some(sha);
        spec.copy_identity = Some(copy_id);
        let view = create_file_plan(shared.as_ref(), "duplicates", "t", vec![spec], vec![]).unwrap();
        // Mutate the keep copy (same size) after plan creation, before execute.
        let mut mutated = payload.clone();
        mutated[0] ^= 0xff;
        fs::write(&keep, &mutated).unwrap();
        let res = execute(&shared, &view);
        assert_eq!(res.outcomes[0].status, "skipped");
        assert!(matches!(
            res.outcomes[0].reason_code.as_deref(),
            Some("GROUP_KEEP_HASH_MISMATCH") | Some("GROUP_KEEP_INVALID")
        ));
        assert!(copy.exists(), "copy must remain untouched when keep changed");
        assert_eq!(fs::read(&copy).unwrap(), payload);
        assert_eq!(fs::read(&keep).unwrap(), mutated);
    }

    #[test]
    fn duplicate_plan_execution_is_rejected_by_single_flight_guard() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, shared) = setup();
        let work = tmp.path().join("work");
        fs::create_dir_all(&work).unwrap();
        let f = work.join("dup.bin");
        fs::write(&f, vec![1u8; 256]).unwrap();
        let view = create_file_plan(
            shared.as_ref(),
            "large_files",
            "t",
            vec![simple_spec(&f, "i1", None)],
            vec![],
        )
        .unwrap();
        let (plan, guard, cancel, _ms) =
            prepare_file_plan_execution(&shared, &view.id, &view.token).expect("first start");
        assert_eq!(plan.id, view.id);
        assert!(!cancel.load(Ordering::SeqCst));
        let err = match prepare_file_plan_execution(&shared, &view.id, &view.token) {
            Ok(_) => panic!("second execution must be rejected"),
            Err(e) => e,
        };
        assert_eq!(err.code, "CLEANUP_PLAN_ALREADY_STARTED");
        drop(guard);
        assert_eq!(fs::read(&f).unwrap(), vec![1u8; 256]);
    }

    #[test]
    fn nested_selected_paths_keep_parent_once_and_reject_keep_inside_directory() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, shared) = setup();
        let base = fs::canonicalize(tmp.path()).unwrap();
        let work = base.join("work");
        let tree = work.join("tree");
        fs::create_dir_all(&tree).unwrap();
        let child = tree.join("child.bin");
        fs::write(&child, vec![3u8; 8192]).unwrap();
        // Parent directory + nested file selected together: dedup to parent,
        // no double counting of child bytes.
        let view = create_file_plan(
            shared.as_ref(),
            "large_files",
            "nested",
            vec![simple_spec(&child, "child", None), simple_spec(&tree, "tree", None)],
            vec![],
        )
        .unwrap();
        assert_eq!(view.items.len(), 1, "nested selection collapses to parent");
        assert_eq!(view.items[0].path, tree.to_string_lossy());
        assert_eq!(view.totals.files, 1, "child counted once through parent");
        assert_eq!(view.totals.logical_bytes, 8192);
        let plan = take_plan(&shared, &view);
        assert_eq!(plan.items.len(), 1);

        // A selected directory containing a duplicate keep copy must be
        // rejected, otherwise clearing it would destroy the keep.
        let keep = tree.join("keep.bin");
        fs::write(&keep, vec![5u8; 4096]).unwrap();
        let other = work.join("authorized.bin");
        fs::write(&other, vec![5u8; 4096]).unwrap();
        let (sha, copy_identity) =
            muxlayer_cleanup::dupes::hash_file_verified(&other, &|| false).unwrap();
        let (keep_sha, keep_identity) =
            muxlayer_cleanup::dupes::hash_file_verified(&keep, &|| false).unwrap();
        let mut copy_spec = simple_spec(&other, "copy", None);
        copy_spec.source = "duplicates".into();
        copy_spec.group_id = Some("g1".into());
        copy_spec.sha256 = Some(sha);
        copy_spec.copy_identity = Some(copy_identity);
        copy_spec.group_keep = Some(muxlayer_cleanup::dupes::DupKeepRef {
            path: keep.to_string_lossy().into_owned(),
            identity: keep_identity.clone(),
            sha256: keep_sha,
            size_bytes: keep_identity.size,
        });
        let err = create_file_plan(
            shared.as_ref(),
            "duplicates",
            "keep-inside",
            vec![simple_spec(&tree, "tree", None), copy_spec],
            vec![],
        )
        .unwrap_err();
        assert_eq!(err.code, "PROTECTED", "unexpected error: {err:?}");
    }
}
