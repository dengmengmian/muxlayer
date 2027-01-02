//! Full-scan streaming build and full/incremental synchronization entry points.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use muxlayer_cleanup::accounting::AccountingSummary;
use muxlayer_cleanup::inventory::{
    walk_inventory_with_sink, DirScanEntry, InventoryEntry, InventoryErrorKind, InventoryOptions,
    InventorySink, InventoryStats,
};

use crate::db::IndexDb;
use crate::incremental::{DirtyDir, IncrementalReport};
use crate::preview::ProvisionalPreview;
use crate::query::summary;
use crate::writer::{BuildReport, CursorUpdate, FullScanWriter, ScopeSpec, WalkSummary};
use crate::{IndexError, Result};

const CHANNEL_BATCH: usize = 512;
const CHANNEL_DEPTH: usize = 16;

/// Optional callback for bounded provisional previews emitted while a full
/// index build is still streaming entries (never called on cache-only paths).
pub type PreviewObserver<'a> = &'a (dyn Fn(ProvisionalPreview) + Sync);

/// Caller-supplied scope context used to build a real coverage record for the
/// committed generation (R9-040). Exclusions are already applied by the skip
/// closure; this only records what was requested so partial coverage is never
/// reported as complete.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageContext {
    pub scope_kind: String,
    pub roots_display: Vec<String>,
    pub volume_ids: Vec<String>,
    pub exclusions: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageErrorSample {
    pub path: String,
    pub kind: String,
}

/// Persistent coverage record stored per generation (R9-040/R9-041).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CoverageRecord {
    pub requested_scope: String,
    pub scope_kind: String,
    pub effective_roots: Vec<String>,
    pub completed_roots: Vec<String>,
    pub partial_roots: Vec<String>,
    pub volume_ids: Vec<String>,
    pub exclusions: Vec<String>,
    pub enumerated_directories: u64,
    pub observed_entries: u64,
    pub observed_files: u64,
    pub unique_file_objects: u64,
    pub observed_symlinks: u64,
    pub observed_other: u64,
    pub permission_denied: u64,
    pub metadata_failed: u64,
    pub enumeration_failed: u64,
    pub excluded_count: u64,
    pub protected_count: u64,
    pub cloud_placeholder_count: u64,
    pub unsupported_count: u64,
    pub unknown_count: u64,
    pub duplicate_dirs_skipped: u64,
    pub bulk_fallback_dirs: u64,
    /// complete | partial | cancelled
    pub coverage_state: String,
    pub partial_reasons: Vec<String>,
    pub error_samples: Vec<CoverageErrorSample>,
}

#[derive(Debug, Clone, Default)]
struct ErrorSummary {
    permission_denied: u64,
    not_found: u64,
    other: u64,
    cloud_placeholders: u64,
    samples: Vec<CoverageErrorSample>,
}

impl ErrorSummary {
    fn merge(&mut self, other: &ErrorSummary) {
        self.permission_denied = self.permission_denied.saturating_add(other.permission_denied);
        self.not_found = self.not_found.saturating_add(other.not_found);
        self.other = self.other.saturating_add(other.other);
        self.cloud_placeholders = self
            .cloud_placeholders
            .saturating_add(other.cloud_placeholders);
        for s in &other.samples {
            if self.samples.len() >= 8 {
                break;
            }
            self.samples.push(s.clone());
        }
    }

    fn is_empty(&self) -> bool {
        self.permission_denied == 0
            && self.not_found == 0
            && self.other == 0
            && self.cloud_placeholders == 0
            && self.samples.is_empty()
    }
}

struct ChannelSink {
    parent: Option<PathBuf>,
    buf: Vec<DirScanEntry>,
    tx: Option<SyncSender<(PathBuf, Vec<DirScanEntry>)>>,
    shared: Arc<Mutex<ErrorSummary>>,
    local: ErrorSummary,
}

impl Default for ChannelSink {
    fn default() -> Self {
        Self {
            parent: None,
            buf: Vec::new(),
            tx: None,
            shared: Arc::new(Mutex::new(ErrorSummary::default())),
            local: ErrorSummary::default(),
        }
    }
}

