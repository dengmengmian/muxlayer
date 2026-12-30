//! R7 desktop adapter: disk analysis job, node navigation, subtree refresh,
//! unified ScanScope and shared snapshot production. Read-only; never creates
//! cleanup items. Snapshot results are stored behind `Arc` so queries never
//! clone the whole tree and the global lock is never held during scans.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::AppError;

use muxlayer_cleanup::disk::{
    disk_children, disk_overview, disk_volumes, refresh_disk_subtree_with_exclusions,
    scan_disk_scope, DiskChildrenView, DiskNodeView, DiskOverview, DiskProgress, DiskScanOptions,
    DiskScanSnapshot, DiskSnapshotMeta,
};
use muxlayer_cleanup::scope::ResolvedScope;
use muxlayer_cleanup::snapshot::{SnapshotCollectOptions, SNAPSHOT_MIN_RECORD_BYTES};

use super::manager::CleanupManager;
use super::scope_api;
use super::shared::{CleanupShared, JobSlot, JobView};

#[derive(Default)]
pub struct DiskCache {
    pub slot: JobSlot<Arc<DiskScanSnapshot>>,
    pub refresh_lock: Mutex<()>,
    pub scope: Mutex<Option<ResolvedScope>>,
    /// Volume/statvfs overview cache (TTL 60s): polling disk_state must not
    /// re-probe slow external volumes on every render/poll/revisit.
    pub overview_cache: Mutex<Option<(std::time::Instant, DiskOverview)>>,
    pub refreshing: AtomicBool,
}

struct RefreshGuard<'a>(&'a AtomicBool);
impl Drop for RefreshGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskStateView {
    pub job: JobView,
    pub stale: bool,
    pub generation: u64,
    pub meta: Option<DiskSnapshotMeta>,
    pub overview: DiskOverview,
    #[serde(default)]
    pub scope: Option<ResolvedScope>,
}

fn get_cache(shared: &CleanupShared) -> Result<Option<Arc<DiskCache>>, AppError> {
    let guard = shared
        .disk
        .lock()
        .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
    Ok(guard.as_ref().cloned())
}

fn ensure_cache(shared: &CleanupShared) -> Result<Arc<DiskCache>, AppError> {
    let mut guard = shared
        .disk
        .lock()
        .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
    if guard.is_none() {
        *guard = Some(Arc::new(DiskCache::default()));
    }
    Ok(guard.as_ref().expect("disk cache").clone())
}

pub fn disk_state(shared: &CleanupShared) -> Result<DiskStateView, AppError> {
    let cache = get_cache(shared)?;
    let mut job = JobView::idle();
    let mut meta: Option<DiskSnapshotMeta> = None;
    let mut scope: Option<ResolvedScope> = None;
    if let Some(cache) = cache.as_ref() {
        job = cache.slot.view_snapshot();
        let snap = cache.slot.result.lock().ok().and_then(|r| r.clone());
        if let Some(s) = snap.as_ref() {
            meta = Some(s.meta());
        }
        scope = cache.scope.lock().ok().and_then(|g| g.clone());
    }
    let stale = job.generation != 0 && shared.is_stale(job.generation);
    if stale {
        job.stale = true;
    }
    // Volume/overview work happens outside all caches; mount table and
    // volume overview are cached with a short TTL so external-volume statvfs
    // never stalls page revisits or polling.
    let mut overview = if let Some(cache) = cache.as_ref() {
        let cached = cache
            .overview_cache
            .lock()
            .ok()
            .and_then(|g| g.clone())
            .filter(|(at, _)| at.elapsed().as_secs() < 60);
        match cached {
            Some((_, ov)) => ov,
            None => {
                let ov = disk_overview(&shared.home, &shared.home);
                if let Ok(mut g) = cache.overview_cache.lock() {
                    *g = Some((std::time::Instant::now(), ov.clone()));
                }
                ov
            }
        }
    } else {
        disk_overview(&shared.home, &shared.home)
    };
    overview.snapshot_meta = meta.clone();
    Ok(DiskStateView {
        job,
        stale,
        generation: shared.generation(),
        meta,
        overview,
        scope,
    })
}

