//! Shared runtime context for R3–Final cleanup modules: bounded job slots
//! (single-flight scans + cancel flags), cross-module operation generation
//! and single file-operation lock. All file mutations still happen in
//! `muxlayer-cleanup`; this module only coordinates state.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

use crate::errors::AppError;
use crate::storage::db::DbPool;

use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::types::ProtectionRule;

use super::store;

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct JobView {
    pub scan_id: Option<String>,
    /// idle | running | completed | cancelled | failed
    pub state: String,
    pub generation: u64,
    pub stale: bool,
    pub started_at_ms: i64,
    pub finished_at_ms: Option<i64>,
    pub elapsed_ms: i64,
    pub phase: String,
    pub message: Option<String>,
    pub scanned: u64,
    pub total: u64,
    pub matched: u64,
    pub bytes: u64,
    pub errors: u64,
    pub warnings: u32,
}

impl JobView {
    pub fn idle() -> Self {
        Self {
            state: "idle".to_string(),
            ..Default::default()
        }
    }
}

/// One scan slot: job view + cancel flag + last snapshot.
pub struct JobSlot<T> {
    pub view: Mutex<JobView>,
    pub cancel: Mutex<Option<Arc<AtomicBool>>>,
    pub result: Mutex<Option<T>>,
}

impl<T> Default for JobSlot<T> {
    fn default() -> Self {
        Self {
            view: Mutex::new(JobView::idle()),
            cancel: Mutex::new(None),
            result: Mutex::new(None),
        }
    }
}

impl<T> JobSlot<T> {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn view_snapshot(&self) -> JobView {
        self.view
            .lock()
            .map(|g| g.clone())
            .unwrap_or_else(|_| JobView::idle())
    }
    pub fn is_running(&self) -> bool {
        self.view_snapshot().state == "running"
    }
    /// Start a new job. Returns None when already running.
    pub fn try_begin(&self, scan_id: Option<String>, generation: u64) -> Option<Arc<AtomicBool>> {
        let mut v = self.view.lock().ok()?;
        if v.state == "running" {
            return None;
        }
        let cancel = Arc::new(AtomicBool::new(false));
        *v = JobView {
            scan_id,
            state: "running".to_string(),
            generation,
            stale: false,
            started_at_ms: chrono::Utc::now().timestamp_millis(),
            finished_at_ms: None,
            elapsed_ms: 0,
            phase: "starting".to_string(),
            message: None,
            scanned: 0,
            total: 0,
            matched: 0,
            bytes: 0,
            errors: 0,
            warnings: 0,
        };
        if let Ok(mut c) = self.cancel.lock() {
            *c = Some(cancel.clone());
        }
        Some(cancel)
    }
    pub fn update_progress(&self, f: impl FnOnce(&mut JobView)) {
        if let Ok(mut v) = self.view.lock() {
            f(&mut v);
            v.elapsed_ms = chrono::Utc::now()
                .timestamp_millis()
                .saturating_sub(v.started_at_ms);
        }
    }
    pub fn finish(&self, state: &str, phase: &str, message: Option<String>) {
        if let Ok(mut v) = self.view.lock() {
            v.state = state.to_string();
            v.phase = phase.to_string();
            v.message = message;
            v.finished_at_ms = Some(chrono::Utc::now().timestamp_millis());
            v.elapsed_ms = chrono::Utc::now()
                .timestamp_millis()
                .saturating_sub(v.started_at_ms);
        }
        if let Ok(mut c) = self.cancel.lock() {
            *c = None;
        }
    }
    pub fn request_cancel(&self) -> bool {
        if let Ok(c) = self.cancel.lock() {
            if let Some(flag) = c.as_ref() {
                flag.store(true, Ordering::SeqCst);
                return true;
            }
        }
        false
    }
    pub fn cancel_flag(&self) -> Arc<AtomicBool> {
        self.cancel
            .lock()
            .ok()
            .and_then(|c| c.clone())
            .unwrap_or_else(|| Arc::new(AtomicBool::new(false)))
    }
}

/// RAII guard for the single global file-operation lock. Dropping it (even on
/// early error return) releases the lock; no auto-retry ever happens.
pub struct OpGuard {
    shared: Arc<CleanupShared>,
}