impl ChannelSink {
    fn new(tx: SyncSender<(PathBuf, Vec<DirScanEntry>)>, shared: Arc<Mutex<ErrorSummary>>) -> Self {
        Self {
            parent: None,
            buf: Vec::new(),
            tx: Some(tx),
            shared,
            local: ErrorSummary::default(),
        }
    }

    fn flush(&mut self) {
        if let (Some(tx), Some(parent)) = (self.tx.as_ref(), self.parent.clone()) {
            if !self.buf.is_empty() {
                let batch = std::mem::take(&mut self.buf);
                // Blocking send provides backpressure: memory stays bounded
                // even if the SQLite writer is slower than the enumerators.
                let _ = tx.send((parent, batch));
            }
        } else {
            self.buf.clear();
        }
        if !self.local.is_empty() {
            if let Ok(mut guard) = self.shared.lock() {
                guard.merge(&self.local);
            }
            self.local = ErrorSummary::default();
        }
    }
}

impl InventorySink for ChannelSink {
    fn record(&mut self, parent: &Path, entry: &InventoryEntry<'_>) {
        if self.parent.as_deref() != Some(parent) {
            self.flush();
            self.parent = Some(parent.to_path_buf());
        }
        if entry.is_cloud_placeholder() {
            self.local.cloud_placeholders += 1;
        }
        self.buf.push(to_dir_scan_entry(entry));
        if self.buf.len() >= CHANNEL_BATCH {
            self.flush();
        }
    }

    fn record_error(&mut self, path: &Path, kind: InventoryErrorKind, message: &str) {
        let _ = message;
        match kind {
            InventoryErrorKind::PermissionDenied => self.local.permission_denied += 1,
            InventoryErrorKind::NotFound => self.local.not_found += 1,
            InventoryErrorKind::Other => self.local.other += 1,
        }
        if self.local.samples.len() < 4 {
            let path = path.to_string_lossy();
            let mut trimmed: String = path.chars().take(512).collect();
            if trimmed.len() < path.len() {
                trimmed.push('…');
            }
            self.local.samples.push(CoverageErrorSample {
                path: trimmed,
                kind: kind.label().to_string(),
            });
        }
    }

    fn merge(&mut self, mut other: Self) {
        self.flush();
        other.flush();
        if !other.buf.is_empty() {
            if let (Some(tx), Some(parent)) = (self.tx.as_ref(), other.parent.clone()) {
                let _ = tx.send((parent, std::mem::take(&mut other.buf)));
            }
        }
        // Both sinks share the same error accumulator; per-sink totals were
        // already folded into it by flush(), so nothing else to merge.
    }
}

fn to_dir_scan_entry(entry: &InventoryEntry<'_>) -> DirScanEntry {
    DirScanEntry {
            name: entry.name.to_os_string(),
            kind: entry.kind,
            dev: entry.dev,
            ino: entry.ino,
            ino_hi: entry.ino_hi,
            identity_known: entry.identity_known,
            nlink: entry.nlink,
            nlink_known: entry.nlink_known,
            logical_bytes: entry.logical_bytes,
            allocated_bytes: entry.allocated_bytes,
            allocated_known: entry.allocated_known,
            mtime_ns: entry.mtime_ns,
            ctime_ns: entry.ctime_ns,
            flags: entry.flags,
            dataless: entry.dataless,
            clone_id: entry.clone_id,
            clone_known: entry.clone_known,
            clone_ref_count: entry.clone_ref_count,
            ext_flags: entry.ext_flags,
    }
}

/// Build a full index snapshot for `spec.root` from the bounded parallel
/// native inventory walk, streaming batches into a single SQLite transaction.
/// Cancellation or any write error rolls back the transaction and leaves the
/// previously committed snapshot untouched.
pub fn build_full_index(
    db: &mut IndexDb,
    spec: &ScopeSpec,
    concurrency: usize,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
    coverage_json: &str,
    cursor: Option<CursorUpdate>,
) -> Result<BuildReport> {
    build_full_index_with_excludes(db, spec, concurrency, cancel, coverage_json, cursor, &[])
}

