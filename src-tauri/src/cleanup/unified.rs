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
use muxlayer_index::incremental::{load_cursor, ChangeSet, DirtyDir};
use muxlayer_index::watcher::RefreshIntent;
use muxlayer_index::names::fnv1a_hex;
use muxlayer_index::query::{
    self, IndexedDirRow, IndexedFileRow, ScopeInfo,
};
use muxlayer_index::derive::{
    derive_views, verify_inventory_version, DeriveOptions, DeriveScope, DerivedViews,
};
use muxlayer_index::preview::ProvisionalPreview;
use muxlayer_index::sync::{
    sync_scope_with_observer, CoverageContext, SyncOutcome, SyncRequest,
};
use muxlayer_index::writer::{CursorUpdate, ScopeSpec, WalkSummary};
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

/// Diagnostic metrics for one unified scan (names align with the Batch A.1
/// metrics contract; all values are observed, never estimated).
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScanMetrics {
    pub scope_fingerprint: String,
    pub scan_mode: Option<String>,
    pub index_elapsed_ms: u64,
    pub directories_enumerated: u64,
    pub entries_observed: u64,
    pub files_observed: u64,
    pub unique_file_objects: u64,
    pub metadata_backfills: u64,
    pub bulk_fallback_dirs: u64,
    pub duplicate_directory_visits: u64,
    pub index_errors: u64,
    pub index_bytes: u64,
    pub external_subprocess_count: u64,
    pub modules_skipped_unchanged: bool,
    pub disk_derived_from_index: bool,
    /// First time any valid business result became available (either a
    /// real provisional preview during enumeration or the verified disk
    /// module derived from the published index), measured from coordinator
    /// start.
    #[serde(default)]
    pub first_result_ms: Option<u64>,
    /// First time a provisional preview from the current enumeration was
    /// published (ms since coordinator start).
    #[serde(default)]
    pub first_provisional_ms: Option<u64>,
    /// Number of provisional preview snapshots published for this scan.
    #[serde(default)]
    pub provisional_updates: u64,
    /// Observed per-module start→terminal durations (overlapping modules run
    /// concurrently; each duration is its own wall time).
    #[serde(default)]
    pub module_ms: BTreeMap<String, u64>,
    pub filesystem_access: Option<serde_json::Value>,
    pub phase_ms: BTreeMap<String, i64>,
    /// Event-queue / incremental refresh accounting (observed).
    #[serde(default)]
    pub events_received: u64,
    #[serde(default)]
    pub events_merged: u64,
    #[serde(default)]
    pub events_coalesced: u64,
    #[serde(default)]
    pub events_ignored_internal: u64,
    #[serde(default)]
    pub events_ignored_excluded: u64,
    #[serde(default)]
    pub directories_refreshed: u64,
    #[serde(default)]
    pub subtrees_refreshed: u64,
    #[serde(default)]
    pub entries_refreshed: u64,
    #[serde(default)]
    pub scope_reconciliations: u64,
    #[serde(default)]
    pub full_rebuilds: u64,
    #[serde(default)]
    pub fallback_reasons: Vec<String>,
    #[serde(default)]
    pub accounting_mode: Option<String>,
    /// Aggregated bounded change set for this sync (for selective business
    /// module invalidation).
    #[serde(default)]
    pub changes: ChangeSet,
    /// Why each module was reused or re-executed for this scan.
    #[serde(default)]
    pub module_reuse_reasons: BTreeMap<String, String>,
    #[serde(default)]
    pub changeset_added: usize,
    #[serde(default)]
    pub changeset_removed: usize,
    #[serde(default)]
    pub changeset_updated: usize,
    #[serde(default)]
    pub changeset_changed_directories: usize,
    #[serde(default)]
    pub changeset_invalidated_subtrees: usize,
    #[serde(default)]
    pub changeset_truncated: bool,
    /// Structured external process summary for this scan (program/reason/phase
    /// breakdown; no user paths, args or environment values).
    #[serde(default)]
    pub process_summary: Option<muxlayer_cleanup::proc::ProcessSummary>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UnifiedStatus {
    pub job_id: String,
    /// running | completed | partial | cancelled | failed
    pub state: String,
    pub phase: String,
    pub scope_fingerprint: String,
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
    #[serde(default)]
    pub watcher_unavailable: bool,
    #[serde(default)]
    pub watcher_error: Option<String>,
    /// Persisted coverage record(s) for the built root(s).
    #[serde(default)]
    pub coverage: Vec<serde_json::Value>,
    #[serde(default)]
    pub metrics: ScanMetrics,
    /// Read-only preview of entries observed by the current scan while the
    /// persistent index is still building. Never carries cleanup authority.
    #[serde(default)]
    pub provisional: Option<ProvisionalPreview>,
    #[serde(default)]
    pub cancel_requested: bool,
}

pub struct RootWatcher {
    pub root: PathBuf,
    pub scope_fingerprint: String,
    pub queue: muxlayer_index::watcher::EventQueue,
    /// User + internal exclusions applied to events and incremental refresh.
    pub exclude_paths: Vec<PathBuf>,
    pub coverage_context: CoverageContext,
    /// False when the platform watcher could not be armed. The index cannot
    /// prove "no change" in that state, so the next sync forces a full walk
    /// (R9-044) instead of silently reusing possibly stale rows.
    pub watch_available: bool,
    pub watch_error: Option<String>,
    #[cfg(target_os = "macos")]
    pub fse: Option<muxlayer_index::watcher::FsEventsWatcher>,
    #[cfg(target_os = "windows")]
    pub win: Option<muxlayer_index::watcher::WindowsChangeWatcher>,
}

impl RootWatcher {
    fn drain_events(&mut self) {
        let mut collected: Vec<muxlayer_index::watcher::WatchEvent> = Vec::new();
        let mut lost: Option<String> = None;
        #[cfg(target_os = "macos")]
        if let Some(fse) = self.fse.as_ref() {
            let batch = fse.drain();
            if batch.lost_continuity {
                lost = Some(batch.reason.clone().unwrap_or_else(|| "fsevents_lost".to_string()));
            }
            collected.extend(batch.events);
        }
        #[cfg(target_os = "windows")]
        if let Some(win) = self.win.as_ref() {
            let batch = win.drain();
            if batch.lost_continuity {
                lost = Some(batch.reason.clone().unwrap_or_else(|| "usn_lost".to_string()));
            }
            collected.extend(batch.events);
        }
        if let Some(reason) = lost {
            let _ = reason;
            self.queue.mark_lost();
        }
        for event in &collected {
            self.queue.push(event);
        }
    }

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
        self.fse.as_ref().and_then(|f| {
            if f.is_resumed() {
                // Replayed history: only advance over events actually
                // delivered to us, never to the stream's armed baseline.
                let latest = f.latest_event_id();
                if latest > 0 {
                    Some(latest as i64)
                } else {
                    None
                }
            } else {
                Some(f.latest_event_id().max(f.baseline_event_id()) as i64)
            }
        })
    }

    #[cfg(target_os = "windows")]
    fn latest_cursor(&self) -> Option<i64> {
        self.win.as_ref().and_then(|w| {
            if w.resumed_from_cursor() {
                let latest = w.latest_event_id();
                if latest > 0 {
                    Some(latest as i64)
                } else {
                    None
                }
            } else {
                let v = w.latest_event_id().max(w.baseline_event_id());
                if v > 0 {
                    Some(v as i64)
                } else {
                    None
                }
            }
        })
    }

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    fn latest_cursor(&self) -> Option<i64> {
        None
    }

    fn continuity_guaranteed(&self) -> bool {
        #[cfg(target_os = "macos")]
        {
            self.fse.is_some()
        }
        #[cfg(target_os = "windows")]
        {
            self.win
                .as_ref()
                .map(|w| w.continuity_guaranteed())
                .unwrap_or(false)
        }
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        {
            false
        }
    }
}


fn prune_stale_scopes(shared: &CleanupShared, keep: &ScopeSpec, current_roots: &[String]) {
    let stale: Vec<String> = {
        let Ok(guard) = shared.index_db.lock() else {
            return;
        };
        let Some(db) = guard.as_ref() else {
            return;
        };
        let root_paths: Vec<PathBuf> = current_roots.iter().map(PathBuf::from).collect();
        let mut stmt = match db
            .conn
            .prepare("SELECT scope_fingerprint, root_path FROM index_scopes")
        {
            Ok(st) => st,
            Err(_) => return,
        };
        let rows = match stmt.query_map([], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, Vec<u8>>(1)?))
        }) {
            Ok(rows) => rows,
            Err(_) => return,
        };
        let mut out = Vec::new();
        for row in rows.flatten() {
            let (fp, raw_root) = row;
            if fp == keep.scope_fingerprint {
                continue;
            }
            let root = muxlayer_index::names::decode_path(&raw_root);
            let same_root = root == keep.root;
            let nested = root_paths
                .iter()
                .any(|r| &root != r && root.starts_with(r));
            if same_root || nested {
                out.push(fp);
            }
        }
        out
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

/// Revision schema for configuration/protection hashes. Bump when the meaning
/// of an input changes so old cached results cannot be reused.
const REVISION_SCHEMA: &str = "cleanup-r9-a12-rev1";
const DERIVE_ALGORITHM_VERSION: &str = "derive-v1";
const LARGE_ALGORITHM_VERSION: &str = "large-v1";
const DEVELOPER_ALGORITHM_VERSION: &str = "developer-v1";
const SMART_ALGORITHM_VERSION: &str = "smart-rules-v1";
const DUPLICATE_ALGORITHM_VERSION: &str = "dupes-v1";

fn revision_hash(parts: &[String]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for part in parts {
        for b in (part.len() as u64).to_le_bytes() {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x100000001b3);
        }
        for b in part.as_bytes() {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x100000001b3);
        }
    }
    // Never emit 0: it is reserved for legacy/unpopulated versions.
    h.max(1)
}

/// Current protection and configuration revisions derived from the single
/// authoritative stores (settings/protection rules) plus algorithm versions.
/// Changing a threshold, rule toggle, protection rule or tool environment
/// invalidates derived results without re-walking the filesystem (R9-095).
pub(crate) fn current_inventory_revisions(
    shared: &CleanupShared,
) -> Result<(u64, u64), AppError> {
    let settings = shared.load_settings()?;
    let rules = shared.load_rules()?;
    let mut protection_parts: Vec<String> = vec![
        REVISION_SCHEMA.to_string(),
        "protection".to_string(),
        format!("builtin:{}", muxlayer_cleanup::protection::builtin_rules().len()),
    ];
    for rule in &rules {
        let serialized = serde_json::to_string(rule)
            .map_err(|e| AppError::internal(format!("序列化保护规则失败：{e}")))?;
        protection_parts.push(format!("{}:{}:{}:{:?}", rule.id, rule.kind, rule.value, rule.note));
        protection_parts.push(serialized);
    }
    for path in &shared.extra_protected {
        protection_parts.push(format!("extra:{}", path.to_string_lossy()));
    }

    let mut configuration_parts: Vec<String> = vec![
        REVISION_SCHEMA.to_string(),
        "configuration".to_string(),
        format!("derive={DERIVE_ALGORITHM_VERSION}"),
        format!("developer={DEVELOPER_ALGORITHM_VERSION}"),
        format!("smart={SMART_ALGORITHM_VERSION}"),
        format!("dupes={DUPLICATE_ALGORITHM_VERSION}"),
        format!("keep_days={}", settings.keep_days),
        format!("large_mb={}", settings.large_file_threshold_mb),
        format!("dupes_mb={}", settings.duplicate_min_size_mb),
        format!("scan_scope={}", settings.scan_scope_json),
        format!("smart_scope={}", settings.smart_scope_json),
        format!("dev_roots={}", settings.dev_roots.join("\u{1f}")),
        format!("app_extra_dirs={}", settings.app_extra_dirs.join("\u{1f}")),
    ];
    for key in ["PATH", "CARGO", "RUSTC", "GIT_EXEC_PATH", "CARGO_BUILD_TARGET_DIR"] {
        let value = std::env::var(key).unwrap_or_default();
        configuration_parts.push(format!("env:{key}={value}"));
    }
    Ok((
        revision_hash(&protection_parts),
        revision_hash(&configuration_parts),
    ))
}

/// Verify only the persisted index rows (small indexed lookups per scope).
fn verify_persisted_inventory_version_for(
    shared: &CleanupShared,
    version: &muxlayer_cleanup::types::InventoryVersion,
) -> bool {
    let path = index_db_path(shared);
    let Ok(conn) = IndexDb::open_reader(&path) else {
        return false;
    };
    verify_inventory_version(&conn, version).unwrap_or(false)
}