impl OpGuard {
    pub fn acquire(shared: &Arc<CleanupShared>) -> Result<Self, AppError> {
        shared
            .op_running
            .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
            .map_err(|_| {
                AppError::new(
                    "CLEANUP_PLAN_ALREADY_STARTED",
                    "已有清理任务正在执行，请等待完成",
                )
            })?;
        Ok(Self {
            shared: shared.clone(),
        })
    }
}

impl Drop for OpGuard {
    fn drop(&mut self) {
        self.shared.op_running.store(false, Ordering::SeqCst);
    }
}

/// Shared scan snapshot produced by disk analysis and reused by large/dupes.
/// The snapshot lives behind an `RwLock` so incremental refresh commits small
/// in-memory deltas in place without cloning the whole tree; readers hold a
/// read guard only while deriving views.
pub struct SharedScanSnapshot {
    pub snapshot: Arc<std::sync::RwLock<muxlayer_cleanup::snapshot::ScanSnapshot>>,
    pub resolved: muxlayer_cleanup::scope::ResolvedScope,
    pub generation: u64,
    /// Actual persisted inventory version when this snapshot was derived
    /// from the file index (None for legacy direct-walk snapshots).
    pub inventory_version: Option<muxlayer_cleanup::types::InventoryVersion>,
}

impl SharedScanSnapshot {
    pub fn with_snapshot<T>(
        &self,
        f: impl FnOnce(&muxlayer_cleanup::snapshot::ScanSnapshot) -> T,
    ) -> T {
        match self.snapshot.read() {
            Ok(guard) => f(&guard),
            Err(poisoned) => f(&poisoned.into_inner()),
        }
    }
}

pub struct CleanupShared {
    pub db: DbPool,
    pub app_data_dir: PathBuf,
    pub home: PathBuf,
    pub quarantine_root: PathBuf,
    pub extra_protected: Vec<PathBuf>,
    pub op_generation: AtomicU64,
    /// Serializes result publication (verify + generation bump + install) and
    /// generation-invalidating mutations. Never held across filesystem scans,
    /// SQLite queries or external subprocesses (R9-094).
    publication_lock: Mutex<()>,
    pub op_running: AtomicBool,
    pub op_cancel: Mutex<Option<Arc<AtomicBool>>>,
    /// True when startup recovery (interrupted history / quarantine
    /// reconciliation) failed and must be retried lazily on next access.
    pub recovery_pending: AtomicBool,
    pub apps: Mutex<Option<super::apps_api::AppsCache>>,
    pub associations: Mutex<HashMap<String, super::apps_api::AssocCache>>,
    pub smart: Mutex<Option<super::smart_api::SmartCache>>,
    pub disk: Mutex<Option<Arc<super::diskj::DiskCache>>>,
    pub large: Mutex<Option<Arc<super::largej::LargeCache>>>,
    pub dupes: Mutex<Option<Arc<super::dupesj::DupesCache>>>,
    pub startup: Mutex<Option<super::startupj::StartupCache>>,
    pub scan_snapshot: Mutex<Option<Arc<SharedScanSnapshot>>>,
    /// Single-flight state + cancel flag for shared-snapshot incremental refresh.
    pub scope_refresh: JobSlot<()>,
    /// Persistent file index connection (writer side). Queries open
    /// read-only connections so a long scan never blocks UI reads.
    pub index_db: Mutex<Option<muxlayer_index::db::IndexDb>>,
    /// Filesystem watchers armed for indexed roots (macOS FSEvents).
    pub index_watchers: Mutex<Vec<super::unified::RootWatcher>>,
    /// Unified scan coordinator status (single-flight backend orchestration).
    pub unified: Mutex<Option<super::unified::UnifiedStatus>>,
    /// Guard so the background event monitor thread is spawned once.
    pub index_monitor_started: AtomicBool,
    pub plans: Mutex<super::fileplans::FilePlanStore>,
    /// File-index changes observed since the last completed business
    /// publication (background watcher + explicit sync). Used to skip modules
    /// whose inputs were provably unaffected (R9-091).
    pending_changes: Mutex<muxlayer_index::incremental::ChangeSet>,
}