/// Start a disk analysis scan for a unified ScanScope (or legacy root).
pub fn start_disk_scan(
    manager: &Arc<CleanupManager>,
    root: Option<String>,
    scope_json: Option<String>,
) -> Result<JobView, AppError> {
    let shared = &manager.shared;
    if shared.op_running.load(Ordering::SeqCst) {
        return Err(AppError::new(
            "CLEANUP_PLAN_ALREADY_STARTED",
            "清理执行中，请等待完成后再开始扫描",
        ));
    }
    let scope = scope_api::request_scope(scope_json.as_deref(), root.as_deref())?;
    let resolved = scope_api::resolve_for_shared(shared, &scope)?;
    if resolved.roots.is_empty() {
        return Err(AppError::new("NO_VALID_ROOTS", "扫描范围为空或不可访问"));
    }
    let roots: Vec<PathBuf> = resolved.roots.iter().map(PathBuf::from).collect();
    let exclusions: Vec<PathBuf> = resolved.exclusions.iter().map(PathBuf::from).collect();
    let generation = shared.generation();
    let scan_id = Uuid::new_v4().to_string();
    let cache = ensure_cache(shared)?;
    if cache.refreshing.load(Ordering::SeqCst) {
        return Err(AppError::new(
            "CLEANUP_SCAN_IN_PROGRESS",
            "目录刷新进行中，请稍候再开始扫描",
        ));
    }
    let Some(cancel) = cache.slot.try_begin(Some(scan_id.clone()), generation) else {
        return Err(AppError::new(
            "CLEANUP_SCAN_IN_PROGRESS",
            "磁盘分析扫描正在进行中，请稍候",
        ));
    };
    if let Ok(mut g) = cache.scope.lock() {
        *g = Some(resolved.clone());
    }
    // Drop the previous result before allocating a new tree so a rescan does
    // not hold two large disk snapshots at once; shared snapshot is invalid
    // until this scan completes.
    if let Ok(mut r) = cache.slot.result.lock() {
        *r = None;
    }
    shared.clear_scan_snapshot();
    let manager_clone = manager.clone();
    let cache_clone = cache.clone();
    let resolved_clone = resolved.clone();
    let roots_display = resolved.roots_display.clone();
    let volume_ids = resolved.volume_ids.clone();
    let scope_kind = scope_api::kind_key(resolved.kind).to_string();
    let scope_label_key = resolved.label_key.clone();
    let scope_fingerprint = resolved.fingerprint.clone();
    let skipped_volumes: Vec<String> = resolved
        .skipped_volumes
        .iter()
        .map(|v| {
            format!(
                "{}:{}",
                v.mount_point,
                v.skip_reason.as_deref().unwrap_or("not_selectable")
            )
        })
        .collect();
    let volumes_discovered = scope_api::volumes().len() as u32;
    tauri::async_runtime::spawn_blocking(move || {
        let shared = &manager_clone.shared;
        let cancel_ref = &cancel;
        let last_progress = std::cell::Cell::new(0i64);
        let job_cache = cache_clone.clone();
        let progress = |p: DiskProgress| {
            let now = chrono::Utc::now().timestamp_millis();
            if now - last_progress.get() < 100 && !p.entries.is_multiple_of(4096) {
                return;
            }
            last_progress.set(now);
            job_cache.slot.update_progress(|v| {
                v.phase = "scanning".to_string();
                v.scanned = p.entries;
                v.total = p.dirs;
                v.bytes = p.bytes;
                v.errors = p.errors;
                v.scan_id = Some(scan_id.clone());
            });
        };
        let snap_opts = SnapshotCollectOptions {
            min_record_bytes: SNAPSHOT_MIN_RECORD_BYTES,
            home: Some(shared.home.clone()),
            exclusions: exclusions.clone(),
            scope_kind: scope_kind.clone(),
            scope_label_key: scope_label_key.clone(),
            scope_fingerprint: scope_fingerprint.clone(),
            roots_display: roots_display.clone(),
            volume_ids: volume_ids.clone(),
            generation,
        };
        let disk_opts = DiskScanOptions {
            exclusions,
            snapshot: Some(snap_opts),
            home: Some(shared.home.clone()),
            scope_kind: scope_kind.clone(),
            scope_label_key: scope_label_key.clone(),
            scope_fingerprint: scope_fingerprint.clone(),
            volume_ids: volume_ids.clone(),
            roots_display: roots_display.clone(),
            volumes_discovered,
            skipped_volumes,
            root_label: None,
        };
        let mut out = scan_disk_scope(
            &roots,
            &disk_opts,
            &|| cancel_ref.load(Ordering::SeqCst),
            &progress,
        );
        scope_api::coverage_apply_scope(&mut out.disk.coverage, &resolved_clone);
        if let Some(s) = out.scan_snapshot.as_mut() {
            let cov = s.coverage_from_meta();
            let _ = cov;
            s.meta.scope_kind = scope_kind.clone();
            s.meta.scope_label_key = scope_label_key.clone();
            s.meta.scope_fingerprint = scope_fingerprint.clone();
            s.meta.roots_display = roots_display.clone();
            s.meta.volume_ids = volume_ids.clone();
            s.meta.exclusions = resolved_clone.exclusions.clone();
        }
        let completed = out.disk.state == "completed";
        if completed {
            if let Some(snap) = out.scan_snapshot.take() {
                scope_api::store_shared_snapshot(shared, snap, &resolved_clone, generation);
            }
        }
        let snapshot = out.disk;
        let total_files = snapshot.total_files;
        let total_dirs = snapshot.total_dirs;
        let total_allocated_bytes = snapshot.total_allocated_bytes;
        let scan_errors =
            snapshot.errors.permission_denied + snapshot.errors.not_found + snapshot.errors.other;
        let state = snapshot.state.clone();
        let finish_msg = match state.as_str() {
            "completed" => None,
            "cancelled" => Some("扫描已取消，已保留部分结果".to_string()),
            _ => Some(
                snapshot
                    .errors
                    .samples
                    .first()
                    .map(|s| s.message.clone())
                    .unwrap_or_else(|| "扫描失败".to_string()),
            ),
        };
        if let Ok(mut r) = cache_clone.slot.result.lock() {
            *r = Some(Arc::new(snapshot));
        }
        cache_clone.slot.update_progress(|v| {
            v.scanned = total_files;
            v.total = total_dirs;
            v.bytes = total_allocated_bytes;
            v.errors = scan_errors;
        });
        match state.as_str() {
            "completed" => cache_clone.slot.finish("completed", "done", None),
            "cancelled" => cache_clone
                .slot
                .finish("cancelled", "cancelled", finish_msg),
            _ => cache_clone.slot.finish("failed", "failed", finish_msg),
        }
    });
    let mut view = cache.slot.view_snapshot();
    view.stale = view.generation != 0 && shared.is_stale(view.generation);
    Ok(view)
}