fn revisions_match(
    version: &muxlayer_cleanup::types::InventoryVersion,
    revisions: &Result<(u64, u64), AppError>,
) -> bool {
    match revisions {
        Ok((protection_revision, configuration_revision)) => {
            version.protection_revision == *protection_revision
                && version.configuration_revision == *configuration_revision
        }
        Err(_) => false,
    }
}

pub(crate) fn current_protection_revision(shared: &CleanupShared) -> Result<u64, AppError> {
    current_inventory_revisions(shared).map(|(p, _)| p)
}

pub(crate) fn large_configuration_revision(shared: &CleanupShared) -> Result<u64, AppError> {
    let settings = shared.load_settings()?;
    Ok(revision_hash(&[
        REVISION_SCHEMA.to_string(),
        "large".to_string(),
        format!("large_mb={}", settings.large_file_threshold_mb),
        format!("alg={LARGE_ALGORITHM_VERSION}"),
    ]))
}

pub(crate) fn dupes_configuration_revision(shared: &CleanupShared) -> Result<u64, AppError> {
    let settings = shared.load_settings()?;
    Ok(revision_hash(&[
        REVISION_SCHEMA.to_string(),
        "dupes".to_string(),
        format!("dupes_mb={}", settings.duplicate_min_size_mb),
        format!("alg={DUPLICATE_ALGORITHM_VERSION}"),
    ]))
}

pub(crate) fn smart_configuration_revision(shared: &CleanupShared) -> Result<u64, AppError> {
    let settings = shared.load_settings()?;
    let (running, running_known) = super::platform::running_apps();
    let mut running_names: Vec<String> = running
        .iter()
        .map(|a| {
            format!(
                "{}|{}",
                a.bundle_id.as_deref().unwrap_or(""),
                a.path.as_deref().unwrap_or("")
            )
        })
        .collect();
    running_names.sort();
    Ok(revision_hash(&[
        REVISION_SCHEMA.to_string(),
        "smart".to_string(),
        format!("keep_days={}", settings.keep_days),
        format!("smart_scope={}", settings.smart_scope_json),
        format!("alg={SMART_ALGORITHM_VERSION}"),
        format!("apps={}", super::apps_api::apps_signature(shared)),
        format!("running_known={running_known}"),
        format!("running={}", running_names.join("\u{1f}")),
    ]))
}

pub(crate) fn dev_configuration_revision(shared: &CleanupShared) -> Result<u64, AppError> {
    let settings = shared.load_settings()?;
    let mut parts = vec![
        REVISION_SCHEMA.to_string(),
        "developer".to_string(),
        format!("keep_days={}", settings.keep_days),
        format!("dev_roots={}", settings.dev_roots.join("\u{1f}")),
        format!("scan_scope={}", settings.scan_scope_json),
        format!("alg={DEVELOPER_ALGORITHM_VERSION}"),
    ];
    for key in ["PATH", "CARGO", "RUSTC", "GIT_EXEC_PATH", "CARGO_BUILD_TARGET_DIR"] {
        parts.push(format!("env:{key}={}", std::env::var(key).unwrap_or_default()));
    }
    Ok(revision_hash(&parts))
}

/// Verify an inventory version bound to module-specific configuration
/// revisions (Smart / Developer index sources) against the persisted index.
pub(crate) fn verify_inventory_version_for_module(
    shared: &CleanupShared,
    version: &muxlayer_cleanup::types::InventoryVersion,
    protection_revision: u64,
    configuration_revision: u64,
) -> bool {
    if version.protection_revision != protection_revision
        || version.configuration_revision != configuration_revision
    {
        return false;
    }
    verify_persisted_inventory_version_for(shared, version)
}

/// Check the persisted index still matches an exact inventory version and
/// that the protection/configuration revisions captured at derive time still
/// match the current authoritative configuration. Opens a fresh read-only
/// connection so a cached snapshot cannot validate against stale in-memory
/// state after a background index update.
pub(crate) fn verify_inventory_version_for(
    shared: &CleanupShared,
    version: &muxlayer_cleanup::types::InventoryVersion,
) -> bool {
    let revisions = current_inventory_revisions(shared);
    if !revisions_match(version, &revisions) {
        return false;
    }
    verify_persisted_inventory_version_for(shared, version)
}

/// Trigger one controlled runtime recovery of a corrupt rebuildable index.
/// The corrupt database files are moved aside for diagnostics; user settings,
/// history and quarantine live in another database and are untouched.
pub(crate) fn recover_corrupt_index(
    shared: &CleanupShared,
    reason: &str,
) -> Result<(), AppError> {
    {
        let mut state = shared
            .index_recovery
            .lock()
            .map_err(|_| AppError::internal("索引恢复状态不可用"))?;
        if state.recovering {
            return Err(AppError::new(
                "INDEX_RECOVERY_IN_PROGRESS",
                "索引正在恢复，请稍候",
            ));
        }
        state.recovering = true;
        state.reason = Some(reason.chars().take(300).collect());
    }
    let path = index_db_path(shared);
    let result: Result<Option<PathBuf>, AppError> = (|| {
        // Serialize recovery with every writer through the index_db lock
        // BEFORE taking the publication lock. No other ensure_index_db /
        // sync_index call can open or recreate the database while we move it
        // aside and install a fresh connection, and publication operations
        // never wait on a long-running index operation.
        let mut guard = shared
            .index_db
            .lock()
            .map_err(|_| AppError::internal("索引状态不可用"))?;
        *guard = None;
        {
            let publication = shared.publication_guard();
            if let Ok(mut watchers) = shared.index_watchers.lock() {
                watchers.clear();
            }
            shared.clear_scan_snapshot();
            // Invalidate all business caches immediately; the index is gone.
            shared.bump_generation_locked();
            drop(publication);
        }
        let quarantined = muxlayer_index::db::quarantine_database_files(&path, "corrupt")
            .map_err(|e| AppError::internal(format!("无法隔离损坏索引：{e}")))?;
        let (db, reopened_recovered) = open_or_recover(&path)
            .map_err(|e| AppError::internal(format!("无法重新打开扫描索引：{e}")))?;
        if reopened_recovered {
            eprintln!("[cleanup] corrupt index database moved aside during reopen");
        }
        *guard = Some(db);
        Ok(quarantined)
    })();
    let now = now_ms();
    let mut state = shared
        .index_recovery
        .lock()
        .map_err(|_| AppError::internal("索引恢复状态不可用"))?;
    state.recovering = false;
    match &result {
        Ok(quarantined) => {
            state.last_at_ms = Some(now);
            state.recovery_count = state.recovery_count.saturating_add(1);
            if let Some(q) = quarantined {
                state.quarantined_path = Some(q.to_string_lossy().into_owned());
            }
        }
        Err(e) => {
            state.reason = Some(format!(
                "{}: recovery_failed: {}",
                state.reason.clone().unwrap_or_default(),
                e.message
            ));
        }
    }
    let evidence_path = shared
        .app_data_dir
        .join("cleanup")
        .join("index-recovery.json");
    if let Ok(json) = serde_json::to_string_pretty(&*state) {
        if let Some(parent) = evidence_path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(&evidence_path, json);
    }
    drop(state);
    result.map(|_| ())
}

fn map_index_query_error(shared: &CleanupShared, err: AppError) -> AppError {
    if muxlayer_index::db::is_corruption_text(&err.message) {
        match recover_corrupt_index(shared, &err.message) {
            Ok(()) => AppError::new(
                "INDEX_RECOVERED",
                "扫描索引文件损坏，已隔离并重建索引；请重新扫描",
            ),
            Err(e) => e,
        }
    } else {
        err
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

fn is_self_index_path(shared: &CleanupShared, path: &std::path::Path) -> bool {
    path == shared.app_data_dir
        || path.starts_with(&shared.app_data_dir)
        || path == shared.quarantine_root
        || path.starts_with(&shared.quarantine_root)
}

fn sync_exclude_paths(shared: &CleanupShared, resolved: &ResolvedScope) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = vec![
        shared.app_data_dir.clone(),
        shared.quarantine_root.clone(),
        index_db_path(shared),
    ];
    for ex in &resolved.exclusions {
        let p = PathBuf::from(ex);
        if !out.contains(&p) {
            out.push(p);
        }
    }
    out
}

fn coverage_context_for(resolved: &ResolvedScope) -> CoverageContext {
    CoverageContext {
        scope_kind: scope_api::kind_key(resolved.kind).to_string(),
        roots_display: resolved.roots_display.clone(),
        volume_ids: resolved.volume_ids.clone(),
        exclusions: resolved.exclusions.clone(),
    }
}

#[derive(Debug, Clone, Copy, Default)]
struct WatcherState {
    /// Watcher was already armed from an earlier sync in this process: event
    /// continuity holds without a fresh resume.
    already_armed: bool,
    /// Newly created watcher resumed from a persisted cursor (platform must
    /// guarantee the cursor semantics; non-persistent sources return false).
    resumed: bool,
    /// Platform can prove event continuity for this watcher while running
    /// (Windows requires USN Journal access; without it a full recalibration
    /// is forced on every sync).
    continuous_guaranteed: bool,
}

#[cfg(target_os = "macos")]
fn platform_journal_kind() -> &'static str {
    "fsevents"
}

#[cfg(target_os = "windows")]
fn platform_journal_kind() -> &'static str {
    "usn"
}

#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn platform_journal_kind() -> &'static str {
    "none"
}

fn ensure_watcher(
    shared: &CleanupShared,
    spec: &ScopeSpec,
    exclude_paths: Vec<PathBuf>,
    coverage_context: CoverageContext,
) -> Result<WatcherState, AppError> {
    {
        let mut watchers = shared
            .index_watchers
            .lock()
            .map_err(|_| AppError::internal("索引监听状态不可用"))?;
        if let Some(existing) = watchers
            .iter_mut()
            .find(|w| w.scope_fingerprint == spec.scope_fingerprint)
        {
            existing.exclude_paths = exclude_paths.clone();
            existing.coverage_context = coverage_context.clone();
            if existing.watch_available {
                return Ok(WatcherState {
                    already_armed: true,
                    resumed: true,
                    continuous_guaranteed: existing.continuity_guaranteed(),
                });
            }
            // Failed watcher is retried on the next sync instead of staying
            // permanently unavailable after a transient arm failure.
            watchers.retain(|w| w.scope_fingerprint != spec.scope_fingerprint);
        }
    }
    let kind = platform_journal_kind();
    let since = {
        let guard = shared
            .index_db
            .lock()
            .map_err(|_| AppError::internal("索引状态不可用"))?;
        guard.as_ref().and_then(|db| {
            load_cursor(&db.conn, &spec.scope_fingerprint)
                .ok()
                .flatten()
                .filter(|c| c.journal_kind == kind && c.cursor > 0)
                .map(|c| c.cursor as u64)
        })
    };
    let queue = muxlayer_index::watcher::EventQueue::new(
        512,
        Duration::from_millis(300),
        Duration::from_secs(2),
        true,
    );
    #[cfg(target_os = "macos")]
    {
        match muxlayer_index::watcher::FsEventsWatcher::start(spec.root.clone(), since, 0.1) {
            Ok(fse) => {
                let resumed = since.is_some();
                let mut watchers = shared
                    .index_watchers
                    .lock()
                    .map_err(|_| AppError::internal("索引监听状态不可用"))?;
                watchers.push(RootWatcher {
                    root: spec.root.clone(),
                    scope_fingerprint: spec.scope_fingerprint.clone(),
                    queue,
                    exclude_paths,
                    coverage_context,
                    watch_available: true,
                    watch_error: None,
                    fse: Some(fse),
                });
                Ok(WatcherState {
                    already_armed: false,
                    resumed,
                    continuous_guaranteed: true,
                })
            }
            Err(msg) => {
                let mut watchers = shared
                    .index_watchers
                    .lock()
                    .map_err(|_| AppError::internal("索引监听状态不可用"))?;
                watchers.push(RootWatcher {
                    root: spec.root.clone(),
                    scope_fingerprint: spec.scope_fingerprint.clone(),
                    queue,
                    exclude_paths,
                    coverage_context,
                    watch_available: false,
                    watch_error: Some(msg.clone()),
                    fse: None,
                });
                Err(AppError::internal(format!("无法建立文件系统监听：{msg}")))
            }
        }
    }
    #[cfg(target_os = "windows")]
    {
        match muxlayer_index::watcher::WindowsChangeWatcher::start(spec.root.clone(), since, 0.1) {
            Ok(win) => {
                let resumed = win.resumed_from_cursor();
                let mut watchers = shared
                    .index_watchers
                    .lock()
                    .map_err(|_| AppError::internal("索引监听状态不可用"))?;
                watchers.push(RootWatcher {
                    root: spec.root.clone(),
                    scope_fingerprint: spec.scope_fingerprint.clone(),
                    queue,
                    exclude_paths,
                    coverage_context,
                    watch_available: true,
                    watch_error: None,
                    win: Some(win),
                });
                Ok(WatcherState {
                    already_armed: false,
                    resumed,
                    continuous_guaranteed: true,
                })
            }
            Err(msg) => {
                let mut watchers = shared
                    .index_watchers
                    .lock()
                    .map_err(|_| AppError::internal("索引监听状态不可用"))?;
                watchers.push(RootWatcher {
                    root: spec.root.clone(),
                    scope_fingerprint: spec.scope_fingerprint.clone(),
                    queue,
                    exclude_paths,
                    coverage_context,
                    watch_available: false,
                    watch_error: Some(msg.clone()),
                    win: None,
                });
                Err(AppError::internal(format!("无法建立文件系统监听：{msg}")))
            }
        }
    }
    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    {
        let msg = "当前平台不支持文件系统事件监听".to_string();
        let mut watchers = shared
            .index_watchers
            .lock()
            .map_err(|_| AppError::internal("索引监听状态不可用"))?;
        watchers.push(RootWatcher {
            root: spec.root.clone(),
            scope_fingerprint: spec.scope_fingerprint.clone(),
            queue,
            exclude_paths,
            coverage_context,
            watch_available: false,
            watch_error: Some(msg.clone()),
        });
        Err(AppError::internal(msg))
    }
}