impl CleanupShared {
    pub fn new(db: DbPool, app_data_dir: PathBuf, extra_protected: Vec<PathBuf>) -> Self {
        let raw_home = crate::fsutil::home_dir().unwrap_or_else(|_| app_data_dir.clone());
        let home = std::fs::canonicalize(&raw_home).unwrap_or(raw_home);
        let app_data = std::fs::canonicalize(&app_data_dir).unwrap_or(app_data_dir);
        let quarantine_root = app_data.join("cleanup").join("quarantine");
        Self {
            db,
            app_data_dir: app_data,
            home,
            quarantine_root,
            extra_protected,
            op_generation: AtomicU64::new(0),
            publication_lock: Mutex::new(()),
            op_running: AtomicBool::new(false),
            op_cancel: Mutex::new(None),
            recovery_pending: AtomicBool::new(false),
            apps: Mutex::new(None),
            associations: Mutex::new(HashMap::new()),
            smart: Mutex::new(None),
            disk: Mutex::new(None),
            large: Mutex::new(None),
            dupes: Mutex::new(None),
            startup: Mutex::new(None),
            scan_snapshot: Mutex::new(None),
            scope_refresh: JobSlot::new(),
            index_db: Mutex::new(None),
            index_watchers: Mutex::new(Vec::new()),
            unified: Mutex::new(None),
            index_monitor_started: AtomicBool::new(false),
            plans: Mutex::new(super::fileplans::FilePlanStore::default()),
            pending_changes: Mutex::new(muxlayer_index::incremental::ChangeSet::default()),
        }
    }

    pub fn with_conn<T>(
        &self,
        f: impl FnOnce(&rusqlite::Connection) -> Result<T, AppError>,
    ) -> Result<T, AppError> {
        let conn = self
            .db
            .get()
            .map_err(|e| AppError::internal(format!("数据库不可用：{e}")))?;
        f(&conn)
    }

    pub fn load_settings(&self) -> Result<store::CleanupSettings, AppError> {
        let mut settings = self.with_conn(store::load_settings)?;
        super::scope_api::sanitize_settings(&mut settings);
        Ok(settings)
    }

    pub fn load_rules(&self) -> Result<Vec<ProtectionRule>, AppError> {
        let rules = self.with_conn(store::list_protections)?;
        Ok(super::scope_api::sanitize_rules(rules))
    }

    pub fn policy_now(&self) -> ProtectionPolicy {
        let rules = self.load_rules().unwrap_or_default();
        ProtectionPolicy::new(&rules, &self.extra_protected)
    }

    /// Fallible policy load for any path that is about to create or execute a
    /// cleanup plan: a transient DB failure must abort instead of silently
    /// dropping all user protection rules.
    pub fn try_policy_now(&self) -> Result<ProtectionPolicy, AppError> {
        let rules = self.load_rules()?;
        Ok(ProtectionPolicy::new(&rules, &self.extra_protected))
    }

    pub fn clear_scan_snapshot(&self) {
        if let Ok(mut g) = self.scan_snapshot.lock() {
            *g = None;
        }
    }

    pub fn generation(&self) -> u64 {
        self.op_generation.load(Ordering::SeqCst)
    }

    /// Acquire the publication critical section. Holders must only perform
    /// in-memory validation/install and generation bookkeeping; never I/O.
    pub fn publication_guard(&self) -> std::sync::MutexGuard<'_, ()> {
        self.publication_lock
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Bump the generation without acquiring the publication lock. Callers
    /// must already hold `publication_guard()`.
    pub fn bump_generation_locked(&self) -> u64 {
        self.op_generation.fetch_add(1, Ordering::SeqCst) + 1
    }

    pub fn bump_generation(&self) -> u64 {
        let _guard = self.publication_guard();
        self.bump_generation_locked()
    }

    pub fn is_stale(&self, generation: u64) -> bool {
        generation != self.generation()
    }