pub fn cancel_disk_scan(shared: &CleanupShared) -> Result<bool, AppError> {
    let cache = get_cache(shared)?;
    Ok(cache.map(|c| c.slot.request_cancel()).unwrap_or(false))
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
    let cache = get_cache(shared)?
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无磁盘分析结果，请先扫描"))?;
    let job = cache.slot.view_snapshot();
    let snapshot = cache
        .slot
        .result
        .lock()
        .map_err(|_| AppError::internal("磁盘分析状态不可用"))?
        .clone()
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无磁盘分析结果，请先扫描"))?;
    // Arc only: release locks before constructing the view.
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
    let cache = get_cache(shared)?
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无磁盘分析结果，请先扫描"))?;
    let snapshot = cache
        .slot
        .result
        .lock()
        .ok()
        .and_then(|r| r.clone())
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无磁盘分析结果，请先扫描"))?;
    muxlayer_cleanup::disk::disk_node_view(&snapshot, node_id)
        .ok_or_else(|| AppError::new("NOT_FOUND", "目录节点不存在"))
}

/// Refresh a subtree. The previous snapshot stays visible to readers during
/// the scan (no NOT_FOUND window); a refreshing flag + scan_id/version CAS
/// prevents concurrent scans or stale publication. Active scope exclusions
/// are honored. (A temporary second tree exists while refreshing a subtree.)
pub fn refresh_node(
    manager: &Arc<CleanupManager>,
    node_id: usize,
    sort: &str,
) -> Result<DiskNodeResponse, AppError> {
    let shared = &manager.shared;
    let cache = get_cache(shared)?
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
    cache.refreshing.store(true, Ordering::SeqCst);
    let _refresh_flag = RefreshGuard(&cache.refreshing);
    let base = cache
        .slot
        .result
        .lock()
        .map_err(|_| AppError::internal("磁盘分析状态不可用"))?
        .as_ref()
        .cloned()
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无磁盘分析结果，请先扫描"))?;
    let base_version = base.version;
    let base_scan_id = base.scan_id.clone();
    let mut snapshot = (*base).clone();
    drop(base);
    let exclusions: Vec<PathBuf> = cache
        .scope
        .lock()
        .ok()
        .and_then(|g| {
            g.as_ref()
                .map(|s| s.exclusions.iter().map(PathBuf::from).collect())
        })
        .unwrap_or_default();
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
    let result = refresh_disk_subtree_with_exclusions(
        &mut snapshot,
        node_id,
        &exclusions,
        &|| false,
        &progress,
    );
    match result {
        Ok(new_root_id) => {
            let view = disk_children(&snapshot, new_root_id, 0, 200, sort)
                .ok_or_else(|| AppError::new("NOT_FOUND", "目录节点不存在"))?;
            let meta = snapshot.meta();
            let new_arc = Arc::new(snapshot);
            {
                let mut r = cache
                    .slot
                    .result
                    .lock()
                    .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
                // Version check: another refresh replaced the snapshot.
                if let Some(cur) = r.as_ref() {
                    if cur.version != base_version || cur.scan_id != base_scan_id {
                        return Err(AppError::new(
                            "REFRESH_RETRY",
                            "快照已被其他扫描或刷新更新，请重试",
                        ));
                    }
                }
                *r = Some(new_arc);
            }
            cache.slot.update_progress(|v| v.phase = "done".to_string());
            shared.clear_scan_snapshot();
            let mut job = cache.slot.view_snapshot();
            job.stale = job.generation != 0 && shared.is_stale(job.generation);
            let stale = job.stale;
            Ok(DiskNodeResponse {
                job,
                stale,
                meta,
                view,
            })
        }
        Err(msg) => {
            cache.slot.update_progress(|v| v.phase = "done".to_string());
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
