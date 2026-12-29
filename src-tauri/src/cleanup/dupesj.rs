//! R5-C desktop adapter: duplicate scan job, grouped view and quarantine plan
//! with last-valid-copy protection built into plan creation/execution.

use std::sync::atomic::Ordering;
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::AppError;

use muxlayer_cleanup::dupes::{
    scan_duplicates, DupErrorCounts, DupGroup, DupHardlinkGroup, DupKeepRef, DupProgress,
    DupScanOptions, DupScanResult,
};

use super::fileplans::{create_file_plan, FilePlanItemSpec, FilePlanView};
use super::manager::CleanupManager;
use super::shared::{CleanupShared, JobSlot, JobView};

#[derive(Default)]
pub struct DupesCache {
    pub slot: JobSlot<DupesScanCache>,
}

#[derive(Debug, Clone)]
pub struct DupesScanCache {
    pub result: DupScanResult,
    pub generation: u64,
    pub options: DupScanOptions,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DupesView {
    pub job: JobView,
    pub stale: bool,
    pub generation: u64,
    pub loaded: bool,
    pub state: String,
    pub cancelled: bool,
    pub duration_ms: i64,
    pub scanned_at_ms: i64,
    pub roots: Vec<String>,
    pub min_size_bytes: u64,
    pub total_groups: usize,
    pub duplicate_file_count: u32,
    pub reclaimable_estimated_bytes: u64,
    pub total_hardlink_groups: usize,
    pub candidates_scanned: u64,
    pub unconfirmed_count: u64,
    pub bytes_hashed: u64,
    pub truncated: bool,
    pub max_groups: usize,
    pub warnings: Vec<String>,
    pub invalid_roots: Vec<String>,
    pub errors: DupErrorCounts,
    pub clone_uncertain: bool,
    pub groups: Vec<DupGroup>,
    pub hardlink_groups: Vec<DupHardlinkGroup>,
    pub offset: usize,
    pub limit: usize,
    pub query: String,
}

pub fn start_dupes_scan(
    manager: &Arc<CleanupManager>,
    roots: Vec<String>,
    min_size_mb: Option<u32>,
) -> Result<JobView, AppError> {
    let shared = &manager.shared;
    let roots: Vec<String> = roots
        .into_iter()
        .map(|r| r.trim().to_string())
        .filter(|r| !r.is_empty())
        .collect();
    if roots.is_empty() {
        return Err(AppError::new("INVALID_INPUT", "请先选择要扫描的目录"));
    }
    if roots.len() > 20 {
        return Err(AppError::new("INVALID_INPUT", "单次最多选择 20 个目录"));
    }
    let settings = shared.load_settings()?;
    let mb = min_size_mb.unwrap_or(settings.duplicate_min_size_mb);
    if mb > 102400 {
        return Err(AppError::new(
            "INVALID_INPUT",
            "重复文件最小大小必须在 0–102400 MB 之间",
        ));
    }
    let options = DupScanOptions {
        roots,
        min_size_bytes: u64::from(mb) * 1024 * 1024,
        max_size_bytes: None,
        max_candidates: 500_000,
        max_groups: 2000,
    };
    let generation = shared.generation();
    let scan_id = Uuid::new_v4().to_string();
    let cancel = {
        let mut slot_guard = shared
            .dupes
            .lock()
            .map_err(|_| AppError::internal("重复文件状态不可用"))?;
        if slot_guard.is_none() {
            *slot_guard = Some(DupesCache::default());
        }
        let cache = slot_guard.as_ref().expect("dupes cache");
        let Some(c) = cache.slot.try_begin(Some(scan_id.clone()), generation) else {
            return Err(AppError::new(
                "CLEANUP_SCAN_IN_PROGRESS",
                "重复文件扫描正在进行中，请稍候",
            ));
        };
        c
    };
    let manager_clone = manager.clone();
    let options_clone = options.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let shared = &manager_clone.shared;
        let policy = shared.policy_now();
        let last = std::cell::Cell::new(0i64);
        let progress = |p: DupProgress| {
            let now = chrono::Utc::now().timestamp_millis();
            if now - last.get() < 100 && !p.files_done.is_multiple_of(64) && p.phase != "done" {
                return;
            }
            last.set(now);
            if let Ok(slot_guard) = shared.dupes.lock() {
                if let Some(cache) = slot_guard.as_ref() {
                    cache.slot.update_progress(|v| {
                        v.phase = p.phase.clone();
                        v.scanned = p.files_done;
                        v.total = p.files_total;
                        v.bytes = p.bytes_hashed;
                    });
                }
            }
        };
        let result = scan_duplicates(
            &options_clone,
            Some(&shared.home),
            &policy,
            &|| cancel.load(Ordering::SeqCst),
            &progress,
        );
        if let Ok(slot_guard) = shared.dupes.lock() {
            if let Some(cache) = slot_guard.as_ref() {
                if let Ok(mut r) = cache.slot.result.lock() {
                    *r = Some(DupesScanCache {
                        result: result.clone(),
                        generation,
                        options: options_clone.clone(),
                    });
                }
                cache.slot.update_progress(|v| {
                    v.scanned = result.candidates_scanned;
                    v.matched = result.groups.len() as u64;
                    v.bytes = result.bytes_hashed;
                    v.warnings = result.warnings.len() as u32;
                });
                match result.state.as_str() {
                    "completed" => cache.slot.finish("completed", "done", None),
                    "cancelled" => cache.slot.finish(
                        "cancelled",
                        "cancelled",
                        Some("扫描已取消，已保留已校验的分组".to_string()),
                    ),
                    _ => {
                        let msg = result
                            .invalid_roots
                            .first()
                            .cloned()
                            .unwrap_or_else(|| "扫描失败".to_string());
                        cache.slot.finish("failed", "failed", Some(msg));
                    }
                }
            }
        }
    });
    let slot_guard = shared
        .dupes
        .lock()
        .map_err(|_| AppError::internal("重复文件状态不可用"))?;
    let mut job = slot_guard
        .as_ref()
        .map(|c| c.slot.view_snapshot())
        .unwrap_or_else(JobView::idle);
    job.stale = job.generation != 0 && shared.is_stale(job.generation);
    Ok(job)
}

