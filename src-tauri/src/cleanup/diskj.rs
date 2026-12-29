//! R5-A desktop adapter: disk analysis job, node navigation and subtree
//! refresh. Read-only; never creates cleanup items.

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::AppError;

use muxlayer_cleanup::disk::{
    disk_children, disk_overview, disk_volumes, refresh_disk_subtree, scan_disk, volume_info,
    DiskChildrenView, DiskNodeView, DiskOverview, DiskProgress, DiskScanSnapshot, DiskSnapshotMeta,
};

use super::manager::CleanupManager;
use super::shared::{CleanupShared, JobSlot, JobView};

#[derive(Default)]
pub struct DiskCache {
    pub slot: JobSlot<DiskScanSnapshot>,
    pub refresh_lock: Mutex<()>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskStateView {
    pub job: JobView,
    pub stale: bool,
    pub generation: u64,
    pub meta: Option<DiskSnapshotMeta>,
    pub overview: DiskOverview,
}

pub fn disk_state(shared: &CleanupShared) -> Result<DiskStateView, AppError> {
    let slot_guard = shared
        .disk
        .lock()
        .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
    let (mut job, snapshot) = match slot_guard.as_ref() {
        Some(cache) => {
            let mut job = cache.slot.view_snapshot();
            job.stale = job.generation != 0 && shared.is_stale(job.generation);
            let snap = cache.slot.result.lock().ok().and_then(|r| r.clone());
            (job, snap)
        }
        None => (JobView::idle(), None),
    };
    let stale = job.generation != 0 && shared.is_stale(job.generation);
    if stale {
        job.stale = true;
    }
    let mut overview = disk_overview(&shared.home, &shared.home);
    overview.snapshot_meta = snapshot.as_ref().map(|s| s.meta());
    Ok(DiskStateView {
        job,
        stale,
        generation: shared.generation(),
        meta: snapshot.as_ref().map(|s| s.meta()),
        overview,
    })
}

/// Start a disk analysis scan for a user-chosen directory (or volume root).
pub fn start_disk_scan(
    manager: &Arc<CleanupManager>,
    root: Option<String>,
) -> Result<JobView, AppError> {
    let shared = &manager.shared;
    let target: PathBuf = match root {
        Some(r) if !r.trim().is_empty() => {
            let norm =
                muxlayer_cleanup::fs_safety::normalize_absolute(PathBuf::from(r.trim()).as_path())
                    .map_err(|m| AppError::new("INVALID_INPUT", m))?;
            norm
        }
        _ => shared.home.clone(),
    };
    // Resolve once; reject non-directories and non-local network roots.
    let canon = std::fs::canonicalize(&target)
        .map_err(|_| AppError::new("INVALID_INPUT", "扫描目录不存在或不可访问"))?;
    let meta = std::fs::symlink_metadata(&canon)
        .map_err(|e| AppError::new("INVALID_INPUT", format!("无法访问扫描目录：{e}")))?;
    if !meta.is_dir() {
        return Err(AppError::new("INVALID_INPUT", "扫描范围必须是目录"));
    }
    if let Some(v) = volume_info(&canon) {
        if v.network {
            return Err(AppError::new(
                "UNSUPPORTED_VOLUME",
                "网络卷不支持磁盘分析扫描（仅列为只读卷信息）",
            ));
        }
    }
    let generation = shared.generation();
    let scan_id = Uuid::new_v4().to_string();
    let cancel = {
        let mut slot_guard = shared
            .disk
            .lock()
            .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
        if slot_guard.is_none() {
            *slot_guard = Some(DiskCache::default());
        }
        let cache = slot_guard.as_ref().expect("disk cache");
        let Some(c) = cache.slot.try_begin(Some(scan_id.clone()), generation) else {
            return Err(AppError::new(
                "CLEANUP_SCAN_IN_PROGRESS",
                "磁盘分析扫描正在进行中，请稍候",
            ));
        };
        c
    };
    let manager_clone = manager.clone();
    let scan_id_clone = scan_id.clone();
    tauri::async_runtime::spawn_blocking(move || {
        let shared = &manager_clone.shared;
        let cancel_ref = &cancel;
        let last_progress = std::cell::Cell::new(0i64);
        let progress = |p: DiskProgress| {
            let now = chrono::Utc::now().timestamp_millis();
            if now - last_progress.get() < 100 && !p.entries.is_multiple_of(4096) {
                return;
            }
            last_progress.set(now);
            if let Ok(slot_guard) = shared.disk.lock() {
                if let Some(cache) = slot_guard.as_ref() {
                    cache.slot.update_progress(|v| {
                        v.phase = "scanning".to_string();
                        v.scanned = p.entries;
                        v.total = p.dirs;
                        v.bytes = p.bytes;
                        v.errors = p.errors;
                        v.scan_id = Some(scan_id_clone.clone());
                    });
                }
            }
        };
        let snapshot = scan_disk(&canon, &|| cancel_ref.load(Ordering::SeqCst), &progress);
        if let Ok(slot_guard) = shared.disk.lock() {
            if let Some(cache) = slot_guard.as_ref() {
                if let Ok(mut r) = cache.slot.result.lock() {
                    *r = Some(snapshot.clone());
                }
                cache.slot.update_progress(|v| {
                    v.scanned = snapshot.total_files;
                    v.total = snapshot.total_dirs;
                    v.bytes = snapshot.total_allocated_bytes;
                    v.errors = snapshot.errors.permission_denied
                        + snapshot.errors.not_found
                        + snapshot.errors.other;
                    v.scanned = snapshot.total_files;
                });
                match snapshot.state.as_str() {
                    "completed" => cache.slot.finish("completed", "done", None),
                    "cancelled" => cache.slot.finish(
                        "cancelled",
                        "cancelled",
                        Some("扫描已取消，已保留部分结果".to_string()),
                    ),
                    _ => {
                        let msg = snapshot
                            .errors
                            .samples
                            .first()
                            .map(|s| s.message.clone())
                            .unwrap_or_else(|| "扫描失败".to_string());
                        cache.slot.finish("failed", "failed", Some(msg));
                    }
                }
            }
        }
        let _ = scan_id_clone;
    });
    let slot_guard = shared
        .disk
        .lock()
        .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
    let mut view = slot_guard
        .as_ref()
        .map(|c| c.slot.view_snapshot())
        .unwrap_or_else(JobView::idle);
    view.stale = view.generation != 0 && shared.is_stale(view.generation);
    Ok(view)
}

pub fn cancel_disk_scan(shared: &CleanupShared) -> Result<bool, AppError> {
    let slot_guard = shared
        .disk
        .lock()
        .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
    Ok(slot_guard
        .as_ref()
        .map(|c| c.slot.request_cancel())
        .unwrap_or(false))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskNodeResponse {
    pub job: JobView,
    pub stale: bool,
    pub meta: DiskSnapshotMeta,
    pub view: DiskChildrenView,
}

pub fn disk_node(
    shared: &CleanupShared,
    node_id: Option<usize>,
    offset: usize,
    limit: usize,
    sort: &str,
) -> Result<DiskNodeResponse, AppError> {
    let slot_guard = shared
        .disk
        .lock()
        .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
    let cache = slot_guard
        .as_ref()
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无磁盘分析结果，请先扫描"))?;
    let job = cache.slot.view_snapshot();
    let snapshot = cache
        .slot
        .result
        .lock()
        .map_err(|_| AppError::internal("磁盘分析状态不可用"))?
        .clone()
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无磁盘分析结果，请先扫描"))?;
    let id = node_id.unwrap_or(snapshot.root_id);
    let view = disk_children(&snapshot, id, offset, limit, sort)
        .ok_or_else(|| AppError::new("NOT_FOUND", "目录节点已过期，请重新加载"))?;
    Ok(DiskNodeResponse {
        stale: job.generation != 0 && shared.is_stale(job.generation),
        job,
        meta: snapshot.meta(),
        view,
    })
}

pub fn disk_node_view(shared: &CleanupShared, node_id: usize) -> Result<DiskNodeView, AppError> {
    let slot_guard = shared
        .disk
        .lock()
        .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
    let snapshot = slot_guard
        .as_ref()
        .and_then(|c| c.slot.result.lock().ok().and_then(|r| r.clone()))
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无磁盘分析结果，请先扫描"))?;
    muxlayer_cleanup::disk::disk_node_view(&snapshot, node_id)
        .ok_or_else(|| AppError::new("NOT_FOUND", "目录节点不存在"))
}

/// Refresh a subtree (synchronous inside a blocking command). Re-splices the
/// fresh subtree into the snapshot and bumps the snapshot version.
pub fn refresh_node(
    manager: &Arc<CleanupManager>,
    node_id: usize,
    sort: &str,
) -> Result<DiskNodeResponse, AppError> {
    let shared = &manager.shared;
    let cache_guard = shared
        .disk
        .lock()
        .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
    let cache = cache_guard
        .as_ref()
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无磁盘分析结果，请先扫描"))?;
    if cache.slot.is_running() {
        return Err(AppError::new(
            "CLEANUP_SCAN_IN_PROGRESS",
            "磁盘扫描进行中，请等待完成后再刷新",
        ));
    }
    let _refresh = cache
        .refresh_lock
        .lock()
        .map_err(|_| AppError::internal("刷新状态不可用"))?;
    let mut snapshot = cache
        .slot
        .result
        .lock()
        .map_err(|_| AppError::internal("磁盘分析状态不可用"))?
        .clone()
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无磁盘分析结果，请先扫描"))?;
    let last = std::cell::Cell::new(0i64);
    let progress = |p: DiskProgress| {
        let now = chrono::Utc::now().timestamp_millis();
        if now - last.get() < 100 && !p.entries.is_multiple_of(4096) {
            return;
        }
        last.set(now);
        cache.slot.update_progress(|v| {
            v.phase = "refreshing".to_string();
            v.scanned = p.entries;
            v.bytes = p.bytes;
        });
    };
    let result = refresh_disk_subtree(&mut snapshot, node_id, &|| false, &progress);
    match result {
        Ok(new_root_id) => {
            if let Ok(mut r) = cache.slot.result.lock() {
                *r = Some(snapshot.clone());
            }
            cache.slot.update_progress(|v| v.phase = "done".to_string());
            let view = disk_children(&snapshot, new_root_id, 0, 200, sort)
                .ok_or_else(|| AppError::new("NOT_FOUND", "目录节点不存在"))?;
            let mut job = cache.slot.view_snapshot();
            job.stale = job.generation != 0 && shared.is_stale(job.generation);
            let stale = job.stale;
            Ok(DiskNodeResponse {
                job,
                stale,
                meta: snapshot.meta(),
                view,
            })
        }
        Err(msg) => {
            cache
                .slot
                .update_progress(|v| v.phase = "scanning".to_string());
            Err(AppError::new("REFRESH_FAILED", msg))
        }
    }
}

pub fn volumes_view(
    shared: &CleanupShared,
) -> Result<Vec<muxlayer_cleanup::disk::VolumeInfo>, AppError> {
    let _ = shared;
    Ok(disk_volumes())
}

pub fn category_keys() -> &'static [&'static str] {
    muxlayer_cleanup::disk::CATEGORY_KEYS
}

/// Unused helper to keep `DiskNodeView`/`DiskOverview` imports referenced.
pub fn overview_for(shared: &CleanupShared) -> Option<DiskOverview> {
    disk_state(shared).ok().map(|s| s.overview)
}
