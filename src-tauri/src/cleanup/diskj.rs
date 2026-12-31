//! R7 desktop adapter: disk analysis job, node navigation, subtree refresh,
//! unified ScanScope and shared snapshot production. Read-only; never creates
//! cleanup items. Snapshot results are stored behind `Arc` so queries never
//! clone the whole tree and the global lock is never held during scans.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, RwLock};

use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::errors::AppError;

use muxlayer_cleanup::disk::{
    disk_children, disk_overview, disk_volumes, scan_disk_scope, scan_refresh_subtree,
    splice_refreshed_subtree, DiskChildrenView, DiskNodeView, DiskOverview, DiskProgress,
    DiskScanOptions, DiskScanSnapshot, DiskSnapshotMeta,
};
use muxlayer_cleanup::scope::ResolvedScope;
use muxlayer_cleanup::snapshot::{
    SnapshotCollectOptions, SNAPSHOT_MAX_RECORDED_FILES, SNAPSHOT_MIN_RECORD_BYTES,
};

use super::manager::CleanupManager;
use super::scope_api;
use super::shared::{CleanupShared, JobSlot, JobView};

#[derive(Default)]
pub struct DiskCache {
    /// Snapshot behind `RwLock`: subtree refresh commits an in-place splice so
    /// no second full copy of the tree is ever allocated.
    pub slot: JobSlot<Arc<RwLock<DiskScanSnapshot>>>,
    pub scope: Mutex<Option<ResolvedScope>>,
    /// Volume/statvfs overview cache (TTL 60s): polling disk_state must not
    /// re-probe slow external volumes on every render/poll/revisit.
    pub overview_cache: Mutex<Option<(std::time::Instant, DiskOverview)>>,
    pub refreshing: AtomicBool,
    pub refresh_cancel: Mutex<Option<Arc<AtomicBool>>>,
    /// Persisted inventory version backing a derived disk snapshot.
    pub inventory_version: Mutex<Option<muxlayer_cleanup::types::InventoryVersion>>,
    /// Admission gate serializing "start full scan" vs "start subtree refresh"
    /// so their check-then-start sequences cannot interleave.
    pub admission: Mutex<()>,
}

impl DiskCache {
    fn admit_scan(
        &self,
        scan_id: Option<String>,
        generation: u64,
    ) -> Result<Arc<AtomicBool>, AppError> {
        let _admit = self
            .admission
            .lock()
            .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
        if self.refreshing.load(Ordering::SeqCst) {
            return Err(AppError::new(
                "CLEANUP_SCAN_IN_PROGRESS",
                "目录刷新进行中，请稍候再开始扫描",
            ));
        }
        self.slot.try_begin(scan_id, generation).ok_or_else(|| {
            AppError::new("CLEANUP_SCAN_IN_PROGRESS", "磁盘分析扫描正在进行中，请稍候")
        })
    }

    fn admit_refresh(&self) -> Result<(), AppError> {
        let _admit = self
            .admission
            .lock()
            .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
        if self.slot.is_running() {
            return Err(AppError::new(
                "CLEANUP_SCAN_IN_PROGRESS",
                "磁盘扫描进行中，请等待完成后再刷新",
            ));
        }
        self.refreshing
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| AppError::new("CLEANUP_SCAN_IN_PROGRESS", "目录刷新进行中，请稍候"))?;
        Ok(())
    }
}

