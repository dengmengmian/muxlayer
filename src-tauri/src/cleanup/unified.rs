//! Unified scan coordinator + persistent file index integration (R9 Batch A).
//!
//! The backend now owns the cleanup scan lifecycle: one request starts an
//! index sync (full or incremental) and orchestrates the existing module
//! jobs (disk / large / dupes / dev / smart) without the frontend chaining
//! phases. Index queries are served over read-only WAL connections and are
//! paged; filesystem events (macOS FSEvents) are drained by a debounced,
//! bounded queue and applied as incremental index refreshes.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tauri_specta::Event;

use muxlayer_index::db::{open_or_recover, IndexDb};
use muxlayer_index::incremental::{load_cursor, DirtyDir};
use muxlayer_index::names::fnv1a_hex;
use muxlayer_index::query::{
    self, IndexedDirRow, IndexedFileRow, ScopeInfo,
};
use muxlayer_index::sync::{sync_scope, SyncOutcome, SyncRequest};
use muxlayer_index::writer::{CursorUpdate, ScopeSpec};
use muxlayer_cleanup::accounting::AccountingSummary;

use crate::errors::AppError;

use super::events::CleanupIndexUpdated;
use super::manager::CleanupManager;
use super::scope_api;
use muxlayer_cleanup::scope::ResolvedScope;
use super::shared::CleanupShared;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ModuleState {
    pub state: String,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct IndexScopeStatus {
    pub scope_fingerprint: String,
    pub root_path: String,
    pub volume_id: String,
    pub active_generation: i64,
    pub updated_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedStatus {
    pub job_id: String,
    /// running | completed | partial | cancelled | failed
    pub state: String,
    pub phase: String,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub elapsed_ms: i64,
    pub error_code: Option<String>,
    pub error_message: Option<String>,
    pub modules: BTreeMap<String, ModuleState>,
    pub index_generation: Option<i64>,
    pub index_scopes: Vec<IndexScopeStatus>,
    pub accounting: Option<AccountingSummary>,
    pub index_mode: Option<String>,
    pub index_fell_back_to_full: bool,
    pub index_fallback_reason: Option<String>,
}

pub struct RootWatcher {
    pub root: PathBuf,
    pub scope_fingerprint: String,
    pub queue: muxlayer_index::watcher::EventQueue,
    #[cfg(target_os = "macos")]
    pub fse: Option<muxlayer_index::watcher::FsEventsWatcher>,
}

impl RootWatcher {
    #[cfg(target_os = "macos")]
    fn drain_events(&mut self) {
        if let Some(fse) = self.fse.as_ref() {
            let batch = fse.drain();
            if batch.lost_continuity {
                self.queue.mark_lost();
            }
            for event in &batch.events {
                self.queue.push(event);
            }
        }
    }

    #[cfg(not(target_os = "macos"))]
    fn drain_events(&mut self) {}

    fn take_dirty(&mut self, require_ready: bool) -> Option<muxlayer_index::watcher::EventBatch> {
        self.drain_events();
        if require_ready && !self.queue.ready(std::time::Instant::now()) && self.queue.pending() == 0
        {
            return None;
        }
        if self.queue.pending() == 0 && !self.queue.ready(std::time::Instant::now()) {
            return None;
        }
        let batch = self.queue.take();
        if batch.events.is_empty() && !batch.lost_continuity {
            return None;
        }
        Some(batch)
    }

    #[cfg(target_os = "macos")]
    fn latest_cursor(&self) -> Option<i64> {
        self.fse.as_ref().map(|f| {
            f.latest_event_id().max(f.baseline_event_id()) as i64
        })
    }

    #[cfg(not(target_os = "macos"))]
    fn latest_cursor(&self) -> Option<i64> {
        None
    }
}


fn prune_stale_scopes(shared: &CleanupShared, keep: &ScopeSpec) {
    let stale: Vec<String> = {
        let Ok(guard) = shared.index_db.lock() else {
            return;
        };
        let Some(db) = guard.as_ref() else {
            return;
        };
        let Ok(scopes) = query::list_scopes(&db.conn) else {
            return;
        };
        scopes
            .into_iter()
            .filter(|s| s.root_path == keep.root && s.scope_fingerprint != keep.scope_fingerprint)
            .map(|s| s.scope_fingerprint)
            .collect()
    };
    if stale.is_empty() {
        return;
    }
    if let Ok(guard) = shared.index_db.lock() {
        if let Some(db) = guard.as_ref() {
            for fp in &stale {
                if let Err(e) = muxlayer_index::writer::delete_scope_data(&db.conn, fp) {
                    eprintln!("[cleanup] failed to prune stale index scope {fp}: {e}");
                }
            }
        }
    }
    if let Ok(mut watchers) = shared.index_watchers.lock() {
        watchers.retain(|w| {
            !(w.root == keep.root && stale.contains(&w.scope_fingerprint))
        });
    }
}

pub fn index_db_path(shared: &CleanupShared) -> PathBuf {
    shared
        .app_data_dir
        .join("cleanup")
        .join("index.sqlite")
}

pub fn ensure_index_db(shared: &CleanupShared) -> Result<(), AppError> {
    let mut guard = shared
        .index_db
        .lock()
        .map_err(|_| AppError::internal("索引状态不可用"))?;
    if guard.is_some() {
        return Ok(());
    }
    let path = index_db_path(shared);
    let (db, recovered) = open_or_recover(&path)
        .map_err(|e| AppError::internal(format!("无法打开扫描索引：{e}")))?;
    if recovered {
        eprintln!("[cleanup] corrupt index database moved aside and recreated");
    }
    *guard = Some(db);
    Ok(())
}

pub fn scope_spec_for(resolved: &ResolvedScope, root: &str) -> ScopeSpec {
    let fp = fnv1a_hex(&[resolved.fingerprint.as_bytes(), root.as_bytes()]);
    ScopeSpec {
        root: PathBuf::from(root),
        scope_fingerprint: fp,
    }
}

fn ensure_watcher(
    shared: &CleanupShared,
    spec: &ScopeSpec,
) -> Result<(), AppError> {
    {
        let watchers = shared
            .index_watchers
            .lock()
            .map_err(|_| AppError::internal("索引监听状态不可用"))?;
        if watchers
            .iter()
            .any(|w| w.scope_fingerprint == spec.scope_fingerprint)
        {
            return Ok(());
        }
    }
    #[cfg(target_os = "macos")]
    {
        let since = {
            let guard = shared
                .index_db
                .lock()
                .map_err(|_| AppError::internal("索引状态不可用"))?;
            guard.as_ref().and_then(|db| {
                load_cursor(&db.conn, &spec.scope_fingerprint)
                    .ok()
                    .flatten()
                    .filter(|c| c.journal_kind == "fsevents" && c.cursor > 0)
                    .map(|c| c.cursor as u64)
            })
        };
        let fse =
            muxlayer_index::watcher::FsEventsWatcher::start(spec.root.clone(), since, 0.1)
                .map_err(|e| AppError::internal(format!("无法建立文件系统监听：{e}")))?;
        let queue = muxlayer_index::watcher::EventQueue::new(
            512,
            Duration::from_millis(300),
            Duration::from_secs(2),
            true,
        );
        let mut watchers = shared
            .index_watchers
            .lock()
            .map_err(|_| AppError::internal("索引监听状态不可用"))?;
        watchers.push(RootWatcher {
            root: spec.root.clone(),
            scope_fingerprint: spec.scope_fingerprint.clone(),
            queue,
            fse: Some(fse),
        });
    }
    #[cfg(not(target_os = "macos"))]
    {
        let queue = muxlayer_index::watcher::EventQueue::new(
            512,
            Duration::from_millis(300),
            Duration::from_secs(2),
            true,
        );
        let mut watchers = shared
            .index_watchers
            .lock()
            .map_err(|_| AppError::internal("索引监听状态不可用"))?;
        watchers.push(RootWatcher {
            root: spec.root.clone(),
            scope_fingerprint: spec.scope_fingerprint.clone(),
            queue,
        });
    }
    Ok(())
}

fn is_self_index_path(shared: &CleanupShared, path: &std::path::Path) -> bool {
    path == shared.app_data_dir
        || path.starts_with(&shared.app_data_dir)
        || path == shared.quarantine_root
        || path.starts_with(&shared.quarantine_root)
}

fn dirty_from_batch(
    shared: &CleanupShared,
    batch: &muxlayer_index::watcher::EventBatch,
) -> Vec<DirtyDir> {
    batch
        .events
        .iter()
        .filter(|e| !is_self_index_path(shared, &e.path))
        .map(|e| DirtyDir {
            path: e.path.clone(),
            reason: "fsevent".to_string(),
            recursive: e.is_dir,
        })
        .collect()
}

fn run_index_sync(
    shared: &CleanupShared,
    spec: &ScopeSpec,
    mut dirty: Vec<DirtyDir>,
    events_lost: bool,
    full_rebuild: bool,
    cursor_event_id: Option<i64>,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
) -> Result<SyncOutcome, AppError> {
    ensure_index_db(shared)?;
    let cursor = cursor_event_id.map(|id| {
        let volume_id = {
            let guard = shared.index_db.lock().ok();
            guard
                .as_ref()
                .and_then(|g| g.as_ref())
                .and_then(|db| {
                    query::load_scope(&db.conn, &spec.scope_fingerprint)
                        .ok()
                        .flatten()
                        .map(|s| s.volume_id)
                })
                .unwrap_or_else(|| format!("root:{}", spec.root.display()))
        };
        CursorUpdate {
            journal_kind: "fsevents".to_string(),
            journal_id: volume_id,
            cursor: id,
            valid_from: 0,
        }
    });
    let exclude_paths = vec![
        shared.app_data_dir.clone(),
        shared.quarantine_root.clone(),
        index_db_path(shared),
    ];
    dirty.retain(|d| exclude_paths.iter().all(|ex| !d.path.starts_with(ex)));
    let req = SyncRequest {
        scope: spec.clone(),
        full_rebuild,
        dirty: std::mem::take(&mut dirty),
        events_lost,
        coverage_json: "{}".to_string(),
        cursor,
        concurrency: std::thread::available_parallelism()
            .map(|n| n.get())
            .unwrap_or(2)
            .clamp(1, 8),
        exclude_paths,
    };
    let mut guard = shared
        .index_db
        .lock()
        .map_err(|_| AppError::internal("索引状态不可用"))?;
    let db = guard
        .as_mut()
        .ok_or_else(|| AppError::internal("索引数据库不可用"))?;
    let outcome = sync_scope(db, &req, cancel)
        .map_err(|e| AppError::internal(format!("索引同步失败：{e}")))?;
    let _ = events_lost;
    Ok(outcome)
}

fn scope_exists(shared: &CleanupShared, scope: &str) -> bool {
    let Ok(guard) = shared.index_db.lock() else {
        return false;
    };
    guard
        .as_ref()
        .map(|db| query::load_scope(&db.conn, scope).ok().flatten().is_some())
        .unwrap_or(false)
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct IndexSyncInfo {
    pub scopes: Vec<IndexScopeStatus>,
    pub accounting: AccountingSummary,
    pub generation: Option<i64>,
    pub mode: Option<String>,
    pub fell_back_to_full: bool,
    pub fallback_reason: Option<String>,
}

fn merge_accounting(target: &mut AccountingSummary, other: &AccountingSummary) {
    target.logical_bytes = target.logical_bytes.saturating_add(other.logical_bytes);
    target.attributed_bytes = target.attributed_bytes.saturating_add(other.attributed_bytes);
    target.allocated_bytes = target.allocated_bytes.saturating_add(other.allocated_bytes);
    target.shared_bytes = target.shared_bytes.saturating_add(other.shared_bytes);
    target.unknown_bytes = target.unknown_bytes.saturating_add(other.unknown_bytes);
    target.eligible_bytes = target.eligible_bytes.saturating_add(other.eligible_bytes);
    target.recommended_bytes = target.recommended_bytes.saturating_add(other.recommended_bytes);
    target.estimated_reclaimable_bytes = target
        .estimated_reclaimable_bytes
        .saturating_add(other.estimated_reclaimable_bytes);
    target.quarantined_bytes = target.quarantined_bytes.saturating_add(other.quarantined_bytes);
    target.files = target.files.saturating_add(other.files);
    target.dirs = target.dirs.saturating_add(other.dirs);
    target.symlinks = target.symlinks.saturating_add(other.symlinks);
    target.hardlinks_deduped = target
        .hardlinks_deduped
        .saturating_add(other.hardlinks_deduped);
    target.clone_aliases = target.clone_aliases.saturating_add(other.clone_aliases);
    let rank = |c: &str| match c {
        "unknown" => 2,
        "estimated" => 1,
        _ => 0,
    };
    if target.confidence.is_empty() || rank(&other.confidence) > rank(&target.confidence) {
        target.confidence = other.confidence.clone();
    }
}

/// Sync the persistent index for every root in a resolved scope.
pub fn sync_index_for_scope(
    shared: &CleanupShared,
    resolved: &ResolvedScope,
    force_full: bool,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
) -> Result<IndexSyncInfo, AppError> {
    ensure_index_db(shared)?;
    let mut info = IndexSyncInfo {
        accounting: AccountingSummary {
            confidence: "observed".to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    for root in &resolved.roots {
        let spec = scope_spec_for(resolved, root);
        if let Err(e) = ensure_watcher(shared, &spec) {
            eprintln!("[cleanup] watcher unavailable for {root}: {}", e.message);
        }
        let existed = scope_exists(shared, &spec.scope_fingerprint);
        let baseline = {
            let watchers = shared.index_watchers.lock().ok();
            watchers
                .as_ref()
                .and_then(|w| {
                    w.iter()
                        .find(|w| w.scope_fingerprint == spec.scope_fingerprint)
                        .and_then(|w| w.latest_cursor())
                })
                .unwrap_or(0)
        };
        let outcome = if !existed || force_full {
            // Initial full build without a cursor, then apply any events that
            // arrived during the scan (closing the listen/enumerate race).
            let full = run_index_sync(shared, &spec, Vec::new(), false, true, None, cancel)?;
            let post = {
                let mut watchers = shared.index_watchers.lock().ok();
                watchers
                    .as_mut()
                    .and_then(|w| {
                        w.iter_mut()
                            .find(|w| w.scope_fingerprint == spec.scope_fingerprint)
                            .and_then(|w| w.take_dirty(false))
                    })
                    .map(|batch| (dirty_from_batch(shared, &batch), batch))
            };
            match post {
                Some((dirty, batch)) if !dirty.is_empty() || batch.lost_continuity => {
                    let latest = batch
                        .cursor
                        .max(baseline)
                        .max(1);
                    let inc = run_index_sync(
                        shared,
                        &spec,
                        dirty,
                        batch.lost_continuity,
                        batch.lost_continuity,
                        Some(latest),
                        cancel,
                    )?;
                    if batch.lost_continuity {
                        inc
                    } else {
                        let _ = full;
                        inc
                    }
                }
                _ => {
                    // No post-scan events: record the baseline cursor.
                    let cursor = if baseline > 0 { Some(baseline) } else { None };
                    if cursor.is_some() {
                        run_index_sync(shared, &spec, Vec::new(), false, false, cursor, cancel)?
                    } else {
                        full
                    }
                }
            }
        } else {
            let pending = {
                let mut watchers = shared.index_watchers.lock().ok();
                watchers
                    .as_mut()
                    .and_then(|w| {
                        w.iter_mut()
                            .find(|w| w.scope_fingerprint == spec.scope_fingerprint)
                            .and_then(|w| w.take_dirty(false))
                    })
                    .map(|batch| (dirty_from_batch(shared, &batch), batch))
            };
            match pending {
                Some((dirty, batch)) => {
                    let cursor = Some(batch.cursor.max(baseline).max(1));
                    run_index_sync(
                        shared,
                        &spec,
                        dirty,
                        batch.lost_continuity,
                        batch.lost_continuity,
                        cursor,
                        cancel,
                    )?
                }
                None => {
                    let cursor = if baseline > 0 { Some(baseline) } else { None };
                    run_index_sync(shared, &spec, Vec::new(), false, false, cursor, cancel)?
                }
            }
        };
        // Remove stale index scopes for the same root (e.g. scope settings or
        // exclusions changed the fingerprint) so summaries never double count
        // and retired watchers do not keep emitting events.
        prune_stale_scopes(shared, &spec);
        info.mode = Some(outcome.mode.clone());
        info.generation = Some(outcome.generation);
        info.fell_back_to_full = outcome.fell_back_to_full;
        info.fallback_reason = outcome.fallback_reason.clone();
        merge_accounting(&mut info.accounting, &outcome.accounting);
        let status = {
            let guard = shared.index_db.lock().ok();
            guard
                .as_ref()
                .and_then(|g| g.as_ref())
                .and_then(|db| query::load_scope(&db.conn, &spec.scope_fingerprint).ok().flatten())
                .map(|s| IndexScopeStatus {
                    scope_fingerprint: s.scope_fingerprint,
                    root_path: s.root_path.to_string_lossy().into_owned(),
                    volume_id: s.volume_id,
                    active_generation: s.active_generation,
                    updated_ms: s.updated_ms,
                })
        };
        if let Some(status) = status {
            info.scopes.push(status);
        }
    }
    Ok(info)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn update_unified<F: FnOnce(&mut UnifiedStatus)>(shared: &CleanupShared, job_id: &str, f: F) {
    if let Ok(mut guard) = shared.unified.lock() {
        if let Some(status) = guard.as_mut() {
            if status.job_id == job_id {
                f(status);
                if let Some(started) = Some(status.started_at_ms) {
                    status.elapsed_ms = now_ms().saturating_sub(started);
                }
            }
        }
    }
}

fn wait_job(
    shared: &CleanupShared,
    job_id: &str,
    cancel: &AtomicBool,
    state_fn: &dyn Fn() -> Result<String, AppError>,
    cancel_fn: &dyn Fn(),
) -> Result<String, AppError> {
    let deadline = std::time::Instant::now() + Duration::from_secs(3 * 3600);
    loop {
        if cancel.load(Ordering::SeqCst) {
            cancel_fn();
            // Give the job a bounded window to stop, then report cancelled.
            let stop_deadline = std::time::Instant::now() + Duration::from_secs(3);
            while std::time::Instant::now() < stop_deadline {
                if state_fn().map(|s| s != "running").unwrap_or(true) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            return Ok("cancelled".to_string());
        }
        match state_fn() {
            Ok(state) if state == "running" => {}
            Ok(state) => return Ok(state),
            Err(e) => return Err(e),
        }
        if std::time::Instant::now() > deadline {
            cancel_fn();
            return Err(AppError::new("TIMEOUT", "扫描超时"));
        }
        let _ = job_id;
        let _ = shared;
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn set_module(shared: &CleanupShared, job_id: &str, name: &str, state: &str, message: Option<String>) {
    update_unified(shared, job_id, |status| {
        status.modules.insert(
            name.to_string(),
            ModuleState {
                state: state.to_string(),
                message,
            },
        );
    });
}

fn run_coordinator(
    manager: Arc<CleanupManager>,
    job_id: String,
    resolved: ResolvedScope,
    scope_json: String,
    force_full: bool,
) {
    let shared = Arc::clone(&manager.shared);
    let cancel = cancel_flag_for(&job_id).unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
    let cancelled = || cancel.load(Ordering::SeqCst);

    // 1. Persistent index sync (full or incremental).
    update_unified(&shared, &job_id, |s| s.phase = "disk".to_string());
    for name in ["disk", "large", "dupes", "dev", "smart"] {
        set_module(&shared, &job_id, name, "pending", None);
    }
    let sync_res = sync_index_for_scope(
        &shared,
        &resolved,
        force_full,
        Some(&|| cancel.load(Ordering::SeqCst)),
    );
    match sync_res {
        Ok(info) => {
            update_unified(&shared, &job_id, |s| {
                s.index_generation = info.generation;
                s.index_scopes = info.scopes.clone();
                s.accounting = Some(info.accounting.clone());
                s.index_mode = info.mode.clone();
                s.index_fell_back_to_full = info.fell_back_to_full;
                s.index_fallback_reason = info.fallback_reason.clone();
            });
        }
        Err(e) => {
            if cancelled() {
                finalize(&shared, &job_id, "cancelled", None, None);
            } else {
                finalize(
                    &shared,
                    &job_id,
                    "failed",
                    Some(e.code.clone()),
                    Some(e.message.clone()),
                );
            }
            return;
        }
    }
    if cancelled() {
        finalize(&shared, &job_id, "cancelled", None, None);
        return;
    }

    // 2. Existing module jobs driven by the backend in order. The disk scan
    // still produces the shared snapshot consumed by large/dupes; the index
    // remains the unified persisted file inventory.
    let mut failures: Vec<String> = Vec::new();

    // Disk
    update_unified(&shared, &job_id, |s| s.phase = "disk".to_string());
    set_module(&shared, &job_id, "disk", "running", None);
    let disk_res = super::diskj::start_disk_scan(&manager, None, Some(scope_json.clone()));
    match disk_res {
        Ok(_) => {
            let wait = wait_job(
                &shared,
                &job_id,
                &cancel,
                &|| {
                    super::diskj::disk_state(&shared)
                        .map(|v| v.job.state)
                        .map_err(|e| e)
                },
                &|| {
                    let _ = super::diskj::cancel_disk_scan(&shared);
                },
            );
            match wait {
                Ok(state) => {
                    let msg = if state == "completed" {
                        set_module(&shared, &job_id, "disk", "done", None);
                        None
                    } else {
                        set_module(
                            &shared,
                            &job_id,
                            "disk",
                            if state == "cancelled" { "cancelled" } else { "failed" },
                            Some(state.clone()),
                        );
                        Some(format!("disk:{state}"))
                    };
                    if let Some(m) = msg {
                        failures.push(m);
                    }
                }
                Err(e) => {
                    set_module(&shared, &job_id, "disk", "failed", Some(e.message.clone()));
                    failures.push(format!("disk:{}", e.message));
                }
            }
        }
        Err(e) => {
            set_module(&shared, &job_id, "disk", "failed", Some(e.message.clone()));
            failures.push(format!("disk:{}", e.message));
        }
    }
    if cancelled() {
        finalize(&shared, &job_id, "cancelled", None, None);
        return;
    }

    // Large
    update_unified(&shared, &job_id, |s| s.phase = "large".to_string());
    set_module(&shared, &job_id, "large", "running", None);
    match super::largej::start_large_scan(&manager, Vec::new(), None, Some(scope_json.clone())) {
        Ok(_) => {
            let wait = wait_job(
                &shared,
                &job_id,
                &cancel,
                &|| super::largej::large_status(&shared).map(|v| v.state),
                &|| {
                    let _ = super::largej::cancel_large_scan(&shared);
                },
            );
            finish_module(&shared, &job_id, "large", wait, &mut failures);
        }
        Err(e) => {
            set_module(&shared, &job_id, "large", "failed", Some(e.message.clone()));
            failures.push(format!("large:{}", e.message));
        }
    }
    if cancelled() {
        finalize(&shared, &job_id, "cancelled", None, None);
        return;
    }

    // Dupes
    update_unified(&shared, &job_id, |s| s.phase = "dupes".to_string());
    set_module(&shared, &job_id, "dupes", "running", None);
    match super::dupesj::start_dupes_scan(&manager, Vec::new(), None, Some(scope_json.clone())) {
        Ok(_) => {
            let wait = wait_job(
                &shared,
                &job_id,
                &cancel,
                &|| super::dupesj::dupes_status(&shared).map(|v| v.state),
                &|| {
                    let _ = super::dupesj::cancel_dupes_scan(&shared);
                },
            );
            finish_module(&shared, &job_id, "dupes", wait, &mut failures);
        }
        Err(e) => {
            set_module(&shared, &job_id, "dupes", "failed", Some(e.message.clone()));
            failures.push(format!("dupes:{}", e.message));
        }
    }
    if cancelled() {
        finalize(&shared, &job_id, "cancelled", None, None);
        return;
    }

    // Developer scan
    update_unified(&shared, &job_id, |s| s.phase = "dev".to_string());
    set_module(&shared, &job_id, "dev", "running", None);
    match manager.start_scan() {
        Ok(_) => {
            let wait = wait_job(
                &shared,
                &job_id,
                &cancel,
                &|| {
                    let status = manager.scan_status()?;
                    Ok(status
                        .map(|s| match s.state {
                            muxlayer_cleanup::types::ScanState::Running => "running".to_string(),
                            muxlayer_cleanup::types::ScanState::Completed => "completed".to_string(),
                            muxlayer_cleanup::types::ScanState::Cancelled => "cancelled".to_string(),
                            muxlayer_cleanup::types::ScanState::Failed => "failed".to_string(),
                        })
                        .unwrap_or_else(|| "completed".to_string()))
                },
                &|| {
                    let _ = manager.cancel_scan(None);
                },
            );
            finish_module(&shared, &job_id, "dev", wait, &mut failures);
        }
        Err(e) => {
            set_module(&shared, &job_id, "dev", "failed", Some(e.message.clone()));
            failures.push(format!("dev:{}", e.message));
        }
    }
    if cancelled() {
        finalize(&shared, &job_id, "cancelled", None, None);
        return;
    }

    // Smart cleanup
    update_unified(&shared, &job_id, |s| s.phase = "smart".to_string());
    set_module(&shared, &job_id, "smart", "running", None);
    match super::smart_api::start_smart_scan(&manager) {
        Ok(_) => {
            let wait = wait_job(
                &shared,
                &job_id,
                &cancel,
                &|| super::smart_api::smart_status(&shared).map(|v| v.state),
                &|| {
                    let _ = super::smart_api::cancel_smart_scan(&shared);
                },
            );
            finish_module(&shared, &job_id, "smart", wait, &mut failures);
        }
        Err(e) => {
            set_module(&shared, &job_id, "smart", "failed", Some(e.message.clone()));
            failures.push(format!("smart:{}", e.message));
        }
    }
    if cancelled() {
        finalize(&shared, &job_id, "cancelled", None, None);
        return;
    }
    if failures.is_empty() {
        finalize(&shared, &job_id, "completed", None, None);
    } else {
        finalize(
            &shared,
            &job_id,
            "partial",
            Some("MODULE_FAILED".to_string()),
            Some(failures.join("; ")),
        );
    }
}

fn finish_module(
    shared: &CleanupShared,
    job_id: &str,
    name: &str,
    wait: Result<String, AppError>,
    failures: &mut Vec<String>,
) {
    match wait {
        Ok(state) if state == "completed" => set_module(shared, job_id, name, "done", None),
        Ok(state) => {
            let module_state = if state == "cancelled" { "cancelled" } else { "failed" };
            set_module(shared, job_id, name, module_state, Some(state.clone()));
            failures.push(format!("{name}:{state}"));
        }
        Err(e) => {
            set_module(shared, job_id, name, "failed", Some(e.message.clone()));
            failures.push(format!("{name}:{}", e.message));
        }
    }
}

fn finalize(
    shared: &CleanupShared,
    job_id: &str,
    state: &str,
    error_code: Option<String>,
    error_message: Option<String>,
) {
    update_unified(shared, job_id, |s| {
        s.state = state.to_string();
        s.phase = "done".to_string();
        s.finished_at_ms = Some(now_ms());
        s.error_code = error_code;
        s.error_message = error_message;
    });
}

/// Start (or return the already running) unified cleanup scan.
pub fn start_unified_scan(
    manager: Arc<CleanupManager>,
    scope_json: Option<String>,
    force_full: bool,
) -> Result<UnifiedStatus, AppError> {
    let shared = manager.shared.clone();
    if shared.op_running.load(Ordering::SeqCst) {
        return Err(AppError::new(
            "CLEANUP_PLAN_ALREADY_STARTED",
            "清理执行中，请等待完成后再开始扫描",
        ));
    }
    // Single-flight: return current running status instead of spawning a
    // duplicate job.
    {
        let guard = shared
            .unified
            .lock()
            .map_err(|_| AppError::internal("扫描协调状态不可用"))?;
        if let Some(current) = guard.as_ref() {
            if current.state == "running" {
                return Ok(current.clone());
            }
        }
    }
    // Backend resolves the scope: explicit request, otherwise the saved
    // unified scope setting, otherwise the default entire-Mac scope.
    let effective_scope_json = match scope_json.as_deref() {
        Some(raw) if !raw.trim().is_empty() => Some(raw.to_string()),
        _ => shared
            .load_settings()
            .map(|s| s.scan_scope_json)
            .unwrap_or_default()
            .trim()
            .to_string()
            .into(),
    }
    .filter(|s| !s.is_empty());
    let scope = scope_api::request_scope(effective_scope_json.as_deref(), None)?;
    let resolved = scope_api::resolve_for_shared(&shared, &scope)?;
    if resolved.roots.is_empty() {
        return Err(AppError::new("NO_VALID_ROOTS", "扫描范围为空或不可访问"));
    }
    let canonical_scope_json = serde_json::to_string(&scope).unwrap_or_default();
    let job_id = uuid::Uuid::new_v4().to_string();
    let started = now_ms();
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let initial = UnifiedStatus {
        job_id: job_id.clone(),
        state: "running".to_string(),
        phase: "preparing".to_string(),
        started_at_ms: started,
        elapsed_ms: 0,
        ..Default::default()
    };
    {
        let mut guard = shared
            .unified
            .lock()
            .map_err(|_| AppError::internal("扫描协调状态不可用"))?;
        *guard = Some(initial.clone());
    }
    // Store cancel flag in a separate registry keyed by job id (kept in the
    // module-level map to avoid serializing it).
    register_cancel(&job_id, cancel_flag.clone());
    let manager_clone = manager.clone();
    let job_clone = job_id.clone();
    tauri::async_runtime::spawn_blocking(move || {
        run_coordinator(manager_clone, job_clone, resolved, canonical_scope_json, force_full);
    });
    Ok(initial)
}

static CANCEL_FLAGS: std::sync::OnceLock<Mutex<BTreeMap<String, Arc<AtomicBool>>>> =
    std::sync::OnceLock::new();

fn cancel_map() -> &'static Mutex<BTreeMap<String, Arc<AtomicBool>>> {
    CANCEL_FLAGS.get_or_init(|| Mutex::new(BTreeMap::new()))
}

fn register_cancel(job_id: &str, flag: Arc<AtomicBool>) {
    if let Ok(mut map) = cancel_map().lock() {
        // Keep only the latest job flag to bound memory.
        map.clear();
        map.insert(job_id.to_string(), flag);
    }
}

fn cancel_flag_for(job_id: &str) -> Option<Arc<AtomicBool>> {
    cancel_map()
        .lock()
        .ok()
        .and_then(|map| map.get(job_id).cloned())
}

pub fn unified_status(shared: &CleanupShared) -> Option<UnifiedStatus> {
    let guard = shared.unified.lock().ok()?;
    guard.as_ref().map(|status| {
        let mut s = status.clone();
        s.elapsed_ms = now_ms().saturating_sub(s.started_at_ms);
        s
    })
}

pub fn cancel_unified_scan(shared: &CleanupShared) -> bool {
    let job_id = {
        let Ok(guard) = shared.unified.lock() else {
            return false;
        };
        match guard.as_ref() {
            Some(s) if s.state == "running" => s.job_id.clone(),
            _ => return false,
        }
    };
    let mut cancelled = false;
    if let Some(flag) = cancel_flag_for(&job_id) {
        flag.store(true, Ordering::SeqCst);
        cancelled = true;
    }
    // Best-effort cancel of active module jobs.
    let _ = super::diskj::cancel_disk_scan(shared);
    let _ = super::largej::cancel_large_scan(shared);
    let _ = super::dupesj::cancel_dupes_scan(shared);
    let _ = super::smart_api::cancel_smart_scan(shared);
    cancelled
}

pub fn index_status(shared: &CleanupShared) -> Result<serde_json::Value, AppError> {
    let path = index_db_path(shared);
    let exists = path.exists();
    let db_bytes = if exists {
        muxlayer_index::schema::database_size_on_disk(&path)
    } else {
        0
    };
    if !exists {
        return Ok(serde_json::json!({
            "available": false,
            "path": path.to_string_lossy(),
            "dbBytes": db_bytes,
            "scopes": [],
            "summary": null,
        }));
    }
    let conn = IndexDb::open_reader(&path)
        .map_err(|e| AppError::internal(format!("无法读取扫描索引：{e}")))?;
    let scopes = query::list_scopes(&conn)
        .map_err(|e| AppError::internal(format!("无法读取索引范围：{e}")))?;
    let mut summaries = Vec::new();
    let mut total = AccountingSummary {
        confidence: "observed".to_string(),
        ..Default::default()
    };
    let mut scope_views = Vec::new();
    let mut updated_ms = 0i64;
    for s in &scopes {
        let summary = query::summary(&conn, &s.scope_fingerprint).ok().flatten();
        if let Some(sum) = &summary {
            merge_accounting(&mut total, sum);
        }
        updated_ms = updated_ms.max(s.updated_ms);
        scope_views.push(serde_json::json!({
            "scopeFingerprint": s.scope_fingerprint,
            "rootPath": s.root_path.to_string_lossy(),
            "volumeId": s.volume_id,
            "journalKind": s.journal_kind,
            "activeGeneration": s.active_generation,
            "updatedMs": s.updated_ms,
            "summary": summary,
        }));
        if let Some(sum) = summary {
            summaries.push(sum);
        }
    }
    Ok(serde_json::json!({
        "available": true,
        "path": path.to_string_lossy(),
        "dbBytes": db_bytes,
        "schemaVersion": 1,
        "scopes": scope_views,
        "summary": if scopes.is_empty() { serde_json::Value::Null } else { serde_json::to_value(&total).unwrap_or(serde_json::Value::Null) },
        "updatedMs": updated_ms,
    }))
}

fn resolve_query_scope(conn: &rusqlite::Connection, requested: Option<&str>) -> Result<ScopeInfo, AppError> {
    if let Some(fp) = requested.filter(|s| !s.trim().is_empty()) {
        return query::load_scope(conn, fp)
            .map_err(|e| AppError::internal(e.to_string()))?
            .ok_or_else(|| AppError::new("NOT_FOUND", "索引范围不存在"));
    }
    let scopes = query::list_scopes(conn).map_err(|e| AppError::internal(e.to_string()))?;
    match scopes.len() {
        0 => Err(AppError::new("NOT_FOUND", "尚无已建立的扫描索引")),
        1 => Ok(scopes.into_iter().next().unwrap()),
        _ => {
            // Pick the most recently updated scope for default single-scope
            // queries; callers can disambiguate via scope_fingerprint.
            Ok(scopes.into_iter().next().unwrap())
        }
    }
}

pub fn index_summary(shared: &CleanupShared) -> Result<AccountingSummary, AppError> {
    let path = index_db_path(shared);
    if !path.exists() {
        return Err(AppError::new("NOT_FOUND", "尚无已建立的扫描索引"));
    }
    let conn = IndexDb::open_reader(&path)
        .map_err(|e| AppError::internal(format!("无法读取扫描索引：{e}")))?;
    let scopes = query::list_scopes(&conn).map_err(|e| AppError::internal(e.to_string()))?;
    if scopes.is_empty() {
        return Err(AppError::new("NOT_FOUND", "尚无已建立的扫描索引"));
    }
    let mut total = AccountingSummary {
        confidence: "observed".to_string(),
        ..Default::default()
    };
    for s in &scopes {
        if let Some(sum) = query::summary(&conn, &s.scope_fingerprint)
            .map_err(|e| AppError::internal(e.to_string()))?
        {
            merge_accounting(&mut total, &sum);
        }
    }
    Ok(total)
}

pub fn index_children(
    shared: &CleanupShared,
    scope_fp: Option<String>,
    path: Option<String>,
    dir_id: Option<i64>,
    offset: u32,
    limit: u32,
    sort: String,
) -> Result<query::ChildrenPage, AppError> {
    let db_path = index_db_path(shared);
    let conn = IndexDb::open_reader(&db_path)
        .map_err(|e| AppError::internal(format!("无法读取扫描索引：{e}")))?;
    let scope = resolve_query_scope(&conn, scope_fp.as_deref())?;
    let dir_id = match dir_id {
        Some(id) => id,
        None => match path {
            Some(p) => query::resolve_dir_path(&conn, &scope.scope_fingerprint, Path::new(&p))
                .map_err(|e| AppError::internal(e.to_string()))?
                .ok_or_else(|| AppError::new("NOT_FOUND", "目录不在索引中"))?,
            None => scope.root_dir_id,
        },
    };
    query::list_children(&conn, &scope.scope_fingerprint, dir_id, offset, limit.min(500), &sort)
        .map_err(|e| AppError::internal(e.to_string()))
}

pub fn index_files(
    shared: &CleanupShared,
    scope_fp: Option<String>,
    offset: u32,
    limit: u32,
    min_bytes: u64,
) -> Result<query::FilePage, AppError> {
    let db_path = index_db_path(shared);
    let conn = IndexDb::open_reader(&db_path)
        .map_err(|e| AppError::internal(format!("无法读取扫描索引：{e}")))?;
    let scope = resolve_query_scope(&conn, scope_fp.as_deref())?;
    query::page_files(&conn, &scope.scope_fingerprint, offset, limit.min(500), min_bytes)
        .map_err(|e| AppError::internal(e.to_string()))
}

pub fn index_top(
    shared: &CleanupShared,
    scope_fp: Option<String>,
    kind: &str,
    limit: u32,
) -> Result<serde_json::Value, AppError> {
    let db_path = index_db_path(shared);
    let conn = IndexDb::open_reader(&db_path)
        .map_err(|e| AppError::internal(format!("无法读取扫描索引：{e}")))?;
    let scope = resolve_query_scope(&conn, scope_fp.as_deref())?;
    let limit = limit.min(500);
    if kind == "dirs" {
        let rows: Vec<IndexedDirRow> =
            query::top_directories(&conn, &scope.scope_fingerprint, limit)
                .map_err(|e| AppError::internal(e.to_string()))?;
        serde_json::to_value(rows).map_err(|e| AppError::internal(e.to_string()))
    } else {
        let rows: Vec<IndexedFileRow> = query::top_files(&conn, &scope.scope_fingerprint, limit)
            .map_err(|e| AppError::internal(e.to_string()))?;
        serde_json::to_value(rows).map_err(|e| AppError::internal(e.to_string()))
    }
}

pub fn index_lookup(
    shared: &CleanupShared,
    scope_fp: Option<String>,
    hi: u64,
    lo: u64,
) -> Result<Option<query::IdentityLookup>, AppError> {
    let db_path = index_db_path(shared);
    let conn = IndexDb::open_reader(&db_path)
        .map_err(|e| AppError::internal(format!("无法读取扫描索引：{e}")))?;
    let scope = resolve_query_scope(&conn, scope_fp.as_deref())?;
    query::lookup_identity(&conn, &scope.scope_fingerprint, hi, lo)
        .map_err(|e| AppError::internal(e.to_string()))
}

pub fn refresh_index_explicit(
    manager: &Arc<CleanupManager>,
    scope_json: Option<String>,
) -> Result<IndexSyncInfo, AppError> {
    let shared = &manager.shared;
    let scope = scope_api::request_scope(scope_json.as_deref(), None)?;
    let resolved = scope_api::resolve_for_shared(shared, &scope)?;
    let info = sync_index_for_scope(shared, &resolved, false, None)?;
    if let Ok(mut guard) = shared.unified.lock() {
        if let Some(status) = guard.as_mut() {
            status.accounting = Some(info.accounting.clone());
            status.index_generation = info.generation;
            status.index_scopes = info.scopes.clone();
            status.index_mode = info.mode.clone();
        }
    }
    let _ = (CleanupIndexUpdated {
        job_id: "index-refresh".to_string(),
        generation: info.generation.unwrap_or(0),
        files: info.accounting.files,
        allocated_bytes: info.accounting.allocated_bytes,
    })
    .emit(manager.app_handle());
    Ok(info)
}

pub fn reset_index(shared: &CleanupShared) -> Result<(), AppError> {
    ensure_index_db(shared)?;
    let mut guard = shared
        .index_db
        .lock()
        .map_err(|_| AppError::internal("索引状态不可用"))?;
    let db = guard
        .as_mut()
        .ok_or_else(|| AppError::internal("索引数据库不可用"))?;
    db.reset()
        .map_err(|e| AppError::internal(format!("重置扫描索引失败：{e}")))?;
    drop(guard);
    if let Ok(mut watchers) = shared.index_watchers.lock() {
        watchers.clear();
    }
    Ok(())
}

/// Spawn the background monitor loop once. It drains watcher events, applies
/// debounced incremental index refreshes while no scan is running, and emits
/// `CleanupIndexUpdated` so UI can refresh.
pub fn ensure_index_monitor(manager: &Arc<CleanupManager>) {
    let shared = manager.shared.clone();
    if shared
        .index_monitor_started
        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
        .is_err()
    {
        return;
    }
    let weak: Weak<CleanupManager> = Arc::downgrade(manager);
    let _ = std::thread::Builder::new()
        .name("muxlayer-index-monitor".to_string())
        .spawn(move || loop {
            std::thread::sleep(Duration::from_millis(400));
            let Some(manager) = weak.upgrade() else {
                break;
            };
            let shared = &manager.shared;
            let running = shared
                .unified
                .lock()
                .ok()
                .and_then(|g| g.as_ref().map(|s| s.state == "running"))
                .unwrap_or(false);
            if running || shared.op_running.load(Ordering::SeqCst) {
                continue;
            }
            // Only monitor scopes that were armed.
            let work: Vec<(ScopeSpec, Vec<DirtyDir>, bool, Option<i64>)> = {
                let Ok(mut watchers) = shared.index_watchers.lock() else {
                    continue;
                };
                let mut work = Vec::new();
                let now = std::time::Instant::now();
                for w in watchers.iter_mut() {
                    w.drain_events();
                    if !w.queue.ready(now) {
                        continue;
                    }
                    let batch = w.queue.take();
                    if batch.events.is_empty() && !batch.lost_continuity {
                        continue;
                    }
                    let spec = ScopeSpec {
                        root: w.root.clone(),
                        scope_fingerprint: w.scope_fingerprint.clone(),
                    };
                    // Only persist the cursor that corresponds to the drained
                    // batch; reading a newer live id here could skip events
                    // still buffered in FSEvents across a crash.
                    let cursor = batch.cursor;
                    let dirty = dirty_from_batch(shared, &batch);
                    if dirty.is_empty() && !batch.lost_continuity {
                        continue;
                    }
                    work.push((
                        spec,
                        dirty,
                        batch.lost_continuity,
                        Some(cursor),
                    ));
                }
                work
            };
            for (spec, dirty, lost, cursor) in work {
                match run_index_sync(shared, &spec, dirty, lost, lost, cursor, None) {
                    Ok(outcome) => {
                        if let Ok(mut guard) = shared.unified.lock() {
                            if let Some(status) = guard.as_mut() {
                                if status.state != "running" {
                                    status.accounting = Some(outcome.accounting.clone());
                                    status.index_generation = Some(outcome.generation);
                                    status.index_mode = Some(outcome.mode.clone());
                                }
                            }
                        }
                        let _ = (CleanupIndexUpdated {
                            job_id: "index-incremental".to_string(),
                            generation: outcome.generation,
                            files: outcome.accounting.files,
                            allocated_bytes: outcome.accounting.allocated_bytes,
                        })
                        .emit(manager.app_handle());
                    }
                    Err(e) => {
                        eprintln!("[cleanup] incremental index refresh failed: {}", e.message);
                        // Mark the watcher queue as lost so the next refresh
                        // falls back to a full calibration.
                        if let Ok(mut watchers) = shared.index_watchers.lock() {
                            if let Some(w) = watchers
                                .iter_mut()
                                .find(|w| w.scope_fingerprint == spec.scope_fingerprint)
                            {
                                w.queue.mark_lost();
                            }
                        }
                    }
                }
            }
        });
}

pub fn ensure_monitor_started(manager: &Arc<CleanupManager>) {
    ensure_index_monitor(manager);
}

/// Force an index refresh for all armed watchers (used by explicit IPC).
pub fn explicit_refresh_with_monitor(
    manager: &Arc<CleanupManager>,
    scope_json: Option<String>,
) -> Result<IndexSyncInfo, AppError> {
    ensure_index_monitor(manager);
    refresh_index_explicit(manager, scope_json)
}