/// Full build that never enumerates or indexes paths under `exclude_paths`
/// (e.g. the application's own data/index directory to avoid self-triggered
/// watcher loops and self-inclusion).
pub fn build_full_index_with_excludes(
    db: &mut IndexDb,
    spec: &ScopeSpec,
    concurrency: usize,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
    coverage_json: &str,
    cursor: Option<CursorUpdate>,
    exclude_paths: &[PathBuf],
) -> Result<BuildReport> {
    build_full_index_with_coverage(
        db,
        spec,
        concurrency,
        cancel,
        coverage_json,
        cursor,
        exclude_paths,
        &CoverageContext::default(),
    )
}

/// Full build with an explicit coverage context: the resulting generation
/// stores a real coverage record (requested/effective roots, counts, error
/// classification, partial state) instead of an empty object.
#[allow(clippy::too_many_arguments)]
pub fn build_full_index_with_coverage(
    db: &mut IndexDb,
    spec: &ScopeSpec,
    concurrency: usize,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
    coverage_json: &str,
    cursor: Option<CursorUpdate>,
    exclude_paths: &[PathBuf],
    coverage_ctx: &CoverageContext,
) -> Result<BuildReport> {
    build_full_index_with_coverage_observer(
        db,
        spec,
        concurrency,
        cancel,
        coverage_json,
        cursor,
        exclude_paths,
        coverage_ctx,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn build_full_index_with_coverage_observer(
    db: &mut IndexDb,
    spec: &ScopeSpec,
    concurrency: usize,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
    coverage_json: &str,
    cursor: Option<CursorUpdate>,
    exclude_paths: &[PathBuf],
    coverage_ctx: &CoverageContext,
    observer: Option<PreviewObserver<'_>>,
) -> Result<BuildReport> {
    let started = Instant::now();
    let mut writer = FullScanWriter::begin(db, spec)?;
    let (tx, rx) = sync_channel::<(PathBuf, Vec<DirScanEntry>)>(CHANNEL_DEPTH);
    let internal_cancel = AtomicBool::new(false);
    let combined = || {
        internal_cancel.load(Ordering::Relaxed) || cancel.map(|f| f()).unwrap_or(false)
    };
    let errors = Arc::new(Mutex::new(ErrorSummary::default()));
    let excluded_counter = AtomicU64::new(0);
    let (stats, error_summary, excluded_count, write_error) = std::thread::scope(|scope| {
        let root = spec.root.clone();
        let tx_thread = tx.clone();
        let errors_thread = Arc::clone(&errors);
        let excluded_ref = &excluded_counter;
        let handle = scope.spawn(move || {
            let skip = |p: &Path| {
                let excluded = exclude_paths.iter().any(|ex| p.starts_with(ex));
                if excluded {
                    excluded_ref.fetch_add(1, Ordering::Relaxed);
                }
                excluded
            };
            let opts = InventoryOptions {
                root: &root,
                concurrency: concurrency.clamp(1, 8),
                same_device: true,
                skip: if exclude_paths.is_empty() { None } else { Some(&skip) },
                cancel: Some(&combined),
                disable_dataless_materialization: true,
                entries_counter: None,
                consumer: muxlayer_cleanup::access::ScanConsumer::Inventory,
            };
            let make_sink = {
                let tx = tx_thread;
                let errors = errors_thread;
                move || ChannelSink::new(tx.clone(), Arc::clone(&errors))
            };
            let mut walk = walk_inventory_with_sink::<ChannelSink, _>(&opts, make_sink);
            walk.sink.flush();
            let stats = walk.stats;
            drop(walk);
            stats
        });
        drop(tx);
        let mut write_error: Option<IndexError> = None;
        let mut last_preview_emit: Option<Instant> = None;
        for (parent, batch) in rx {
            if write_error.is_some() {
                continue; // keep draining so producers unblock
            }
            if let Err(e) = writer.ingest_batch(&parent, &batch) {
                write_error = Some(e);
                internal_cancel.store(true, Ordering::Relaxed);
                continue;
            }
            if let Some(observe) = observer {
                let due = last_preview_emit
                    .map(|t| t.elapsed() >= std::time::Duration::from_millis(150))
                    .unwrap_or(true);
                if due && !batch.is_empty() {
                    let denied = errors
                        .lock()
                        .map(|g| g.permission_denied)
                        .unwrap_or(0);
                    observe(writer.preview_snapshot(denied));
                    last_preview_emit = Some(Instant::now());
                }
            }
        }
        // Final provisional snapshot before finish() publishes the generation
        // (the frontend replaces it with verified results once modules run).
        if write_error.is_none() && observer.is_some() {
            let _ = &last_preview_emit;
        }
        let stats = handle.join().unwrap_or_default();
        let error_summary = errors
            .lock()
            .map(|g| g.clone())
            .unwrap_or_default();
        let excluded = excluded_counter.load(Ordering::Relaxed);
        (stats, error_summary, excluded, write_error)
    });
    if let Some(err) = write_error {
        writer.rollback();
        return Err(err);
    }
    if stats.cancelled || cancel.map(|f| f()).unwrap_or(false) {
        writer.rollback();
        return Err(IndexError::Busy("cancelled".to_string()));
    }
    writer.counters.errors = stats.errors.max(
        error_summary.permission_denied + error_summary.not_found + error_summary.other,
    );
    if let Some(observe) = observer {
        if !stats.cancelled {
            observe(writer.preview_snapshot(error_summary.permission_denied));
        }
    }
    let walk_summary = WalkSummary::from_stats(&stats);
    let summary_for_coverage = error_summary.clone();
    // Build the real coverage record before finish so it is committed in the
    // same transaction as the generation it describes.
    let coverage = build_coverage_record(
        spec,
        coverage_ctx,
        &walk_summary,
        &summary_for_coverage,
        excluded_count,
        0,
        "completed",
    );
    let coverage_json = {
        // Caller-provided metadata is preserved, but measured fields always
        // win so a caller can never forge a "complete" coverage record.
        let mut merged = serde_json::from_str::<serde_json::Value>(coverage_json)
            .ok()
            .and_then(|v| v.as_object().cloned())
            .unwrap_or_default();
        if let Ok(serde_json::Value::Object(measured)) = serde_json::to_value(&coverage) {
            for (k, v) in measured {
                merged.insert(k, v);
            }
        }
        serde_json::Value::Object(merged).to_string()
    };
    let mut report = writer.finish(&coverage_json, cursor)?;
    report.walk = walk_summary;
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    report.db_bytes = db.size_on_disk();
    Ok(report)
}

#[allow(clippy::too_many_arguments)]
fn build_coverage_record(
    spec: &ScopeSpec,
    ctx: &CoverageContext,
    walk: &WalkSummary,
    errors: &ErrorSummary,
    excluded_count: u64,
    unique_file_objects: u64,
    state: &str,
) -> CoverageRecord {
    let root = spec.root.to_string_lossy().into_owned();
    let mut partial_reasons: Vec<String> = Vec::new();
    let recorded_errors =
        errors.permission_denied + errors.not_found + errors.other;
    if errors.permission_denied > 0 {
        partial_reasons.push("permission_denied".to_string());
    }
    if errors.not_found > 0 {
        partial_reasons.push("not_found_during_scan".to_string());
    }
    if errors.other > 0 {
        partial_reasons.push("metadata_enumeration_failed".to_string());
    }
    // Some error kinds (e.g. a root that could not be opened at all) are
    // counted by the walker before any per-worker sink exists; never report
    // complete coverage when the walker saw errors.
    let walker_only_errors = walk.errors.saturating_sub(recorded_errors);
    if walker_only_errors > 0 {
        partial_reasons.push("enumeration_errors_recorded_by_walker".to_string());
    }
    if state == "cancelled" {
        partial_reasons.push("scan_cancelled".to_string());
    }
    let complete = partial_reasons.is_empty() && state == "completed";
    let coverage_state = if state == "cancelled" {
        "cancelled"
    } else if complete {
        "complete"
    } else {
        "partial"
    };
    CoverageRecord {
        requested_scope: if ctx.scope_kind.is_empty() {
            "unknown".to_string()
        } else {
            ctx.scope_kind.clone()
        },
        scope_kind: ctx.scope_kind.clone(),
        effective_roots: vec![root.clone()],
        completed_roots: if complete { vec![root.clone()] } else { Vec::new() },
        partial_roots: if complete { Vec::new() } else { vec![root] },
        volume_ids: ctx.volume_ids.clone(),
        exclusions: ctx.exclusions.clone(),
        enumerated_directories: walk.dirs_enumerated,
        observed_entries: walk.entries,
        observed_files: walk.files,
        unique_file_objects,
        observed_symlinks: walk.symlinks,
        observed_other: walk.other,
        permission_denied: errors.permission_denied,
        metadata_failed: errors.other,
        enumeration_failed: errors.not_found.saturating_add(walker_only_errors),
        excluded_count,
        protected_count: 0,
        cloud_placeholder_count: errors.cloud_placeholders,
        unsupported_count: walk.bulk_fallback_dirs,
        unknown_count: errors.not_found.saturating_add(errors.other).saturating_add(walker_only_errors),
        duplicate_dirs_skipped: walk.duplicate_dirs_skipped,
        bulk_fallback_dirs: walk.bulk_fallback_dirs,
        coverage_state: coverage_state.to_string(),
        partial_reasons,
        error_samples: errors.samples.clone(),
    }
}

impl WalkSummary {
    fn from_stats(s: &InventoryStats) -> Self {
        WalkSummary {
            dirs_enumerated: s.dirs_enumerated,
            entries: s.entries,
            files: s.files,
            dirs: s.dirs,
            symlinks: s.symlinks,
            other: s.other,
            errors: s.errors,
            bulk_calls: s.bulk_calls,
            metadata_calls: s.metadata_calls,
            metadata_backfills: s.metadata_backfills,
            bulk_fallback_dirs: s.bulk_fallback_dirs,
            duplicate_dirs_skipped: s.duplicate_dirs_skipped,
            used_bulk: s.used_bulk,
            clone_attrs: s.clone_attrs,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncRequest {
    pub scope: ScopeSpec,
    /// Force a full rebuild even when a valid index exists.
    pub full_rebuild: bool,
    /// Dirty directory hints from events / manual refresh.
    pub dirty: Vec<DirtyDir>,
    /// True when event continuity was lost (journal wrap, dropped events,
    /// volume remount, cursor mismatch): must rebuild rather than apply hints.
    pub events_lost: bool,
    pub coverage_json: String,
    pub cursor: Option<CursorUpdate>,
    pub concurrency: usize,
    /// Paths excluded from indexing and incremental refresh (application data,
    /// quarantine, index database itself, user scope exclusions).
    #[serde(default)]
    pub exclude_paths: Vec<PathBuf>,
    /// Scope metadata used to build the persisted coverage record.
    #[serde(default)]
    pub coverage_context: CoverageContext,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncOutcome {
    /// "full" or "incremental"
    pub mode: String,
    pub generation: i64,
    pub elapsed_ms: u64,
    pub accounting: AccountingSummary,
    pub full: Option<BuildReport>,
    pub incremental: Option<IncrementalReport>,
    pub fell_back_to_full: bool,
    pub fallback_reason: Option<String>,
    /// Real coverage record for the published generation (R9-040).
    #[serde(default)]
    pub coverage: Option<CoverageRecord>,
    /// Native walk counters when this outcome performed a full build.
    #[serde(default)]
    pub walk: Option<WalkSummary>,
}

/// Synchronize one scope: incrementally when a valid index and event hints are
/// available, otherwise (and on any consistency failure) via a full rebuild.
pub fn sync_scope(
    db: &mut IndexDb,
    req: &SyncRequest,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
) -> Result<SyncOutcome> {
    sync_scope_with_observer(db, req, cancel, None)
}

/// Like [`sync_scope`], but invokes `observer` with bounded provisional
/// previews while a full rebuild is streaming entries. Incremental syncs are
/// fast and emit no previews.
pub fn sync_scope_with_observer(
    db: &mut IndexDb,
    req: &SyncRequest,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
    observer: Option<PreviewObserver<'_>>,
) -> Result<SyncOutcome> {
    let started = Instant::now();
    let scope = req.scope.scope_fingerprint.clone();
    // Legacy (schema v1/v2) indexes have no persisted coverage record; force
    // one calibration full walk so coverage is never assumed from "no info".
    let has_coverage = load_coverage(&db.conn, &scope).is_some();
    let incremental_ok = !req.full_rebuild && !req.events_lost && has_coverage;
    if incremental_ok && !req.dirty.is_empty() {
        match crate::incremental::refresh_scope_with_excludes(
            db,
            &scope,
            &req.dirty,
            cancel,
            req.cursor.clone(),
            req.exclude_paths.clone(),
        ) {
            Ok(report) if !report.requires_full_rescan => {
                let acct = summary(&db.conn, &scope)?.unwrap_or_default();
                let coverage =
                    apply_incremental_coverage(load_coverage(&db.conn, &scope), &report);
                return Ok(SyncOutcome {
                    mode: "incremental".to_string(),
                    generation: report.generation,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    accounting: acct,
                    full: None,
                    incremental: Some(report),
                    fell_back_to_full: false,
                    fallback_reason: None,
                    coverage,
                    walk: None,
                });
            }
            Ok(report) => {
                let reason = report.reason.clone().unwrap_or_else(|| "incremental_requires_full".to_string());
                let full = build_full_index_with_coverage_observer(
                    db,
                    &req.scope,
                    req.concurrency.max(1),
                    cancel,
                    &req.coverage_json,
                    req.cursor.clone(),
                    &req.exclude_paths,
                    &req.coverage_context,
                    observer,
                )?;
                let coverage = load_coverage(&db.conn, &scope);
                let walk = Some(full.walk.clone());
                return Ok(SyncOutcome {
                    mode: "full".to_string(),
                    generation: full.generation,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    accounting: full.accounting.clone(),
                    full: Some(full),
                    incremental: Some(report),
                    fell_back_to_full: true,
                    fallback_reason: Some(reason),
                    coverage,
                    walk,
                });
            }
            Err(e) if can_fallback(&e) => {
                let reason = e.to_string();
                let full = build_full_index_with_coverage_observer(
                    db,
                    &req.scope,
                    req.concurrency.max(1),
                    cancel,
                    &req.coverage_json,
                    req.cursor.clone(),
                    &req.exclude_paths,
                    &req.coverage_context,
                    observer,
                )?;
                let coverage = load_coverage(&db.conn, &scope);
                let walk = Some(full.walk.clone());
                return Ok(SyncOutcome {
                    mode: "full".to_string(),
                    generation: full.generation,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    accounting: full.accounting.clone(),
                    full: Some(full),
                    incremental: None,
                    fell_back_to_full: true,
                    fallback_reason: Some(reason),
                    coverage,
                    walk,
                });
            }
            Err(e) => return Err(e),
        }
    }
    if incremental_ok && req.dirty.is_empty() {
        // No-change recheck on an existing scope is a cheap incremental pass
        // that only validates volume identity and refreshes the cursor.
        if let Ok(report) = crate::incremental::refresh_scope_with_excludes(
            db,
            &scope,
            &[],
            cancel,
            req.cursor.clone(),
            req.exclude_paths.clone(),
        ) {
            if !report.requires_full_rescan {
                let acct = summary(&db.conn, &scope)?.unwrap_or_default();
                let coverage =
                    apply_incremental_coverage(load_coverage(&db.conn, &scope), &report);
                return Ok(SyncOutcome {
                    mode: "incremental".to_string(),
                    generation: report.generation,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    accounting: acct,
                    full: None,
                    incremental: Some(report),
                    fell_back_to_full: false,
                    fallback_reason: None,
                    coverage,
                    walk: None,
                });
            }
        }
    }
    let full = build_full_index_with_coverage_observer(
        db,
        &req.scope,
        req.concurrency.max(1),
        cancel,
        &req.coverage_json,
        req.cursor.clone(),
        &req.exclude_paths,
        &req.coverage_context,
        observer,
    )?;
    let coverage = load_coverage(&db.conn, &scope);
    let walk = Some(full.walk.clone());
    Ok(SyncOutcome {
        mode: "full".to_string(),
        generation: full.generation,
        elapsed_ms: started.elapsed().as_millis() as u64,
        accounting: full.accounting.clone(),
        full: Some(full),
        incremental: None,
        fell_back_to_full: req.full_rebuild || req.events_lost || !has_coverage,
        fallback_reason: if req.full_rebuild {
            Some("full_rebuild_requested".to_string())
        } else if req.events_lost {
            Some("events_lost_or_cursor_invalid".to_string())
        } else if !has_coverage {
            Some("coverage_missing_recalibration".to_string())
        } else {
            None
        },
        coverage,
        walk,
    })
}

/// Reflect an incremental refresh's unreadable directories in the coverage
/// record so a partial refresh is never reported as complete (R9-039).
fn apply_incremental_coverage(
    mut cov: Option<CoverageRecord>,
    report: &IncrementalReport,
) -> Option<CoverageRecord> {
    let record = cov.as_mut()?;
    if report.unreadable_dirs > 0 {
        if !record
            .partial_reasons
            .iter()
            .any(|r| r == "incremental_unreadable_dirs")
        {
            record
                .partial_reasons
                .push("incremental_unreadable_dirs".to_string());
        }
        if record.coverage_state == "complete" {
            record.coverage_state = "partial".to_string();
        }
        if record.partial_roots.is_empty() {
            record.partial_roots = record.effective_roots.clone();
            record.completed_roots.clear();
        }
    }
    cov
}

/// Load the persisted coverage record of the scope's active generation.
pub fn load_coverage(conn: &rusqlite::Connection, scope: &str) -> Option<CoverageRecord> {
    let active: i64 = conn
        .query_row(
            "SELECT active_generation FROM index_scopes WHERE scope_fingerprint = ?1",
            [scope],
            |r| r.get(0),
        )
        .ok()?;
    if active <= 0 {
        return None;
    }
    let raw: Option<String> = conn
        .query_row(
            "SELECT coverage_json FROM index_generations WHERE id = ?1",
            [active],
            |r| r.get(0),
        )
        .ok()?;
    // Incremental generations carry no new enumeration coverage: fall back to
    // the most recent full calibration of the same scope.
    if let Some(record) = raw
        .as_deref()
        .and_then(|r| serde_json::from_str::<CoverageRecord>(r).ok())
    {
        return Some(record);
    }
    let fallback: Option<String> = conn
        .query_row(
            "SELECT coverage_json FROM index_generations
             WHERE scope_fingerprint = ?1 AND status = 'completed'
               AND coverage_json IS NOT NULL AND coverage_json != '{}'
             ORDER BY id DESC LIMIT 1",
            [scope],
            |r| r.get(0),
        )
        .ok();
    fallback
        .as_deref()
        .and_then(|r| serde_json::from_str::<CoverageRecord>(r).ok())
}

fn can_fallback(err: &IndexError) -> bool {
    match err {
        IndexError::Invalid(msg) => {
            msg.contains("no_active_index")
                || msg.contains("volume_changed")
                || msg.contains("root_identity_changed")
        }
        _ => false,
    }
}

/// Convenience wrapper to build an index for a root directory with a
/// deterministic default scope fingerprint.
pub fn build_full_index_for_root(
    db: &mut IndexDb,
    root: &Path,
    concurrency: usize,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
) -> Result<BuildReport> {
    let spec = ScopeSpec::for_root(root);
    build_full_index(db, &spec, concurrency, cancel, "{}", None)
}