struct RefreshGuard {
    cache: Arc<DiskCache>,
}
impl Drop for RefreshGuard {
    fn drop(&mut self) {
        self.cache.refreshing.store(false, Ordering::SeqCst);
        if let Ok(mut c) = self.cache.refresh_cancel.lock() {
            *c = None;
        }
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
            if let Ok(guard) = s.read() {
                meta = Some(guard.meta());
            }
        }
        scope = cache.scope.lock().ok().and_then(|g| g.clone());
    }
    let mut stale = job.generation != 0 && shared.is_stale(job.generation);
    if let Some(cache) = cache.as_ref() {
        let version = cache
            .inventory_version
            .lock()
            .ok()
            .and_then(|v| v.clone());
        if let Some(version) = version {
            if !super::unified::verify_inventory_version_for(shared, &version) {
                stale = true;
            }
        }
    }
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
    if shared.scope_refresh.is_running() {
        return Err(AppError::new(
            "REFRESH_IN_PROGRESS",
            "扫描快照刷新正在进行中，请稍候",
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
    if let Ok(mut v) = cache.inventory_version.lock() {
        *v = None;
    }
    let cancel = cache.admit_scan(Some(scan_id.clone()), generation)?;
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
            record_limit: SNAPSHOT_MAX_RECORDED_FILES,
        };
        let disk_opts = DiskScanOptions {
            exclusions,
            tree_node_limit: None,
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
        let mut out = muxlayer_cleanup::access::with_consumer(
            muxlayer_cleanup::access::ScanConsumer::Disk,
            || {
                scan_disk_scope(
                    &roots,
                    &disk_opts,
                    &|| cancel_ref.load(Ordering::SeqCst),
                    &progress,
                )
            },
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
                // A record-truncated snapshot is honest in coverage/counters but
                // must never become the reusable shared snapshot.
                if !snap.meta.snapshot_record_truncated {
                    scope_api::store_shared_snapshot(shared, snap, &resolved_clone, generation, None);
                }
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
            *r = Some(Arc::new(RwLock::new(snapshot)));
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

/// Install a DiskScanSnapshot derived from the shared inventory index without
/// touching the filesystem (Batch A.1.1 single-pass scanning).
pub fn install_derived_disk_snapshot(
    shared: &CleanupShared,
    snapshot: DiskScanSnapshot,
    resolved: &ResolvedScope,
    generation: u64,
    inventory_version: Option<muxlayer_cleanup::types::InventoryVersion>,
) -> Result<JobView, AppError> {
    let cache = ensure_cache(shared)?;
    let scan_id = snapshot.scan_id.clone();
    let total_files = snapshot.total_files;
    let total_dirs = snapshot.total_dirs;
    let total_allocated = snapshot.total_allocated_bytes;
    let scan_errors =
        snapshot.errors.permission_denied + snapshot.errors.not_found + snapshot.errors.other;
    let cancel = cache
        .admit_scan(Some(scan_id.clone()), generation)
        .or_else(|_| {
            // A previous derived scan leaves the slot completed; force reset
            // only when not actively running.
            if cache.slot.is_running() {
                Err(AppError::new(
                    "CLEANUP_SCAN_IN_PROGRESS",
                    "磁盘分析扫描正在进行中，请稍候",
                ))
            } else {
                cache.slot.finish("completed", "done", None);
                cache.admit_scan(Some(scan_id.clone()), generation)
            }
        })?;
    let _ = cancel;
    if let Ok(mut g) = cache.scope.lock() {
        *g = Some(resolved.clone());
    }
    if let Ok(mut v) = cache.inventory_version.lock() {
        *v = inventory_version;
    }
    if let Ok(mut r) = cache.slot.result.lock() {
        *r = Some(Arc::new(RwLock::new(snapshot)));
    }
    cache.slot.update_progress(|v| {
        v.scanned = total_files;
        v.total = total_dirs;
        v.bytes = total_allocated;
        v.errors = scan_errors;
    });
    cache.slot.finish("completed", "done", None);
    Ok(cache.slot.view_snapshot())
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
    // Arc only: release the result mutex, then take a brief read guard.
    let guard = snapshot
        .read()
        .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
    let id = node_id.unwrap_or(guard.root_id);
    let view = disk_children(&guard, id, offset, limit, sort)
        .ok_or_else(|| AppError::new("NOT_FOUND", "目录节点已过期，请重新加载"))?;
    let meta = guard.meta();
    drop(guard);
    Ok(DiskNodeResponse {
        stale: job.generation != 0 && shared.is_stale(job.generation),
        job,
        meta,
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
    let guard = snapshot
        .read()
        .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
    muxlayer_cleanup::disk::disk_node_view(&guard, node_id)
        .ok_or_else(|| AppError::new("NOT_FOUND", "目录节点不存在"))
}

/// Refresh a subtree. The previous snapshot stays readable while the fresh
/// subtree is scanned (no NOT_FOUND window, no full-tree clone); the splice is
/// committed in place under a brief write lock with scan_id/version CAS.
/// Supports cancellation via `cancel_disk_refresh`; cancellation or failure
/// leaves the previous snapshot untouched.
pub fn refresh_node(
    manager: &Arc<CleanupManager>,
    node_id: usize,
    sort: &str,
) -> Result<DiskNodeResponse, AppError> {
    let shared = &manager.shared;
    let cache = get_cache(shared)?
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无磁盘分析结果，请先扫描"))?;
    cache.admit_refresh()?;
    let cancel_flag = Arc::new(AtomicBool::new(false));
    if let Ok(mut c) = cache.refresh_cancel.lock() {
        *c = Some(cancel_flag.clone());
    }
    let _guard = RefreshGuard {
        cache: cache.clone(),
    };
    let snapshot_arc = cache
        .slot
        .result
        .lock()
        .map_err(|_| AppError::internal("磁盘分析状态不可用"))?
        .clone()
        .ok_or_else(|| AppError::new("NOT_FOUND", "尚无磁盘分析结果，请先扫描"))?;
    let (base_version, base_scan_id, target_path) = {
        let guard = snapshot_arc
            .read()
            .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
        let Some(target) = guard.nodes.get(node_id) else {
            return Err(AppError::new("NOT_FOUND", "目录节点不存在"));
        };
        if target.removed {
            return Err(AppError::new("NOT_FOUND", "目录节点已过期，请重新加载"));
        }
        if target.mount_point {
            return Err(AppError::new("INVALID_INPUT", "挂载点不单独刷新"));
        }
        (
            guard.version,
            guard.scan_id.clone(),
            PathBuf::from(&target.path),
        )
    };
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
            if v.scan_id.as_deref() == Some(base_scan_id.as_str()) {
                v.phase = "refreshing".to_string();
                v.scanned = p.entries;
                v.bytes = p.bytes;
            }
        });
    };
    // Scan the fresh subtree without holding any lock on the old snapshot.
    let fresh = scan_refresh_subtree(
        &target_path,
        &exclusions,
        &|| cancel_flag.load(Ordering::SeqCst),
        &progress,
    );
    if cancel_flag.load(Ordering::SeqCst) || fresh.cancelled {
        cache.slot.update_progress(|v| {
            if v.scan_id.as_deref() == Some(base_scan_id.as_str()) {
                v.phase = "done".to_string();
            }
        });
        return Err(AppError::new(
            "REFRESH_CANCELLED",
            "刷新已取消，已保留原有结果",
        ));
    }
    // Defensive CAS: the slot must still point at the snapshot we scanned.
    let still_same_slot = cache
        .slot
        .result
        .lock()
        .ok()
        .and_then(|r| r.clone())
        .is_some_and(|a| Arc::ptr_eq(&a, &snapshot_arc));
    if !still_same_slot {
        return Err(AppError::new(
            "REFRESH_RETRY",
            "快照已被其他扫描或刷新更新，请重试",
        ));
    }
    // Commit in place under a brief write lock; readers resume immediately.
    let committed = {
        let mut guard = snapshot_arc
            .write()
            .map_err(|_| AppError::internal("磁盘分析状态不可用"))?;
        if guard.version != base_version || guard.scan_id != base_scan_id {
            Err(AppError::new(
                "REFRESH_RETRY",
                "快照已被其他扫描或刷新更新，请重试",
            ))
        } else {
            match splice_refreshed_subtree(&mut guard, node_id, fresh) {
                Ok(new_root_id) => {
                    let view = disk_children(&guard, new_root_id, 0, 200, sort)
                        .ok_or_else(|| AppError::new("NOT_FOUND", "目录节点不存在"));
                    view.map(|view| (view, guard.meta()))
                }
                Err(msg) => Err(if msg == "已取消" {
                    AppError::new("REFRESH_CANCELLED", "刷新已取消，已保留原有结果")
                } else {
                    AppError::new("REFRESH_FAILED", msg)
                }),
            }
        }
    };
    cache.slot.update_progress(|v| {
        if v.scan_id.as_deref() == Some(base_scan_id.as_str()) {
            v.phase = "done".to_string();
        }
    });
    let (view, meta) = committed?;
    let still_same_slot = cache
        .slot
        .result
        .lock()
        .ok()
        .and_then(|r| r.clone())
        .is_some_and(|a| Arc::ptr_eq(&a, &snapshot_arc));
    if still_same_slot {
        shared.clear_scan_snapshot();
    }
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

/// Request cancellation of an in-flight subtree refresh. Returns true when a
/// refresh cancel flag was active.
pub fn cancel_disk_refresh(shared: &CleanupShared) -> Result<bool, AppError> {
    let cache = get_cache(shared)?;
    Ok(cache
        .map(|c| {
            c.refresh_cancel
                .lock()
                .ok()
                .and_then(|g| g.as_ref().map(|f| {
                    f.store(true, Ordering::SeqCst);
                    true
                }))
                .unwrap_or(false)
        })
        .unwrap_or(false))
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scan_and_refresh_admission_are_mutually_exclusive() {
        let cache = DiskCache::default();
        assert!(cache.admit_refresh().is_ok(), "idle cache admits refresh");
        assert!(
            cache.admit_scan(Some("s1".into()), 1).is_err(),
            "scan cannot start while a subtree refresh is admitted"
        );
        assert!(
            cache.admit_refresh().is_err(),
            "a second refresh cannot start while one is active"
        );
        cache.refreshing.store(false, Ordering::SeqCst);
        let _cancel = cache.admit_scan(Some("s2".into()), 1).expect("scan admitted");
        assert!(
            cache.admit_refresh().is_err(),
            "refresh cannot start while a full scan is running"
        );
        assert!(
            cache.admit_scan(Some("s3".into()), 1).is_err(),
            "a second full scan cannot start"
        );
        cache.slot.finish("completed", "done", None);
        assert!(cache.admit_refresh().is_ok(), "refresh admitted after scan finishes");
    }
}