fn path_is_excluded(shared: &CleanupShared, exclude_paths: &[PathBuf], path: &std::path::Path) -> bool {
    is_self_index_path(shared, path)
        || exclude_paths
            .iter()
            .any(|ex| path == ex.as_path() || path.starts_with(ex))
}

#[derive(Debug, Clone, Default)]
pub(crate) struct DirtyBatchStats {
    pub received: u64,
    pub merged: u64,
    pub coalesced: u64,
    pub ignored_internal: u64,
    pub ignored_excluded: u64,
}

fn merge_dirty_stats(info: &mut IndexSyncInfo, stats: DirtyBatchStats) {
    info.events_received = info.events_received.saturating_add(stats.received);
    info.events_merged = info.events_merged.saturating_add(stats.merged);
    info.events_coalesced = info.events_coalesced.saturating_add(stats.coalesced);
    info.events_ignored_internal = info
        .events_ignored_internal
        .saturating_add(stats.ignored_internal);
    info.events_ignored_excluded = info
        .events_ignored_excluded
        .saturating_add(stats.ignored_excluded);
}

fn dirty_from_batch(
    shared: &CleanupShared,
    batch: &muxlayer_index::watcher::EventBatch,
    exclude_paths: &[PathBuf],
) -> (Vec<DirtyDir>, DirtyBatchStats) {
    let mut out = Vec::with_capacity(batch.events.len());
    let mut stats = DirtyBatchStats {
        received: batch.events_received,
        merged: batch.events_merged,
        coalesced: batch.events_coalesced,
        ..Default::default()
    };
    for e in &batch.events {
        // The queue has already folded entry events into a direct-children
        // refresh of the parent directory and preserved explicit subtree
        // requests. Keep that intent instead of re-deriving recursion from a
        // boolean "is directory" flag (R9-086..R9-089).
        let (path, intent) = match e.refresh_intent {
            RefreshIntent::RefreshEntry => {
                let parent = e
                    .path
                    .parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| e.path.clone());
                (parent, RefreshIntent::RefreshDirectChildren)
            }
            other => (e.path.clone(), other),
        };
        if is_self_index_path(shared, &path) {
            stats.ignored_internal += 1;
            continue;
        }
        if exclude_paths
            .iter()
            .any(|ex| path == ex.as_path() || path.starts_with(ex))
        {
            stats.ignored_excluded += 1;
            continue;
        }
        out.push(DirtyDir::with_intent(path, "watcher", intent));
    }
    (out, stats)
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn run_index_sync(
    shared: &CleanupShared,
    spec: &ScopeSpec,
    mut dirty: Vec<DirtyDir>,
    events_lost: bool,
    full_rebuild: bool,
    cursor_event_id: Option<i64>,
    exclude_paths: &[PathBuf],
    coverage_context: &CoverageContext,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
    observer: Option<&(dyn Fn(ProvisionalPreview) + Sync)>,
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
            journal_kind: platform_journal_kind().to_string(),
            journal_id: volume_id,
            cursor: id,
            valid_from: 0,
        }
    });
    dirty.retain(|d| !path_is_excluded(shared, exclude_paths, &d.path));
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
        exclude_paths: exclude_paths.to_vec(),
        coverage_context: coverage_context.clone(),
    };
    let mut guard = shared
        .index_db
        .lock()
        .map_err(|_| AppError::internal("索引状态不可用"))?;
    let db = guard
        .as_mut()
        .ok_or_else(|| AppError::internal("索引数据库不可用"))?;
    let outcome = match sync_scope_with_observer(db, &req, cancel, observer) {
        Ok(v) => v,
        Err(e) => {
            let msg = e.to_string();
            let corrupt = muxlayer_index::db::is_corruption_text(&msg);
            drop(guard);
            if corrupt {
                return match recover_corrupt_index(shared, &msg) {
                    Ok(()) => Err(AppError::new(
                        "INDEX_RECOVERED",
                        "扫描索引文件损坏，已隔离并重建索引；请重新扫描",
                    )),
                    Err(recovery_err) => Err(recovery_err),
                };
            }
            return Err(AppError::internal(format!("索引同步失败：{msg}")));
        }
    };
    Ok(outcome)
}

fn scope_exists(shared: &CleanupShared, scope: &str) -> bool {
    let Ok(guard) = shared.index_db.lock() else {
        return false;
    };
    guard
        .as_ref()
        .map(|db| {
            query::load_scope(&db.conn, scope)
                .ok()
                .flatten()
                .map(|s| s.active_generation > 0)
                .unwrap_or(false)
        })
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
    /// True when no watcher could be armed for at least one root; the index
    /// was recalibrated from a full walk and cannot be trusted as "no change"
    /// on the next sync either (R9-044).
    #[serde(default)]
    pub watcher_unavailable: bool,
    #[serde(default)]
    pub watcher_error: Option<String>,
    /// Real persisted coverage records for the built roots (R9-040).
    #[serde(default)]
    pub coverage: Vec<serde_json::Value>,
    /// True when the index content changed (full build or non-empty diff).
    #[serde(default)]
    pub changed: bool,
    #[serde(default)]
    pub entries_changed: u64,
    #[serde(default)]
    pub unreadable_dirs: u64,
    #[serde(default)]
    pub elapsed_ms: u64,
    #[serde(default)]
    pub walk: Option<WalkSummary>,
    #[serde(default)]
    pub events_received: u64,
    #[serde(default)]
    pub events_merged: u64,
    #[serde(default)]
    pub events_coalesced: u64,
    #[serde(default)]
    pub events_ignored_internal: u64,
    #[serde(default)]
    pub events_ignored_excluded: u64,
    #[serde(default)]
    pub directories_refreshed: u64,
    #[serde(default)]
    pub subtrees_refreshed: u64,
    #[serde(default)]
    pub entries_refreshed: u64,
    #[serde(default)]
    pub scope_reconciliations: u64,
    #[serde(default)]
    pub full_rebuilds: u64,
    #[serde(default)]
    pub fallback_reasons: Vec<String>,
    #[serde(default)]
    pub accounting_mode: Option<String>,
    #[serde(default)]
    pub changes: ChangeSet,
}

fn merge_changes(target: &mut ChangeSet, other: &ChangeSet) {
    target.merge_bounded(other, 8192);
}

fn merge_walk(target: &mut WalkSummary, other: &WalkSummary) {
    target.dirs_enumerated = target.dirs_enumerated.saturating_add(other.dirs_enumerated);
    target.entries = target.entries.saturating_add(other.entries);
    target.files = target.files.saturating_add(other.files);
    target.dirs = target.dirs.saturating_add(other.dirs);
    target.symlinks = target.symlinks.saturating_add(other.symlinks);
    target.other = target.other.saturating_add(other.other);
    target.errors = target.errors.saturating_add(other.errors);
    target.bulk_calls = target.bulk_calls.saturating_add(other.bulk_calls);
    target.metadata_calls = target.metadata_calls.saturating_add(other.metadata_calls);
    target.metadata_backfills = target.metadata_backfills.saturating_add(other.metadata_backfills);
    target.bulk_fallback_dirs = target.bulk_fallback_dirs.saturating_add(other.bulk_fallback_dirs);
    target.duplicate_dirs_skipped = target
        .duplicate_dirs_skipped
        .saturating_add(other.duplicate_dirs_skipped);
    target.used_bulk |= other.used_bulk;
    target.clone_attrs |= other.clone_attrs;
}