    /// Merge newly observed index changes into the pending business-change
    /// set. Keeps a bounded copy; overflow marks the set truncated so
    /// consumers fall back to full re-derivation.
    pub fn merge_pending_changes(&self, changes: &muxlayer_index::incremental::ChangeSet) {
        if changes.is_empty() && !changes.truncated {
            return;
        }
        let Ok(mut pending) = self.pending_changes.lock() else {
            return;
        };
        pending.truncated |= changes.truncated;
        pending.previous_generation = pending
            .previous_generation
            .min(if changes.previous_generation > 0 {
                changes.previous_generation
            } else {
                pending.previous_generation
            });
        pending.new_generation = pending.new_generation.max(changes.new_generation);
        pending.event_cursor = pending.event_cursor.max(changes.event_cursor);
        const LIMIT: usize = 8192;
        let mut truncated = pending.truncated;
        let mut push_entries = |dst: &mut Vec<muxlayer_index::incremental::ChangeEntry>,
                                src: &[muxlayer_index::incremental::ChangeEntry]| {
            for e in src {
                if dst.len() >= LIMIT {
                    truncated = true;
                    break;
                }
                dst.push(e.clone());
            }
        };
        push_entries(&mut pending.added_entries, &changes.added_entries);
        push_entries(&mut pending.removed_entries, &changes.removed_entries);
        push_entries(&mut pending.updated_entries, &changes.updated_entries);
        pending.truncated = truncated;
        for d in &changes.changed_directories {
            if pending.changed_directories.len() >= LIMIT {
                pending.truncated = true;
                break;
            }
            if !pending.changed_directories.contains(d) {
                pending.changed_directories.push(d.clone());
            }
        }
        for id in &changes.changed_file_identities {
            if pending.changed_file_identities.len() >= LIMIT {
                pending.truncated = true;
                break;
            }
            if !pending.changed_file_identities.contains(id) {
                pending.changed_file_identities.push(id.clone());
            }
        }
        for p in &changes.invalidated_subtrees {
            if pending.invalidated_subtrees.len() >= LIMIT {
                pending.truncated = true;
                break;
            }
            if !pending.invalidated_subtrees.contains(p) {
                pending.invalidated_subtrees.push(p.clone());
            }
        }
    }

    pub fn pending_changes_snapshot(&self) -> muxlayer_index::incremental::ChangeSet {
        self.pending_changes
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default()
    }

    pub fn clear_pending_changes(&self) {
        if let Ok(mut pending) = self.pending_changes.lock() {
            *pending = muxlayer_index::incremental::ChangeSet::default();
        }
    }

    /// Ensure the quarantine root exists as a real 0700 directory inside the
    /// canonical app data directory. Rejects symlinks.
    pub fn ensure_quarantine_root(&self) -> Result<PathBuf, AppError> {
        let root = &self.quarantine_root;
        if let Ok(meta) = std::fs::symlink_metadata(root) {
            if meta.file_type().is_symlink() || !meta.is_dir() {
                return Err(AppError::new(
                    "QUARANTINE_UNAVAILABLE",
                    "隔离区路径不是有效目录，拒绝操作",
                ));
            }
        } else {
            std::fs::create_dir_all(root)
                .map_err(|e| AppError::internal(format!("无法创建隔离区目录：{e}")))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(root, std::fs::Permissions::from_mode(0o700));
            }
        }
        Ok(root.clone())
    }
}

/// Which filesystem guard applies when a module checks a candidate path.
pub fn is_path_blocked(
    _shared: &CleanupShared,
    policy: &ProtectionPolicy,
    path: &std::path::Path,
    allow_system_paths: bool,
) -> Option<String> {
    if policy.is_excluded(path) {
        return Some("路径已被排除".to_string());
    }
    if allow_system_paths {
        policy.user_protection_reason(path)
    } else {
        policy
            .is_protected(path)
            .or_else(|| policy.user_protection_reason(path))
    }
}

/// Emit a throttled progress update into a job view; returns true when the
/// update was applied. `last_ms` is owned by the caller's scan closure.
pub fn throttled_progress(now_ms: i64, last_ms: &mut i64, interval_ms: i64) -> bool {
    if now_ms - *last_ms < interval_ms {
        return false;
    }
    *last_ms = now_ms;
    true
}