pub fn dupes_status(shared: &CleanupShared) -> Result<JobView, AppError> {
    let slot_guard = shared
        .dupes
        .lock()
        .map_err(|_| AppError::internal("重复文件状态不可用"))?;
    let mut job = slot_guard
        .as_ref()
        .map(|c| c.slot.view_snapshot())
        .unwrap_or_else(JobView::idle);
    job.stale = job.generation != 0 && shared.is_stale(job.generation);
    Ok(job)
}

pub fn cancel_dupes_scan(shared: &CleanupShared) -> Result<bool, AppError> {
    let slot_guard = shared
        .dupes
        .lock()
        .map_err(|_| AppError::internal("重复文件状态不可用"))?;
    Ok(slot_guard
        .as_ref()
        .map(|c| c.slot.request_cancel())
        .unwrap_or(false))
}

pub fn dupes_view(
    shared: &CleanupShared,
    offset: usize,
    limit: usize,
    query: Option<String>,
) -> Result<DupesView, AppError> {
    let query = query.unwrap_or_default();
    let q = query.trim().to_ascii_lowercase();
    let slot_guard = shared
        .dupes
        .lock()
        .map_err(|_| AppError::internal("重复文件状态不可用"))?;
    let mut job = slot_guard
        .as_ref()
        .map(|c| c.slot.view_snapshot())
        .unwrap_or_else(JobView::idle);
    job.stale = job.generation != 0 && shared.is_stale(job.generation);
    let cached = slot_guard
        .as_ref()
        .and_then(|c| c.slot.result.lock().ok().and_then(|r| r.clone()));
    let limit = limit.clamp(1, 200);
    match cached {
        Some(c) => {
            let stale = shared.is_stale(c.generation);
            let mut filtered: Vec<DupGroup> = c
                .result
                .groups
                .iter()
                .filter(|g| {
                    q.is_empty()
                        || g.copies
                            .iter()
                            .any(|cp| cp.path.to_ascii_lowercase().contains(&q))
                        || g.sha256.starts_with(&q)
                })
                .cloned()
                .collect();
            let total_groups = filtered.len();
            if offset >= total_groups {
                filtered.clear();
            } else {
                filtered = filtered.into_iter().skip(offset).take(limit).collect();
            }
            let hardlinks: Vec<DupHardlinkGroup> =
                c.result.hardlink_groups.iter().take(200).cloned().collect();
            Ok(DupesView {
                job,
                stale,
                generation: shared.generation(),
                loaded: true,
                state: c.result.state.clone(),
                cancelled: c.result.cancelled,
                duration_ms: c.result.duration_ms,
                scanned_at_ms: c.result.scanned_at_ms,
                roots: c.result.roots.clone(),
                min_size_bytes: c.result.min_size_bytes,
                total_groups,
                duplicate_file_count: c.result.duplicate_file_count,
                reclaimable_estimated_bytes: c.result.reclaimable_estimated_bytes,
                total_hardlink_groups: c.result.hardlink_groups.len(),
                candidates_scanned: c.result.candidates_scanned,
                unconfirmed_count: c.result.unconfirmed_count,
                bytes_hashed: c.result.bytes_hashed,
                truncated: c.result.truncated,
                max_groups: c.result.max_groups,
                warnings: c.result.warnings.clone(),
                invalid_roots: c.result.invalid_roots.clone(),
                errors: c.result.errors.clone(),
                clone_uncertain: c.result.clone_uncertain,
                groups: filtered,
                hardlink_groups: hardlinks,
                offset,
                limit,
                query,
            })
        }
        None => Ok(DupesView {
            job,
            stale: false,
            generation: shared.generation(),
            loaded: false,
            state: "idle".to_string(),
            cancelled: false,
            duration_ms: 0,
            scanned_at_ms: 0,
            roots: Vec::new(),
            min_size_bytes: 4 * 1024 * 1024,
            total_groups: 0,
            duplicate_file_count: 0,
            reclaimable_estimated_bytes: 0,
            total_hardlink_groups: 0,
            candidates_scanned: 0,
            unconfirmed_count: 0,
            bytes_hashed: 0,
            truncated: false,
            max_groups: 2000,
            warnings: Vec::new(),
            invalid_roots: Vec::new(),
            errors: DupErrorCounts::default(),
            clone_uncertain: true,
            groups: Vec::new(),
            hardlink_groups: Vec::new(),
            offset,
            limit,
            query,
        }),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DupRemovalRequest {
    pub group_id: String,
    pub keep_path: String,
    pub remove_paths: Vec<String>,
}

/// Build a quarantine plan for duplicate copies. Every group keeps one
/// verified copy; selecting all copies or removing the keep copy is rejected.
pub fn create_dupes_plan(
    manager: &Arc<CleanupManager>,
    removals: Vec<DupRemovalRequest>,
) -> Result<FilePlanView, AppError> {
    let shared = &manager.shared;
    if removals.is_empty() {
        return Err(AppError::new("INVALID_INPUT", "请先选择要清理的重复副本"));
    }
    let slot_guard = shared
        .dupes
        .lock()
        .map_err(|_| AppError::internal("重复文件状态不可用"))?;
    let Some(cache) = slot_guard.as_ref() else {
        return Err(AppError::new("NOT_FOUND", "请先扫描重复文件"));
    };
    if cache.slot.is_running() {
        return Err(AppError::new(
            "CLEANUP_SCAN_IN_PROGRESS",
            "扫描进行中，请等待完成",
        ));
    }
    let cached = cache
        .slot
        .result
        .lock()
        .map_err(|_| AppError::internal("重复文件状态不可用"))?
        .clone()
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无重复文件扫描结果"))?;
    if shared.is_stale(cached.generation) {
        return Err(AppError::new(
            "PLAN_EXPIRED",
            "扫描结果已过期（其他模块已改动文件或保护规则变化），请重新扫描",
        ));
    }
    let mut specs: Vec<FilePlanItemSpec> = Vec::new();
    let mut seen_groups = std::collections::HashSet::new();
    let mut seen_paths = std::collections::HashSet::new();
    for req in removals {
        if !seen_groups.insert(req.group_id.clone()) {
            return Err(AppError::new("INVALID_INPUT", "同一重复组不能重复提交"));
        }
        let group = cached
            .result
            .groups
            .iter()
            .find(|g| g.id == req.group_id)
            .ok_or_else(|| AppError::new("INVALID_INPUT", "包含未知的重复文件分组，请重新扫描"))?;
        let keep_copy = group
            .copies
            .iter()
            .find(|c| c.path == req.keep_path)
            .ok_or_else(|| AppError::new("INVALID_INPUT", "保留副本不属于该分组"))?;
        if req.remove_paths.is_empty() {
            return Err(AppError::new(
                "INVALID_INPUT",
                "每个分组至少需要选择一个待清理副本",
            ));
        }
        let mut unique = std::collections::HashSet::new();
        for rp in &req.remove_paths {
            if !unique.insert(rp.clone()) {
                continue;
            }
            if rp == &req.keep_path {
                return Err(AppError::new("INVALID_INPUT", "不能清理所选的保留副本"));
            }
            if seen_paths.contains(rp) {
                return Err(AppError::new(
                    "INVALID_INPUT",
                    "同一文件不能出现在多个分组中",
                ));
            }
            let copy = group
                .copies
                .iter()
                .find(|c| &c.path == rp)
                .ok_or_else(|| AppError::new("INVALID_INPUT", "待清理副本不属于该分组"))?;
            if !copy.selectable {
                return Err(AppError::new("PROTECTED", "待清理副本受保护，未生成计划"));
            }
            seen_paths.insert(rp.clone());
            let keep_ref = DupKeepRef {
                path: keep_copy.path.clone(),
                identity: keep_copy.identity.clone(),
                sha256: group.sha256.clone(),
                size_bytes: keep_copy.size_bytes,
            };
            specs.push(FilePlanItemSpec {
                id: format!(
                    "dup:{}:{}",
                    group.id,
                    muxlayer_cleanup::util::fnv1a_hex(&[rp])
                ),
                title: copy.name.clone(),
                path: copy.path.clone(),
                source: "duplicates".to_string(),
                rule_id: "duplicate.file.v1".to_string(),
                category: "duplicates".to_string(),
                risk: "high".to_string(),
                tier: "E".to_string(),
                reason: "cleanup.duplicates.why.copy".to_string(),
                evidence: "full_sha256_content_match".to_string(),
                mode: "quarantine".to_string(),
                allow_system_paths: false,
                app_bundle_id: None,
                app_path: None,
                app_must_be_stopped: false,
                group_id: Some(group.id.clone()),
                group_keep: Some(keep_ref),
                sha256: Some(group.sha256.clone()),
                copy_identity: Some(copy.identity.clone()),
                entry: None,
            });
        }
    }
    let notes = vec![
        "每个重复组都会保留一份经重新校验的副本；若保留副本在执行前被修改、移动或删除，整组会停止处理".to_string(),
        "副本将移入隔离区（可恢复，不立即释放空间）；APFS 克隆/快照可能使实际释放空间小于估算".to_string(),
        "硬链接不是重复副本，不会进入清理计划".to_string(),
    ];
    create_file_plan(shared, "duplicates", "重复文件副本移入隔离区", specs, notes)
}