fn merge_accounting(target: &mut AccountingSummary, other: &AccountingSummary) {
    target.logical_bytes = target.logical_bytes.saturating_add(other.logical_bytes);
    target.attributed_bytes = target.attributed_bytes.saturating_add(other.attributed_bytes);
    target.allocated_bytes = target.allocated_bytes.saturating_add(other.allocated_bytes);
    target.shared_bytes = target.shared_bytes.saturating_add(other.shared_bytes);
    target.unknown_bytes = target.unknown_bytes.saturating_add(other.unknown_bytes);
    target.eligible_bytes = target.eligible_bytes.saturating_add(other.eligible_bytes);
    target.recommended_bytes = target.recommended_bytes.saturating_add(other.recommended_bytes);
    target.selected_bytes = target.selected_bytes.saturating_add(other.selected_bytes);
    target.estimated_physical_releasable_bytes = target
        .estimated_physical_releasable_bytes
        .saturating_add(other.estimated_physical_releasable_bytes);
    target.quarantined_bytes = target.quarantined_bytes.saturating_add(other.quarantined_bytes);
    target.purged_bytes = target.purged_bytes.saturating_add(other.purged_bytes);
    if target.accounting_version == 0 {
        target.accounting_version = other.accounting_version;
    }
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

/// Drop roots that are contained in another root of the same resolved scope
/// so overlapping user roots never produce double-counted index scopes.
fn outermost_roots(roots: &[String]) -> Vec<String> {
    let mut sorted: Vec<String> = roots.to_vec();
    sorted.sort_by_key(|r| Path::new(r).components().count());
    let mut out: Vec<String> = Vec::new();
    for r in sorted {
        let p = Path::new(&r);
        if out.iter().any(|keep| p == Path::new(keep) || p.starts_with(keep)) {
            continue;
        }
        out.push(r);
    }
    out
}

/// Sync the persistent index for every root in a resolved scope.
pub fn sync_index_for_scope(
    shared: &CleanupShared,
    resolved: &ResolvedScope,
    force_full: bool,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
) -> Result<IndexSyncInfo, AppError> {
    sync_index_for_scope_with_preview(shared, resolved, force_full, cancel, None)
}

/// Like [`sync_index_for_scope`], forwarding bounded provisional previews
/// emitted by full index builds to `observer` (R9 Batch A Final v2 / A3.1).
pub fn sync_index_for_scope_with_preview(
    shared: &CleanupShared,
    resolved: &ResolvedScope,
    force_full: bool,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
    observer: Option<&(dyn Fn(ProvisionalPreview) + Sync)>,
) -> Result<IndexSyncInfo, AppError> {
    ensure_index_db(shared)?;
    let started = std::time::Instant::now();
    let mut info = IndexSyncInfo {
        accounting: AccountingSummary {
            confidence: "observed".to_string(),
            ..Default::default()
        },
        ..Default::default()
    };
    let exclude_paths = sync_exclude_paths(shared, resolved);
    let coverage_context = coverage_context_for(resolved);
    let roots = outermost_roots(&resolved.roots);
    for root in &roots {
        let spec = scope_spec_for(resolved, root);
        // R9-044: an unavailable watcher means "no change" cannot be proven.
        // Recalibrate with a full walk and record that fact in the status.
        let watch_state = match ensure_watcher(
            shared,
            &spec,
            exclude_paths.clone(),
            coverage_context.clone(),
        ) {
            Ok(state) => Some(state),
            Err(e) => {
                eprintln!("[cleanup] watcher unavailable for {root}: {}", e.message);
                info.watcher_unavailable = true;
                info.watcher_error = Some(e.message);
                None
            }
        };
        let watch_ok = watch_state.is_some();
        let existed = scope_exists(shared, &spec.scope_fingerprint);
        // A newly armed watcher for an existing index must prove it resumed
        // from a durable cursor (with no unread change gap); otherwise the
        // previous generation cannot be trusted as "no change".
        let continuous_since_build = watch_state
            .map(|st| st.continuous_guaranteed && (st.already_armed || st.resumed))
            .unwrap_or(false);
        let must_recalibrate = existed && (!watch_ok || !continuous_since_build);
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
        let mut did_full = false;
        let outcome = if !existed || force_full || must_recalibrate {
            did_full = true;
            // Initial/full build, then apply any events that arrived during
            // the scan (closing the listen/enumerate race) when the watcher
            // is actually armed.
            let full = run_index_sync(
                shared,
                &spec,
                Vec::new(),
                false,
                true,
                None,
                &exclude_paths,
                &coverage_context,
                cancel,
                observer,
            )?;
            let full_walk = full
                .full
                .as_ref()
                .map(|f| f.walk.clone());
            let post = if watch_ok {
                let mut watchers = shared.index_watchers.lock().ok();
                watchers
                    .as_mut()
                    .and_then(|w| {
                        w.iter_mut()
                            .find(|w| w.scope_fingerprint == spec.scope_fingerprint)
                            .and_then(|w| w.take_dirty(false))
                    })
                    .map(|batch| {
                        let (dirty, stats) = dirty_from_batch(shared, &batch, &exclude_paths);
                        (dirty, batch, stats)
                    })
            } else {
                None
            };
            match post {
                Some((dirty, batch, stats)) if !dirty.is_empty() || batch.lost_continuity => {
                    merge_dirty_stats(&mut info, stats);
                    let latest = batch.cursor.max(baseline);
                    let cursor_update = if latest > 0 { Some(latest) } else { None };
                    let mut inc = run_index_sync(
                        shared,
                        &spec,
                        dirty,
                        batch.lost_continuity,
                        batch.lost_continuity,
                        cursor_update,
                        &exclude_paths,
                        &coverage_context,
                        cancel,
                        observer,
                    )?;
                    if !batch.lost_continuity {
                        // Keep the full-build walk statistics for metrics even
                        // though the last generation was incremental.
                        if let Some(w) = full_walk.clone() {
                            inc.walk = Some(w);
                        }
                        let _ = &full;
                    }
                    inc
                }
                _ => {
                    let cursor = if baseline > 0 { Some(baseline) } else { None };
                    if cursor.is_some() {
                        let mut inc = run_index_sync(
                            shared,
                            &spec,
                            Vec::new(),
                            false,
                            false,
                            cursor,
                            &exclude_paths,
                            &coverage_context,
                            cancel,
                            observer,
                        )?;
                        if let Some(w) = full_walk.clone() {
                            inc.walk = Some(w);
                        }
                        inc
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
                    .map(|batch| {
                        let (dirty, stats) = dirty_from_batch(shared, &batch, &exclude_paths);
                        (dirty, batch, stats)
                    })
            };
            match pending {
                Some((dirty, batch, stats)) => {
                    merge_dirty_stats(&mut info, stats);
                    let value = batch.cursor.max(baseline);
                    let cursor = if value > 0 { Some(value) } else { None };
                    run_index_sync(
                        shared,
                        &spec,
                        dirty,
                        batch.lost_continuity,
                        batch.lost_continuity,
                        cursor,
                        &exclude_paths,
                        &coverage_context,
                        cancel,
                        observer,
                    )?
                }
                None => {
                    let cursor = if baseline > 0 { Some(baseline) } else { None };
                    run_index_sync(
                        shared,
                        &spec,
                        Vec::new(),
                        false,
                        false,
                        cursor,
                        &exclude_paths,
                        &coverage_context,
                        cancel,
                        observer,
                    )?
                }
            }
        };
        // Remove stale index scopes for the same root (e.g. scope settings or
        // exclusions changed the fingerprint) so summaries never double count
        // and retired watchers do not keep emitting events.
        prune_stale_scopes(shared, &spec, &roots);
        info.mode = Some(if did_full {
            "full".to_string()
        } else {
            outcome.mode.clone()
        });
        info.generation = Some(outcome.generation);
        info.fell_back_to_full = outcome.fell_back_to_full;
        info.fallback_reason = outcome.fallback_reason.clone();
        if let Some(report) = outcome.incremental.as_ref() {
            let n = report
                .entries_added
                .saturating_add(report.entries_updated)
                .saturating_add(report.entries_removed);
            info.entries_changed = info.entries_changed.saturating_add(n);
            info.unreadable_dirs = info.unreadable_dirs.saturating_add(report.unreadable_dirs);
            info.directories_refreshed = info
                .directories_refreshed
                .saturating_add(report.dirs_refreshed);
            info.subtrees_refreshed = info
                .subtrees_refreshed
                .saturating_add(report.subtree_refreshes);
            info.entries_refreshed = info
                .entries_refreshed
                .saturating_add(report.entries_observed);
            info.scope_reconciliations = info
                .scope_reconciliations
                .saturating_add(report.scope_reconciliations);
            if !report.accounting_mode.is_empty() {
                info.accounting_mode = Some(report.accounting_mode.clone());
            }
            merge_changes(&mut info.changes, &report.changes);
            if n > 0 || report.unreadable_dirs > 0 || report.requires_full_rescan {
                info.changed = true;
            }
        }
        if did_full {
            info.changed = true;
            info.changes.truncated = true;
            info.full_rebuilds = info.full_rebuilds.saturating_add(1);
        }
        if outcome.fell_back_to_full {
            info.changes.truncated = true;
            info.full_rebuilds = info.full_rebuilds.saturating_add(1);
            if let Some(reason) = outcome.fallback_reason.clone() {
                info.fallback_reasons.push(reason);
            }
        }
        if let Some(cov) = outcome.coverage.as_ref() {
            if let Ok(v) = serde_json::to_value(cov) {
                info.coverage.push(v);
            }
        }
        if let Some(full) = outcome.full.as_ref() {
            let mut walk = info.walk.clone().unwrap_or_default();
            merge_walk(&mut walk, &full.walk);
            info.walk = Some(walk);
        }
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
    info.elapsed_ms = started.elapsed().as_millis() as u64;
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
                status.elapsed_ms = now_ms().saturating_sub(status.started_at_ms);
            }
        }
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
        s.cancel_requested = false;
        // Provisional data belongs to the running scan only; clearing it on
        // completion ensures a finished/failed status can never be mistaken
        // for live preview data or used for selection.
        s.provisional = None;
    });
}

/// True when every module cache already holds a current, non-stale result for
/// this scope at the current generation, so a no-change index sync can skip
/// re-running the derived jobs entirely.
fn module_cache_reusable(
    shared: &CleanupShared,
    resolved: &ResolvedScope,
    manager: &CleanupManager,
) -> bool {
    let fp = &resolved.fingerprint;
    let gen = shared.generation();
    let gcd = gen;
    let (prot, large_rev, dupes_rev, smart_rev, dev_rev) = match (
        current_protection_revision(shared),
        large_configuration_revision(shared),
        dupes_configuration_revision(shared),
        smart_configuration_revision(shared),
        dev_configuration_revision(shared),
    ) {
        (Ok(p), Ok(l), Ok(d), Ok(s), Ok(v)) => (p, l, d, s, v),
        _ => return false,
    };
    let disk_ok = shared
        .disk
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .map(|c| {
            let job = c.slot.view_snapshot();
            let scope_ok = c
                .scope
                .lock()
                .ok()
                .and_then(|s| s.clone())
                .map(|s| &s.fingerprint == fp)
                .unwrap_or(false);
            let result_ok = c.slot.result.lock().ok().map(|r| r.is_some()).unwrap_or(false);
            job.state == "completed" && job.generation == gen && scope_ok && result_ok
        })
        .unwrap_or(false);
    let large_ok = shared
        .large
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .map(|c| {
            let job = c.slot.view_snapshot();
            let scope_ok = c
                .scope
                .lock()
                .ok()
                .and_then(|s| s.clone())
                .map(|s| &s.fingerprint == fp)
                .unwrap_or(false);
            let result_ok = c
                .slot
                .result
                .lock()
                .ok()
                .and_then(|r| r.clone())
                .map(|r| {
                    r.generation == gcd
                        && r.protection_revision == prot
                        && r.configuration_revision == large_rev
                })
                .unwrap_or(false);
            job.state == "completed" && scope_ok && result_ok
        })
        .unwrap_or(false);
    let dupes_ok = shared
        .dupes
        .lock()
        .ok()
        .and_then(|g| g.clone())
        .map(|c| {
            let job = c.slot.view_snapshot();
            let scope_ok = c
                .scope
                .lock()
                .ok()
                .and_then(|s| s.clone())
                .map(|s| &s.fingerprint == fp)
                .unwrap_or(false);
            let result_ok = c
                .slot
                .result
                .lock()
                .ok()
                .and_then(|r| r.clone())
                .map(|r| {
                    r.generation == gcd
                        && r.protection_revision == prot
                        && r.configuration_revision == dupes_rev
                })
                .unwrap_or(false);
            job.state == "completed" && scope_ok && result_ok
        })
        .unwrap_or(false);
    let smart_ok = shared
        .smart
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|c| {
            let job = c.slot.view_snapshot();
            let cached = c
                .slot
                .result
                .lock()
                .ok()
                .and_then(|r| {
                    r.as_ref()
                        .map(|r| (r.generation, r.protection_revision, r.configuration_revision))
                });
            let scope_ok = c
                .scope_fingerprint
                .lock()
                .ok()
                .map(|s| s.as_deref() == Some(fp.as_str()))
                .unwrap_or(false);
            job.state == "completed"
                && cached == Some((gcd, prot, smart_rev))
                && scope_ok
        }))
        .unwrap_or(false);
    // dev cache must match both the current generation and resolved roots.
    disk_ok
        && large_ok
        && dupes_ok
        && smart_ok
        && manager.dev_cache_matches_scope(resolved, prot, dev_rev)
}

const ALL_MODULES: [&str; 5] = ["disk", "large", "dupes", "dev", "smart"];

struct ModuleRuntime {
    name: &'static str,
    started: bool,
    terminal: bool,
    failed: bool,
    started_at: Option<std::time::Instant>,
}

impl ModuleRuntime {
    fn new(name: &'static str) -> Self {
        Self {
            name,
            started: false,
            terminal: false,
            failed: false,
            started_at: None,
        }
    }
}

fn module_job_state(shared: &CleanupShared, manager: &CleanupManager, name: &str) -> String {
    match name {
        "disk" => super::diskj::disk_state(shared)
            .map(|v| v.job.state)
            .unwrap_or_else(|_| "failed".to_string()),
        "large" => super::largej::large_status(shared)
            .map(|v| v.state)
            .unwrap_or_else(|_| "failed".to_string()),
        "dupes" => super::dupesj::dupes_status(shared)
            .map(|v| v.state)
            .unwrap_or_else(|_| "failed".to_string()),
        "smart" => super::smart_api::smart_status(shared)
            .map(|v| v.state)
            .unwrap_or_else(|_| "failed".to_string()),
        "dev" => manager
            .scan_status()
            .ok()
            .flatten()
            .map(|s| match s.state {
                muxlayer_cleanup::types::ScanState::Running => "running".to_string(),
                muxlayer_cleanup::types::ScanState::Completed => "completed".to_string(),
                muxlayer_cleanup::types::ScanState::Cancelled => "cancelled".to_string(),
                muxlayer_cleanup::types::ScanState::Failed => "failed".to_string(),
            })
            .unwrap_or_else(|| "failed".to_string()),
        _ => "failed".to_string(),
    }
}

fn start_module(
    shared: &CleanupShared,
    manager: &Arc<CleanupManager>,
    job_id: &str,
    name: &str,
    scope_json: &str,
    resolved: &ResolvedScope,
    changes: Option<&ChangeSet>,
) -> Result<(), AppError> {
    set_module(shared, job_id, name, "running", None);
    let res: Result<(), AppError> = match name {
        "disk" => super::diskj::start_disk_scan(manager, None, Some(scope_json.to_string())).map(|_| ()),
        "large" => super::largej::start_large_scan_from_inventory_with_changes(
            manager,
            None,
            Some(scope_json.to_string()),
            changes.cloned(),
        )
        .map(|_| ()),
        "dupes" => super::dupesj::start_dupes_scan_from_inventory(
            manager,
            None,
            Some(scope_json.to_string()),
        )
        .map(|_| ()),
        "dev" => manager
            .start_scan_with_resolved_and_changes(Some(resolved), changes)
            .map(|_| ()),
        "smart" => super::smart_api::start_smart_scan_scoped(manager, Some(resolved.clone())).map(|_| ()),
        _ => Err(AppError::internal("未知扫描模块")),
    };
    res
}

fn cancel_module(shared: &CleanupShared, manager: &CleanupManager, name: &str) {
    match name {
        "disk" => {
            let _ = super::diskj::cancel_disk_scan(shared);
        }
        "large" => {
            let _ = super::largej::cancel_large_scan(shared);
        }
        "dupes" => {
            let _ = super::dupesj::cancel_dupes_scan(shared);
        }
        "smart" => {
            let _ = super::smart_api::cancel_smart_scan(shared);
        }
        "dev" => {
            let _ = manager.cancel_scan(None);
        }
        _ => {}
    }
}

/// Derive disk tree + shared snapshot from the published index generation and
/// install them; no filesystem traversal (Batch A.1.1 single-pass).
fn derive_inventory_views(
    shared: &CleanupShared,
    resolved: &ResolvedScope,
    sync_info: &IndexSyncInfo,
    generation: u64,
    min_floor_override: Option<u64>,
    cancel: &(dyn Fn() -> bool + Sync),
) -> Result<DerivedViews, AppError> {
    let path = index_db_path(shared);
    let conn = IndexDb::open_reader(&path)
        .map_err(|e| AppError::internal(format!("无法读取共享清单索引：{e}")))?;
    let scopes: Vec<DeriveScope> = if sync_info.scopes.is_empty() {
        resolved
            .roots
            .iter()
            .map(|r| DeriveScope {
                scope_fingerprint: scope_spec_for(resolved, r).scope_fingerprint,
                root: r.clone(),
            })
            .collect()
    } else {
        sync_info
            .scopes
            .iter()
            .map(|s| DeriveScope {
                scope_fingerprint: s.scope_fingerprint.clone(),
                root: s.root_path.clone(),
            })
            .collect()
    };
    let settings = shared.load_settings()?;
    let (protection_revision, configuration_revision) = current_inventory_revisions(shared)?;
    let large_bytes = u64::from(settings.large_file_threshold_mb).saturating_mul(1024 * 1024);
    let dupes_bytes = u64::from(settings.duplicate_min_size_mb).saturating_mul(1024 * 1024);
    let mut floor = large_bytes
        .min(dupes_bytes)
        .min(muxlayer_cleanup::snapshot::SNAPSHOT_MIN_RECORD_BYTES);
    if let Some(override_bytes) = min_floor_override {
        floor = floor.min(override_bytes);
    }
    let mut permission_denied = 0u64;
    let mut partial_reason: Option<String> = None;
    for cov in &sync_info.coverage {
        permission_denied = permission_denied
            .saturating_add(cov.get("permissionDenied").and_then(|v| v.as_u64()).unwrap_or(0));
        let partial = cov
            .get("coverageState")
            .and_then(|v| v.as_str())
            .map(|s| s != "complete")
            .unwrap_or(false);
        if partial && partial_reason.is_none() {
            partial_reason = cov
                .get("partialReasons")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
                .or_else(|| Some("coverage_partial".to_string()));
        }
    }
    if permission_denied == 0 && partial_reason.is_none() && sync_info.unreadable_dirs > 0 {
        partial_reason = Some("incremental_unreadable_dirs".to_string());
    }
    let coverage_partial = sync_info.watcher_unavailable
        || partial_reason.is_some()
        || sync_info
            .coverage
            .iter()
            .any(|c| c.get("coverageState").and_then(|v| v.as_str()).map(|s| s != "complete").unwrap_or(false));
    let now = now_ms();
    let opts = DeriveOptions {
        scope_fingerprint: resolved.fingerprint.clone(),
        scope_kind: scope_api::kind_key(resolved.kind).to_string(),
        scope_label_key: resolved.label_key.clone(),
        roots: resolved.roots.clone(),
        roots_display: resolved.roots_display.clone(),
        volume_ids: resolved.volume_ids.clone(),
        exclusions: resolved.exclusions.clone(),
        home: Some(shared.home.clone()),
        generation,
        snapshot_min_bytes: floor,
        record_limit: muxlayer_cleanup::snapshot::SNAPSHOT_MAX_RECORDED_FILES,
        snapshot_id: format!("idx-{}", now),
        now_ms: now,
        coverage_partial,
        permission_denied,
        partial_reason,
        protection_revision,
        configuration_revision,
    };
    derive_views(&conn, &scopes, &opts, Some(cancel))
        .map_err(|e| AppError::internal(format!("无法从共享清单派生结果：{e}")))
}

fn size_reaches_threshold(size: u64, threshold: u64) -> bool {
    if threshold == 0 {
        size > 0
    } else {
        size >= threshold
    }
}

/// True when any changed entry could change the large-file result.
fn path_related(a: &Path, b: &Path) -> bool {
    a == b || a.starts_with(b) || b.starts_with(a)
}

fn changes_affect_large(changes: &ChangeSet, threshold: u64) -> bool {
    if changes.truncated {
        return true;
    }
    if changes.invalidated_subtree_unknown_size
        || size_reaches_threshold(changes.invalidated_subtree_max_file_bytes, threshold)
    {
        return true;
    }
    let entries = changes
        .added_entries
        .iter()
        .chain(changes.removed_entries.iter())
        .chain(changes.updated_entries.iter());
    for entry in entries {
        if entry.kind != "file" {
            if entry.kind == "dir" {
                if matches!(entry.change.as_str(), "added" | "updated") {
                    continue;
                }
                // A deleted directory is covered by invalidated_subtree_*
                // facts above; a removed entry without subtree invalidation
                // means the directory was moved/renamed, changing paths.
                let p = PathBuf::from(&entry.path);
                let covered = changes
                    .invalidated_subtrees
                    .iter()
                    .any(|s| path_related(&p, s));
                if covered {
                    continue;
                }
                return true;
            }
            // Symlink/other entry changes are rare; stay conservative.
            return true;
        }
        if entry
            .old_size
            .map(|s| size_reaches_threshold(s, threshold))
            .unwrap_or(false)
            || entry
                .new_size
                .map(|s| size_reaches_threshold(s, threshold))
                .unwrap_or(false)
        {
            return true;
        }
        // Unknown size facts are treated conservatively.
        if (entry.change == "removed" && entry.old_size.is_none())
            || (entry.change == "added" && entry.new_size.is_none())
        {
            return true;
        }
    }
    false
}

/// True when any changed entry could change duplicate groups.
fn changes_affect_dupes(changes: &ChangeSet, threshold: u64) -> bool {
    changes_affect_large(changes, threshold)
}

/// True when any changed path lies under a directory the smart rules inspect.
fn changes_affect_smart(shared: &CleanupShared, changes: &ChangeSet) -> bool {
    if changes.truncated {
        return true;
    }
    let mut roots: Vec<PathBuf> = vec![
        shared.home.join("Library"),
        shared.home.join("Downloads"),
        shared.home.join(".Trash"),
    ];
    let tmp = super::smart_api::temp_dir();
    roots.push(tmp);
    for root in ["/private/tmp", "/private/var/tmp"] {
        roots.push(PathBuf::from(root));
    }
    for inval in &changes.invalidated_subtrees {
        if roots.iter().any(|root| path_related(inval, root)) {
            return true;
        }
    }
    let entries = changes
        .added_entries
        .iter()
        .chain(changes.removed_entries.iter())
        .chain(changes.updated_entries.iter());
    for entry in entries {
        let path = PathBuf::from(&entry.path);
        if roots.iter().any(|root| path == *root || path.starts_with(root)) {
            return true;
        }
    }
    false
}

fn run_coordinator(
    manager: Arc<CleanupManager>,
    job_id: String,
    resolved: ResolvedScope,
    scope_json: String,
    force_full: bool,
) {
    let coordinator_start = std::time::Instant::now();
    let _proc_guard = muxlayer_cleanup::proc::ProcessContextGuard::new(
        muxlayer_cleanup::proc::ProcessContext {
            scan_id: Some(job_id.clone()),
            job_id: Some(job_id.clone()),
            phase: "coordinator".to_string(),
            reason: "scan_coordinator".to_string(),
            ..Default::default()
        },
    );
    let shared = Arc::clone(&manager.shared);
    let cancel = cancel_flag_for(&job_id).unwrap_or_else(|| Arc::new(AtomicBool::new(false)));
    let cancelled = || cancel.load(Ordering::SeqCst);
    // Installed-app discovery is NOT warmed synchronously here: it probes
    // codesign/Spotlight metadata and added a fixed ~2.6-3.1s latency before
    // any index work (and therefore before the first result) on every cold
    // scan. The Smart module ensures its own app snapshot lazily inside its
    // module window, concurrently with Developer/Large/Dupes.
    let commands_before = muxlayer_cleanup::proc::commands_executed();
    muxlayer_cleanup::access::reset();
    let mut metrics = ScanMetrics {
        scope_fingerprint: resolved.fingerprint.clone(),
        ..Default::default()
    };

    // 1. Persistent index sync (full or incremental).
    update_unified(&shared, &job_id, |s| s.phase = "indexing".to_string());
    for name in ALL_MODULES {
        set_module(&shared, &job_id, name, "pending", None);
    }
    let t_index = std::time::Instant::now();
    // A3.1: publish bounded provisional previews from the real enumeration
    // stream so the UI can show live business results before the persistent
    // index commits. The closure only updates the running status slot and
    // drops late/out-of-date deliveries; provisional data is never accepted
    // by planning/execution commands.
    let preview_shared = Arc::clone(&shared);
    let preview_job = job_id.clone();
    let preview_cancel = Arc::clone(&cancel);
    // Preview timings are also kept locally because the coordinator replaces
    // `metrics` with its local snapshot after index sync completes.
    let preview_timing: Arc<Mutex<(Option<u64>, Option<u64>, u64)>> =
        Arc::new(Mutex::new((None, None, 0)));
    let preview_timing_cb = Arc::clone(&preview_timing);
    let preview_cb = move |p: ProvisionalPreview| {
        if preview_cancel.load(Ordering::SeqCst) {
            return;
        }
        let elapsed = coordinator_start.elapsed().as_millis() as u64;
        if let Ok(mut t) = preview_timing_cb.lock() {
            if t.0.is_none() {
                t.0 = Some(elapsed);
            }
            if t.1.is_none() && (p.files > 0 || p.dirs > 0) {
                t.1 = Some(elapsed);
            }
            t.2 = t.2.saturating_add(1);
        }
        update_unified(&preview_shared, &preview_job, |s| {
            if s.state != "running" || s.job_id != preview_job {
                return;
            }
            s.phase = "indexing".to_string();
            s.metrics.provisional_updates = s.metrics.provisional_updates.saturating_add(1);
            if s.metrics.first_provisional_ms.is_none() {
                s.metrics.first_provisional_ms = Some(elapsed);
            }
            if s.metrics.first_result_ms.is_none() && (p.files > 0 || p.dirs > 0) {
                s.metrics.first_result_ms = Some(elapsed);
            }
            s.provisional = Some(p);
        });
    };
    let sync_res = sync_index_for_scope_with_preview(
        &shared,
        &resolved,
        force_full,
        Some(&|| cancel.load(Ordering::SeqCst)),
        Some(&preview_cb),
    );
    metrics.index_elapsed_ms = t_index.elapsed().as_millis() as u64;
    metrics
        .phase_ms
        .insert("indexing".to_string(), metrics.index_elapsed_ms as i64);
    let sync_info = match sync_res {
        Ok(info) => info,
        Err(e) => {
            if cancelled() {
                for name in ALL_MODULES {
                    set_module(&shared, &job_id, name, "cancelled", None);
                }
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
    };
    {
        if let Ok(t) = preview_timing.lock() {
            metrics.first_provisional_ms = t.0;
            metrics.first_result_ms = t.1;
            metrics.provisional_updates = t.2;
        }
    }
    {
        let walk = sync_info.walk.clone().unwrap_or_default();
        metrics.scan_mode = sync_info.mode.clone();
        metrics.directories_enumerated = walk.dirs_enumerated;
        metrics.entries_observed = walk.entries;
        metrics.files_observed = walk.files;
        metrics.unique_file_objects = sync_info.accounting.files;
        metrics.metadata_backfills = walk.metadata_backfills;
        metrics.bulk_fallback_dirs = walk.bulk_fallback_dirs;
        metrics.duplicate_directory_visits = walk.duplicate_dirs_skipped;
        metrics.index_errors = walk.errors.saturating_add(sync_info.unreadable_dirs);
        metrics.events_received = sync_info.events_received;
        metrics.events_merged = sync_info.events_merged;
        metrics.events_coalesced = sync_info.events_coalesced;
        metrics.events_ignored_internal = sync_info.events_ignored_internal;
        metrics.events_ignored_excluded = sync_info.events_ignored_excluded;
        metrics.directories_refreshed = sync_info.directories_refreshed;
        metrics.subtrees_refreshed = sync_info.subtrees_refreshed;
        metrics.entries_refreshed = sync_info.entries_refreshed;
        metrics.scope_reconciliations = sync_info.scope_reconciliations;
        metrics.full_rebuilds = sync_info.full_rebuilds;
        metrics.fallback_reasons = sync_info.fallback_reasons.clone();
        metrics.accounting_mode = sync_info.accounting_mode.clone();
        metrics.changes = sync_info.changes.clone();
        let index_bytes = shared
            .index_db
            .lock()
            .ok()
            .and_then(|g| g.as_ref().map(|db| db.size_on_disk()))
            .unwrap_or(0);
        metrics.index_bytes = index_bytes;
    }
    // Combine index changes observed by the background watcher since the
    // last business publication with this sync's own ChangeSet.
    shared.merge_pending_changes(&sync_info.changes);
    let effective_changes = shared.pending_changes_snapshot();
    update_unified(&shared, &job_id, |s| {
        s.index_generation = sync_info.generation;
        s.index_scopes = sync_info.scopes.clone();
        s.accounting = Some(sync_info.accounting.clone());
        s.index_mode = sync_info.mode.clone();
        s.index_fell_back_to_full = sync_info.fell_back_to_full;
        s.index_fallback_reason = sync_info.fallback_reason.clone();
        s.watcher_unavailable = sync_info.watcher_unavailable;
        s.watcher_error = sync_info.watcher_error.clone();
        s.coverage = sync_info.coverage.clone();
        s.metrics = metrics.clone();
    });
    if cancelled() {
        for name in ALL_MODULES {
            set_module(&shared, &job_id, name, "cancelled", None);
        }
        finalize(&shared, &job_id, "cancelled", None, None);
        return;
    }

    let coverage_partial = sync_info.coverage.iter().any(|c| {
        c.get("coverageState")
            .and_then(|v| v.as_str())
            .map(|s| s == "partial" || s == "cancelled")
            .unwrap_or(false)
    });

    // 2a. No-change fast path: valid index + current module results -> reuse.
    // Coverage partial remains partial even when nothing changed (R9-039).
    if !sync_info.changed
        && sync_info.mode.as_deref() == Some("incremental")
        && module_cache_reusable(&shared, &resolved, &manager)
    {
        for name in ALL_MODULES {
            set_module(
                &shared,
                &job_id,
                name,
                "skipped",
                Some("unchanged".to_string()),
            );
        }
        metrics.modules_skipped_unchanged = true;
        metrics.external_subprocess_count = muxlayer_cleanup::proc::commands_executed()
            .saturating_sub(commands_before);
        metrics.filesystem_access =
            serde_json::to_value(muxlayer_cleanup::access::snapshot()).ok();
        metrics.process_summary = Some(muxlayer_cleanup::proc::process_summary());
        update_unified(&shared, &job_id, |s| s.metrics = metrics.clone());
        shared.clear_pending_changes();
        if coverage_partial {
            finalize(
                &shared,
                &job_id,
                "partial",
                Some("PARTIAL_COVERAGE".to_string()),
                Some("coverage partial".to_string()),
            );
        } else {
            finalize(&shared, &job_id, "completed", None, None);
        }
        return;
    }

    // 2b. Derive disk tree + shared snapshot from the published index
    // generation (single base enumeration; no disk re-walk). Then run the
    // remaining modules concurrently; large/dupes consume the derived shared
    // snapshot and refuse to fall back to an independent disk scan.
    update_unified(&shared, &job_id, |s| s.phase = "deriving".to_string());
    let t_modules = std::time::Instant::now();
    let mut runtimes: Vec<ModuleRuntime> = ALL_MODULES
        .iter()
        .map(|n| ModuleRuntime::new(n))
        .collect();
    let mut failures: Vec<String> = Vec::new();
    // Derive against a prospective generation WITHOUT clearing the previous
    // publication first. Validation, generation bump and install happen under
    // the publication critical section (R9-094); a failed/cancelled task keeps
    // the previous snapshot available for display.
    let base_generation = shared.generation();
    let derive_generation = base_generation.wrapping_add(1).max(1);
    let t_derive = std::time::Instant::now();
    let derive_res = derive_inventory_views(
        &shared,
        &resolved,
        &sync_info,
        derive_generation,
        None,
        &(|| cancelled()),
    );
    metrics
        .phase_ms
        .insert(
            "derive_disk".to_string(),
            t_derive.elapsed().as_millis() as i64,
        );
    let mut published_generation: Option<u64> = None;
    match derive_res {
        Ok(views) => {
            let snapshot_truncated = views.stats.snapshot_truncated;
            let inventory_version = views.inventory_version.clone();
            // Publication: verify + bump + install are one critical section.
            // Configuration revisions are read BEFORE taking the lock; any
            // config/protection mutation bumps the generation under the same
            // lock, so the generation check below still detects it.
            let current_revisions = current_inventory_revisions(&shared);
            let publication = shared.publication_guard();
            let version_ok = shared.generation() == base_generation
                && revisions_match(&inventory_version, &current_revisions)
                && verify_persisted_inventory_version_for(&shared, &inventory_version);
            if !version_ok {
                // Invalidate any cache that might still claim the old index
                // generation, but keep the previous snapshot (not cleared).
                shared.bump_generation_locked();
                drop(publication);
                set_module(&shared, &job_id, "disk", "failed", Some("共享清单版本已变化".to_string()));
                failures.push("disk:INVENTORY_VERSION_CHANGED".to_string());
                for idx in [0usize, 1usize, 2usize] {
                    runtimes[idx].started = true;
                    runtimes[idx].terminal = true;
                    runtimes[idx].failed = true;
                    if idx != 0 {
                        set_module(
                            &shared,
                            &job_id,
                            runtimes[idx].name,
                            "skipped",
                            Some("共享清单不可用".to_string()),
                        );
                    }
                }
            } else {
                let installed_generation = shared.bump_generation_locked();
                debug_assert_eq!(installed_generation, derive_generation);
                match super::diskj::install_derived_disk_snapshot(
                    &shared,
                    views.disk,
                    &resolved,
                    installed_generation,
                    Some(inventory_version.clone()),
                ) {
                    Ok(_) => {
                        set_module(&shared, &job_id, "disk", "done", None);
                        metrics.disk_derived_from_index = true;
                        if metrics.first_result_ms.is_none() {
                            metrics.first_result_ms =
                                Some(coordinator_start.elapsed().as_millis() as u64);
                        }
                        metrics.module_ms.insert(
                            "disk".to_string(),
                            t_derive.elapsed().as_millis() as u64,
                        );
                        runtimes[0].started = true;
                        runtimes[0].terminal = true;
                    }
                    Err(e) => {
                        set_module(&shared, &job_id, "disk", "failed", Some(e.message.clone()));
                        failures.push(format!("disk:{}", e.message));
                        runtimes[0].started = true;
                        runtimes[0].terminal = true;
                        runtimes[0].failed = true;
                    }
                }
                if snapshot_truncated {
                    // Shared snapshot exceeded the record cap: large/dupes
                    // cannot derive safely and must not re-walk the disk.
                    for idx in [1usize, 2usize] {
                        set_module(
                            &shared,
                            &job_id,
                            runtimes[idx].name,
                            "failed",
                            Some("共享清单快照超过记录上限".to_string()),
                        );
                        runtimes[idx].started = true;
                        runtimes[idx].terminal = true;
                        runtimes[idx].failed = true;
                    }
                    failures.push("large:snapshot_record_truncated".to_string());
                    failures.push("dupes:snapshot_record_truncated".to_string());
                } else if runtimes[0].terminal && !runtimes[0].failed {
                    scope_api::store_shared_snapshot(
                        &shared,
                        views.snapshot,
                        &resolved,
                        installed_generation,
                        Some(inventory_version),
                    );
                }
                if !runtimes[0].failed {
                    published_generation = Some(installed_generation);
                }
                drop(publication);
                update_unified(&shared, &job_id, |s| {
                    s.metrics = metrics.clone();
                });
            }
        }
        Err(e) => {
            let corrupt = muxlayer_index::db::is_corruption_text(&e.message);
            let recovery_error = if corrupt {
                recover_corrupt_index(&shared, &e.message).err()
            } else {
                None
            };
            // Cancellation keeps the previous snapshot and generation valid.
            // Any other failure invalidates caches but still preserves the
            // previous snapshot for display/rollback.
            if !cancelled() && !corrupt {
                let _publication = shared.publication_guard();
                shared.bump_generation_locked();
            }
            set_module(&shared, &job_id, "disk", "failed", Some(e.message.clone()));
            failures.push(format!("disk:{}", e.message));
            if let Some(recovery_err) = recovery_error {
                failures.push(format!("index_recovery:{}", recovery_err.message));
            }
            for idx in [0usize, 1usize, 2usize] {
                runtimes[idx].started = true;
                runtimes[idx].terminal = true;
                runtimes[idx].failed = true;
                if idx != 0 {
                    set_module(
                        &shared,
                        &job_id,
                        runtimes[idx].name,
                        "skipped",
                        Some("共享清单不可用".to_string()),
                    );
                }
            }
        }
    }
    // Selective business-module reuse (R9-091/R9-097..100): when the bounded
    // ChangeSet proves a module's inputs were unaffected and its cache matches
    // the same scope/threshold/revisions, rebase it to the new generation and
    // skip it. Record the observed reason for every decision so a slow scan
    // can be explained without guessing.
    metrics.changeset_added = effective_changes.added_entries.len();
    metrics.changeset_removed = effective_changes.removed_entries.len();
    metrics.changeset_updated = effective_changes.updated_entries.len();
    metrics.changeset_changed_directories = effective_changes.changed_directories.len();
    metrics.changeset_invalidated_subtrees = effective_changes.invalidated_subtrees.len();
    metrics.changeset_truncated = effective_changes.truncated;
    let mut selective_skipped: [bool; 5] = [false; 5];
    let mut reuse_reasons: BTreeMap<String, String> = BTreeMap::new();
    reuse_reasons.insert("disk".to_string(), "derived_from_index".to_string());
    let mut mark_reason = |name: &str, skipped: bool, reason: &str| {
        reuse_reasons.insert(name.to_string(), reason.to_string());
        let _ = skipped;
    };
    if effective_changes.truncated {
        for name in ["large", "dupes", "dev", "smart"] {
            mark_reason(name, false, "changeset_truncated");
        }
    } else if let Some(pg) = published_generation {
        match (
            current_protection_revision(&shared),
            large_configuration_revision(&shared),
            dupes_configuration_revision(&shared),
            smart_configuration_revision(&shared),
            dev_configuration_revision(&shared),
        ) {
            (Ok(prot), Ok(large_rev), Ok(dupes_rev), Ok(smart_rev), Ok(dev_rev)) => {
                if let Ok(settings) = shared.load_settings() {
                    let large_bytes =
                        u64::from(settings.large_file_threshold_mb).saturating_mul(1024 * 1024);
                    let dupes_bytes =
                        u64::from(settings.duplicate_min_size_mb).saturating_mul(1024 * 1024);
                    let large_affected = changes_affect_large(&effective_changes, large_bytes);
                    let large_cache = super::largej::cache_matches_scope(
                        &shared,
                        &resolved,
                        large_bytes,
                        prot,
                        large_rev,
                    );
                    if !large_affected
                        && large_cache
                        && super::largej::rebase_generation(&shared, pg)
                    {
                        selective_skipped[1] = true;
                        mark_reason("large", true, "unaffected_by_changes");
                    } else {
                        mark_reason(
                            "large",
                            false,
                            if large_affected {
                                "affected_by_changes"
                            } else if !large_cache {
                                "cache_or_revision_mismatch"
                            } else {
                                "rebase_failed"
                            },
                        );
                    }
                    let dupes_affected = changes_affect_dupes(&effective_changes, dupes_bytes);
                    let dupes_cache = super::dupesj::cache_matches_scope(
                        &shared,
                        &resolved,
                        dupes_bytes,
                        prot,
                        dupes_rev,
                    );
                    if !dupes_affected
                        && dupes_cache
                        && super::dupesj::rebase_generation(&shared, pg)
                    {
                        selective_skipped[2] = true;
                        mark_reason("dupes", true, "unaffected_by_changes");
                    } else {
                        mark_reason(
                            "dupes",
                            false,
                            if dupes_affected {
                                "affected_by_changes"
                            } else if !dupes_cache {
                                "cache_or_revision_mismatch"
                            } else {
                                "rebase_failed"
                            },
                        );
                    }
                    let dev_affected = manager.dev_changes_affect(&effective_changes);
                    let dev_cache = manager.dev_cache_matches_scope(&resolved, prot, dev_rev);
                    if !dev_affected && dev_cache {
                        selective_skipped[3] = true;
                        mark_reason("dev", true, "unaffected_by_changes");
                    } else {
                        mark_reason(
                            "dev",
                            false,
                            if dev_affected {
                                "affected_by_changes"
                            } else if !dev_cache {
                                "cache_or_revision_mismatch"
                            } else {
                                "rebase_failed"
                            },
                        );
                    }
                    let smart_affected = changes_affect_smart(&shared, &effective_changes);
                    let smart_cache = super::smart_api::cache_matches_scope(
                        &shared,
                        &resolved,
                        prot,
                        smart_rev,
                    );
                    if !smart_affected
                        && smart_cache
                        && super::smart_api::rebase_generation(&shared, pg)
                    {
                        selective_skipped[4] = true;
                        mark_reason("smart", true, "unaffected_by_changes");
                    } else {
                        mark_reason(
                            "smart",
                            false,
                            if smart_affected {
                                "affected_by_changes"
                            } else if !smart_cache {
                                "cache_or_revision_mismatch"
                            } else {
                                "rebase_failed"
                            },
                        );
                    }
                } else {
                    for name in ["large", "dupes", "dev", "smart"] {
                        mark_reason(name, false, "settings_unavailable");
                    }
                }
            }
            _ => {
                for name in ["large", "dupes", "dev", "smart"] {
                    mark_reason(name, false, "revision_unavailable");
                }
            }
        }
    } else {
        for name in ["large", "dupes", "dev", "smart"] {
            mark_reason(name, false, "publication_failed");
        }
    }
    metrics.module_reuse_reasons = reuse_reasons;
    for (idx, name) in ALL_MODULES.iter().enumerate() {
        if selective_skipped[idx] {
            set_module(
                &shared,
                &job_id,
                name,
                "skipped",
                Some("unaffected_by_changes".to_string()),
            );
            runtimes[idx].started = true;
            runtimes[idx].terminal = true;
        }
    }
    update_unified(&shared, &job_id, |s| {
        s.phase = "modules".to_string();
        s.metrics = metrics.clone();
    });
    let mut phase_ms_index = 0usize;

    // A clean incremental sync can drive object-level project refresh; any
    // full rebuild/truncated change set falls back to the complete dev scan.
    let dev_incremental_changes: Option<&ChangeSet> =
        if !effective_changes.truncated
            && sync_info.mode.as_deref() == Some("incremental")
            && published_generation.is_some()
        {
            Some(&effective_changes)
        } else {
            None
        };
    let start = |rt: &mut ModuleRuntime,
                 shared: &CleanupShared,
                 manager: &Arc<CleanupManager>,
                 job_id: &str,
                 scope_json: &str,
                 failures: &mut Vec<String>| {
        rt.started_at = Some(std::time::Instant::now());
        match start_module(
            shared,
            manager,
            job_id,
            rt.name,
            scope_json,
            &resolved,
            dev_incremental_changes,
        ) {
            Ok(()) => {
                rt.started = true;
            }
            Err(e) => {
                rt.started = true;
                rt.terminal = true;
                rt.failed = true;
                set_module(shared, job_id, rt.name, "failed", Some(e.message.clone()));
                failures.push(format!("{}:{}", rt.name, e.message));
            }
        }
    };

    let deadline = std::time::Instant::now() + Duration::from_secs(3 * 3600);
    let mut cancel_wait_started: Option<std::time::Instant> = None;
    loop {
        let cancel_requested = cancelled() || cancel_wait_started.is_some();
        if cancel_requested {
            if cancel_wait_started.is_none() {
                cancel_wait_started = Some(std::time::Instant::now());
            }
            for rt in runtimes.iter_mut() {
                if rt.started && !rt.terminal {
                    cancel_module(&shared, &manager, rt.name);
                }
            }
            // Bounded wait so all workers stop before we report cancelled.
            let all_stopped = runtimes.iter().all(|rt| {
                !rt.started
                    || rt.terminal
                    || module_job_state(&shared, &manager, rt.name) != "running"
            });
            if all_stopped
                || cancel_wait_started
                    .map(|t| t.elapsed() > Duration::from_secs(2))
                    .unwrap_or(false)
            {
                for rt in runtimes.iter_mut() {
                    if !rt.terminal {
                        rt.terminal = true;
                        set_module(&shared, &job_id, rt.name, "cancelled", None);
                    }
                }
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        // Start the independent modules on the first iteration.
        if !runtimes[0].started {
            // Disk is derived (not a job).
            runtimes[0].started = true;
        }
        // large/dupes start first once the derived shared snapshot is in
        // place (generation is still current), consuming it without any
        // filesystem re-walk.
        if runtimes[0].terminal {
            for idx in [1usize, 2usize] {
                if !runtimes[idx].started {
                    let shared_ref = &shared;
                    let manager_ref = &manager;
                    let rt = &mut runtimes[idx];
                    start(
                        rt,
                        shared_ref,
                        manager_ref,
                        &job_id,
                        &scope_json,
                        &mut failures,
                    );
                }
            }
        }
        if !runtimes[3].started || !runtimes[4].started {
            for idx in [3usize, 4usize] {
                // dev, smart
                let shared_ref = &shared;
                let manager_ref = &manager;
                let rt = &mut runtimes[idx];
                if rt.started || rt.terminal {
                    continue;
                }
                start(
                    rt,
                    shared_ref,
                    manager_ref,
                    &job_id,
                    &scope_json,
                    &mut failures,
                );
            }
        }
        // Poll started modules.
        for rt in runtimes.iter_mut() {
            if !rt.started || rt.terminal {
                continue;
            }
            let state = module_job_state(&shared, &manager, rt.name);
            if state == "running" {
                continue;
            }
            rt.terminal = true;
            if let Some(t) = rt.started_at {
                metrics
                    .module_ms
                    .insert(rt.name.to_string(), t.elapsed().as_millis() as u64);
            }
            if state == "completed" {
                set_module(&shared, &job_id, rt.name, "done", None);
            } else if state == "cancelled" {
                set_module(&shared, &job_id, rt.name, "cancelled", None);
                failures.push(format!("{}:cancelled", rt.name));
            } else {
                rt.failed = true;
                set_module(&shared, &job_id, rt.name, "failed", Some(state.clone()));
                failures.push(format!("{}:{}", rt.name, state));
            }
        }
        if runtimes.iter().all(|rt| rt.terminal) {
            break;
        }
        if std::time::Instant::now() > deadline {
            for rt in runtimes.iter_mut() {
                if rt.started && !rt.terminal {
                    cancel_module(&shared, &manager, rt.name);
                }
            }
            finalize(
                &shared,
                &job_id,
                "failed",
                Some("TIMEOUT".to_string()),
                Some("扫描超时".to_string()),
            );
            return;
        }
        let _ = phase_ms_index;
        phase_ms_index += 1;
        std::thread::sleep(Duration::from_millis(100));
    }

    metrics
        .phase_ms
        .insert("modules".to_string(), t_modules.elapsed().as_millis() as i64);
    metrics.external_subprocess_count = muxlayer_cleanup::proc::commands_executed()
        .saturating_sub(commands_before);
    metrics.filesystem_access =
        serde_json::to_value(muxlayer_cleanup::access::snapshot()).ok();
    metrics.process_summary = Some(muxlayer_cleanup::proc::process_summary());
    update_unified(&shared, &job_id, |s| s.metrics = metrics.clone());

    if cancelled() {
        finalize(&shared, &job_id, "cancelled", None, None);
        return;
    }
    if failures.is_empty() {
        shared.clear_pending_changes();
    }
    if failures.is_empty() && !coverage_partial {
        finalize(&shared, &job_id, "completed", None, None);
    } else {
        let code = if failures.is_empty() {
            "PARTIAL_COVERAGE"
        } else {
            "MODULE_FAILED"
        };
        let mut msg = failures.join("; ");
        if coverage_partial {
            if !msg.is_empty() {
                msg.push_str("; ");
            }
            msg.push_str("coverage partial");
        }
        finalize(
            &shared,
            &job_id,
            "partial",
            Some(code.to_string()),
            if msg.is_empty() { None } else { Some(msg) },
        );
    }
}

/// Ensure the shared inventory (persistent index + derived Disk/shared
/// snapshot) is ready for a single-module production entry. This is the same
/// sync/derive/validate/install path as the unified coordinator; callers can
/// then start their own module job without triggering any independent walk.
pub fn prepare_shared_inventory(
    manager: &Arc<CleanupManager>,
    scope_json: Option<String>,
    legacy_root: Option<String>,
    min_floor_override: Option<u64>,
) -> Result<ResolvedScope, AppError> {
    prepare_shared_inventory_cancellable(
        manager,
        scope_json,
        legacy_root,
        min_floor_override,
        None,
    )
}

pub fn prepare_shared_inventory_cancellable(
    manager: &Arc<CleanupManager>,
    scope_json: Option<String>,
    legacy_root: Option<String>,
    min_floor_override: Option<u64>,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
) -> Result<ResolvedScope, AppError> {
    let shared = manager.shared.clone();
    if shared.op_running.load(Ordering::SeqCst) {
        return Err(AppError::new(
            "CLEANUP_PLAN_ALREADY_STARTED",
            "清理执行中，请等待完成后再开始扫描",
        ));
    }
    if let Some(s) = shared.unified.lock().ok().and_then(|g| g.clone()) {
        if s.state == "running" {
            return Err(AppError::new(
                "CLEANUP_SCAN_IN_PROGRESS",
                "统一扫描正在进行中，请等待完成或取消后重试",
            ));
        }
    }
    ensure_index_db(&shared)?;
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
    let scope = scope_api::request_scope(effective_scope_json.as_deref(), legacy_root.as_deref())?;
    let resolved = scope_api::resolve_for_shared(&shared, &scope)?;
    if resolved.roots.is_empty() {
        return Err(AppError::new("NO_VALID_ROOTS", "扫描范围为空或不可访问"));
    }
    let sync_info = sync_index_for_scope(&shared, &resolved, false, cancel)?;
    // Derive against a prospective generation WITHOUT bumping/clearing the
    // current publication; cancellation or failure leaves the previous
    // business results/snapshot intact.
    let base_generation = shared.generation();
    let business_generation = base_generation.wrapping_add(1).max(1);
    let derive_cancel: &(dyn Fn() -> bool + Sync) = cancel.unwrap_or(&|| false);
    let views = derive_inventory_views(
        &shared,
        &resolved,
        &sync_info,
        business_generation,
        min_floor_override,
        derive_cancel,
    )?;
    if views.stats.snapshot_truncated {
        return Err(AppError::new(
            "SNAPSHOT_RECORD_TRUNCATED",
            "共享清单快照超过记录上限，请缩小范围",
        ));
    }
    // Verify + bump + install are one publication critical section (R9-094).
    // No filesystem/subprocess/large-query work is performed while holding
    // it; configuration revisions are read before acquiring the lock.
    let current_revisions = current_inventory_revisions(&shared);
    let publication = shared.publication_guard();
    if shared.generation() != base_generation
        || !revisions_match(&views.inventory_version, &current_revisions)
        || !verify_persisted_inventory_version_for(&shared, &views.inventory_version)
    {
        // Keep the previous snapshot, but invalidate caches that could still
        // claim the old index generation.
        shared.bump_generation_locked();
        drop(publication);
        return Err(AppError::new(
            "INVENTORY_VERSION_CHANGED",
            "共享清单版本已变化，请重新扫描",
        ));
    }
    let installed_generation = shared.bump_generation_locked();
    if installed_generation != business_generation {
        drop(publication);
        return Err(AppError::new(
            "INVENTORY_VERSION_CHANGED",
            "共享清单版本已变化，请重新扫描",
        ));
    }
    let inventory_version = views.inventory_version.clone();
    super::diskj::install_derived_disk_snapshot(
        &shared,
        views.disk,
        &resolved,
        installed_generation,
        Some(inventory_version.clone()),
    )?;
    scope_api::store_shared_snapshot(
        &shared,
        views.snapshot,
        &resolved,
        installed_generation,
        Some(inventory_version),
    );
    drop(publication);
    manager.mark_dev_stale();
    Ok(resolved)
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
        scope_fingerprint: resolved.fingerprint.clone(),
        started_at_ms: started,
        elapsed_ms: 0,
        ..Default::default()
    };
    // Single-flight: check + occupy the status slot under one lock so two
    // concurrent starts can never both spawn a coordinator. The running task
    // is shared only for the same scope; a different scope is rejected. If the
    // running task is already being cancelled, wait briefly so "cancel then
    // rescan" starts a fresh job.
    let mut placed = false;
    for attempt in 0..25 {
        let wait_for_cancel = {
            let mut guard = shared
                .unified
                .lock()
                .map_err(|_| AppError::internal("扫描协调状态不可用"))?;
            if let Some(current) = guard.as_ref() {
                if current.state == "running" {
                    if !current.cancel_requested
                        && current.scope_fingerprint == resolved.fingerprint
                    {
                        return Ok(current.clone());
                    }
                    if !current.cancel_requested {
                        return Err(AppError::new(
                            "CLEANUP_SCAN_IN_PROGRESS",
                            "另一个范围的扫描正在进行中，请先取消",
                        ));
                    }
                    true
                } else {
                    *guard = Some(initial.clone());
                    placed = true;
                    false
                }
            } else {
                *guard = Some(initial.clone());
                placed = true;
                false
            }
        };
        if placed {
            break;
        }
        if !wait_for_cancel {
            break;
        }
        if attempt == 24 {
            return Err(AppError::new(
                "CLEANUP_SCAN_IN_PROGRESS",
                "上一轮扫描正在停止，请稍后重试",
            ));
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    if !placed {
        return Err(AppError::new(
            "CLEANUP_SCAN_IN_PROGRESS",
            "扫描任务正在启动，请稍后重试",
        ));
    }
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
        let Ok(mut guard) = shared.unified.lock() else {
            return false;
        };
        match guard.as_mut() {
            Some(s) if s.state == "running" => {
                s.cancel_requested = true;
                s.job_id.clone()
            }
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
    let conn = IndexDb::open_reader(&path).map_err(|e| {
        map_index_query_error(shared, AppError::internal(format!("无法读取扫描索引：{e}")))
    })?;
    let scopes = query::list_scopes(&conn).map_err(|e| {
        map_index_query_error(shared, AppError::internal(format!("无法读取索引范围：{e}")))
    })?;
    // Overlapping scopes (e.g. `/` and `/Users`) must not be double counted in
    // global totals: only the outermost canonical scope contributes (R9-042).
    let canonical: std::collections::HashSet<String> =
        query::canonical_scopes(scopes.clone())
            .into_iter()
            .map(|s| s.scope_fingerprint)
            .collect();
    let mut total = AccountingSummary {
        confidence: "observed".to_string(),
        ..Default::default()
    };
    let mut scope_views = Vec::new();
    let mut updated_ms = 0i64;
    for s in &scopes {
        let summary = query::summary(&conn, &s.scope_fingerprint).map_err(|e| {
            map_index_query_error(shared, AppError::internal(e.to_string()))
        })?;
        let included = canonical.contains(&s.scope_fingerprint);
        if included {
            if let Some(sum) = &summary {
                merge_accounting(&mut total, sum);
            }
        }
        updated_ms = updated_ms.max(s.updated_ms);
        scope_views.push(serde_json::json!({
            "scopeFingerprint": s.scope_fingerprint,
            "rootPath": s.root_path.to_string_lossy(),
            "volumeId": s.volume_id,
            "journalKind": s.journal_kind,
            "activeGeneration": s.active_generation,
            "updatedMs": s.updated_ms,
            "includedInTotal": included,
            "summary": summary,
        }));
    }
    Ok(serde_json::json!({
        "available": true,
        "path": path.to_string_lossy(),
        "dbBytes": db_bytes,
        "schemaVersion": muxlayer_index::schema::SCHEMA_VERSION,
        "scopes": scope_views,
        "summary": if scopes.is_empty() { serde_json::Value::Null } else { serde_json::to_value(&total).unwrap_or(serde_json::Value::Null) },
        "updatedMs": updated_ms,
    }))
}

fn resolve_query_scope(
    shared: &CleanupShared,
    conn: &rusqlite::Connection,
    requested: Option<&str>,
) -> Result<ScopeInfo, AppError> {
    if let Some(fp) = requested.filter(|s| !s.trim().is_empty()) {
        return query::load_scope(conn, fp)
            .map_err(|e| map_index_query_error(shared, AppError::internal(e.to_string())))?
            .ok_or_else(|| AppError::new("NOT_FOUND", "索引范围不存在"));
    }
    let scopes = query::list_scopes(conn)
        .map_err(|e| map_index_query_error(shared, AppError::internal(e.to_string())))?;
    if scopes.is_empty() {
        return Err(AppError::new("NOT_FOUND", "尚无已建立的扫描索引"));
    }
    // Prefer the outermost canonical scopes so nested duplicates never become
    // the implicit default; callers can still select any scope explicitly.
    let canonical = query::canonical_scopes(scopes);
    Ok(canonical
        .into_iter()
        .max_by_key(|s| s.updated_ms)
        .expect("non-empty canonical scopes"))
}

pub fn index_summary(shared: &CleanupShared) -> Result<AccountingSummary, AppError> {
    let path = index_db_path(shared);
    if !path.exists() {
        return Err(AppError::new("NOT_FOUND", "尚无已建立的扫描索引"));
    }
    let conn = IndexDb::open_reader(&path).map_err(|e| {
        map_index_query_error(shared, AppError::internal(format!("无法读取扫描索引：{e}")))
    })?;
    let scopes = query::list_scopes(&conn)
        .map_err(|e| map_index_query_error(shared, AppError::internal(e.to_string())))?;
    if scopes.is_empty() {
        return Err(AppError::new("NOT_FOUND", "尚无已建立的扫描索引"));
    }
    let canonical = query::canonical_scopes(scopes);
    let mut total = AccountingSummary {
        confidence: "observed".to_string(),
        ..Default::default()
    };
    for s in &canonical {
        if let Some(sum) = query::summary(&conn, &s.scope_fingerprint)
            .map_err(|e| map_index_query_error(shared, AppError::internal(e.to_string())))?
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
    let conn = IndexDb::open_reader(&db_path).map_err(|e| {
        map_index_query_error(shared, AppError::internal(format!("无法读取扫描索引：{e}")))
    })?;
    let scope = resolve_query_scope(shared, &conn, scope_fp.as_deref())?;
    let dir_id = match dir_id {
        Some(id) => id,
        None => match path {
            Some(p) => query::resolve_dir_path(&conn, &scope.scope_fingerprint, Path::new(&p))
                .map_err(|e| map_index_query_error(shared, AppError::internal(e.to_string())))?
                .ok_or_else(|| AppError::new("NOT_FOUND", "目录不在索引中"))?,
            None => scope.root_dir_id,
        },
    };
    query::list_children(&conn, &scope.scope_fingerprint, dir_id, offset, limit.min(500), &sort)
        .map_err(|e| map_index_query_error(shared, AppError::internal(e.to_string())))
}

pub fn index_files(
    shared: &CleanupShared,
    scope_fp: Option<String>,
    offset: u32,
    limit: u32,
    min_bytes: u64,
) -> Result<query::FilePage, AppError> {
    let db_path = index_db_path(shared);
    let conn = IndexDb::open_reader(&db_path).map_err(|e| {
        map_index_query_error(shared, AppError::internal(format!("无法读取扫描索引：{e}")))
    })?;
    let scope = resolve_query_scope(shared, &conn, scope_fp.as_deref())?;
    query::page_files(&conn, &scope.scope_fingerprint, offset, limit.min(500), min_bytes)
        .map_err(|e| map_index_query_error(shared, AppError::internal(e.to_string())))
}

pub fn index_top(
    shared: &CleanupShared,
    scope_fp: Option<String>,
    kind: &str,
    limit: u32,
) -> Result<serde_json::Value, AppError> {
    let db_path = index_db_path(shared);
    let conn = IndexDb::open_reader(&db_path).map_err(|e| {
        map_index_query_error(shared, AppError::internal(format!("无法读取扫描索引：{e}")))
    })?;
    let scope = resolve_query_scope(shared, &conn, scope_fp.as_deref())?;
    let limit = limit.min(500);
    if kind == "dirs" {
        let rows: Vec<IndexedDirRow> =
            query::top_directories(&conn, &scope.scope_fingerprint, limit)
                .map_err(|e| map_index_query_error(shared, AppError::internal(e.to_string())))?;
        serde_json::to_value(rows).map_err(|e| AppError::internal(e.to_string()))
    } else {
        let rows: Vec<IndexedFileRow> = query::top_files(&conn, &scope.scope_fingerprint, limit)
            .map_err(|e| map_index_query_error(shared, AppError::internal(e.to_string())))?;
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
    let conn = IndexDb::open_reader(&db_path).map_err(|e| {
        map_index_query_error(shared, AppError::internal(format!("无法读取扫描索引：{e}")))
    })?;
    let scope = resolve_query_scope(shared, &conn, scope_fp.as_deref())?;
    query::lookup_identity(&conn, &scope.scope_fingerprint, hi, lo)
        .map_err(|e| map_index_query_error(shared, AppError::internal(e.to_string())))
}

pub fn refresh_index_explicit(
    manager: &Arc<CleanupManager>,
    scope_json: Option<String>,
) -> Result<IndexSyncInfo, AppError> {
    let shared = &manager.shared;
    let scope = scope_api::request_scope(scope_json.as_deref(), None)?;
    let resolved = scope_api::resolve_for_shared(shared, &scope)?;
    let info = sync_index_for_scope(shared, &resolved, false, None)?;
    if info.changed {
        let mut changes = info.changes.clone();
        if changes.is_empty() {
            changes.truncated = true;
        }
        shared.merge_pending_changes(&changes);
        let publication = shared.publication_guard();
        shared.bump_generation_locked();
        shared.clear_scan_snapshot();
        drop(publication);
        if changes.truncated || manager.dev_changes_affect(&changes) {
            manager.mark_dev_stale();
        }
    }
    if let Ok(mut guard) = shared.unified.lock() {
        if let Some(status) = guard.as_mut() {
            status.accounting = Some(info.accounting.clone());
            status.index_generation = info.generation;
            status.index_scopes = info.scopes.clone();
            status.index_mode = info.mode.clone();
        }
    }
    if let Some(app) = manager.app_handle() {
        let _ = (CleanupIndexUpdated {
            job_id: "index-refresh".to_string(),
            generation: info.generation.unwrap_or(0),
            files: info.accounting.files,
            allocated_bytes: info.accounting.allocated_bytes,
        })
        .emit(app);
    }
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
    {
        let publication = shared.publication_guard();
        shared.bump_generation_locked();
        shared.clear_scan_snapshot();
        drop(publication);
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
            // Only monitor scopes whose watcher is armed and usable.
            let work: Vec<(
                ScopeSpec,
                Vec<DirtyDir>,
                bool,
                Option<i64>,
                Vec<PathBuf>,
                CoverageContext,
            )> = {
                let Ok(mut watchers) = shared.index_watchers.lock() else {
                    continue;
                };
                let mut work = Vec::new();
                let now = std::time::Instant::now();
                for w in watchers.iter_mut() {
                    if !w.watch_available {
                        continue;
                    }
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
                    let cursor = if batch.cursor > 0 {
                        Some(batch.cursor)
                    } else {
                        None
                    };
                    let exclude_paths = w.exclude_paths.clone();
                    let ctx = w.coverage_context.clone();
                    let (dirty, _stats) = dirty_from_batch(shared, &batch, &exclude_paths);
                    if dirty.is_empty() && !batch.lost_continuity {
                        continue;
                    }
                    work.push((
                        spec,
                        dirty,
                        batch.lost_continuity,
                        cursor,
                        exclude_paths,
                        ctx,
                    ));
                }
                work
            };
            for (spec, dirty, lost, cursor, exclude_paths, ctx) in work {
                match run_index_sync(
                    shared,
                    &spec,
                    dirty,
                    lost,
                    lost,
                    cursor,
                    &exclude_paths,
                    &ctx,
                    None,
                    None,
                ) {
                    Ok(outcome) => {
                        // Background index refresh: record the bounded change
                        // set for selective business invalidation, then bump +
                        // clear as one publication critical section (R9-059,
                        // R9-060, R9-091, R9-094).
                        let mut changed = outcome
                            .incremental
                            .as_ref()
                            .map(|r| r.changes.clone())
                            .unwrap_or_default();
                        if outcome.mode == "full" || outcome.fell_back_to_full {
                            changed.truncated = true;
                        }
                        shared.merge_pending_changes(&changed);
                        {
                            let publication = shared.publication_guard();
                            shared.bump_generation_locked();
                            shared.clear_scan_snapshot();
                            drop(publication);
                        }
                        if changed.truncated
                            || changed.is_empty()
                            || manager.dev_changes_affect(&changed)
                        {
                            manager.mark_dev_stale();
                        }
                        if let Ok(mut guard) = shared.unified.lock() {
                            if let Some(status) = guard.as_mut() {
                                if status.state != "running" {
                                    status.accounting = Some(outcome.accounting.clone());
                                    status.index_generation = Some(outcome.generation);
                                    status.index_mode = Some(outcome.mode.clone());
                                }
                            }
                        }
                        if let Some(app) = manager.app_handle() {
                            let _ = (CleanupIndexUpdated {
                                job_id: "index-incremental".to_string(),
                                generation: outcome.generation,
                                files: outcome.accounting.files,
                                allocated_bytes: outcome.accounting.allocated_bytes,
                            })
                            .emit(app);
                        }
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
