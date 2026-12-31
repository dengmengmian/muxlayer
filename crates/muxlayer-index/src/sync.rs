//! Full-scan streaming build and full/incremental synchronization entry points.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{sync_channel, SyncSender};
use std::time::Instant;

use serde::{Deserialize, Serialize};

use muxlayer_cleanup::accounting::AccountingSummary;
use muxlayer_cleanup::inventory::{
    walk_inventory_with_sink, DirScanEntry, InventoryEntry, InventoryErrorKind, InventoryOptions,
    InventorySink,
};

use crate::db::IndexDb;
use crate::incremental::{DirtyDir, IncrementalReport};
use crate::query::summary;
use crate::writer::{BuildReport, CursorUpdate, FullScanWriter, ScopeSpec};
use crate::{IndexError, Result};

const CHANNEL_BATCH: usize = 512;
const CHANNEL_DEPTH: usize = 16;

struct ChannelSink {
    parent: Option<PathBuf>,
    buf: Vec<DirScanEntry>,
    tx: Option<SyncSender<(PathBuf, Vec<DirScanEntry>)>>,
}

impl Default for ChannelSink {
    fn default() -> Self {
        Self {
            parent: None,
            buf: Vec::new(),
            tx: None,
        }
    }
}

impl ChannelSink {
    fn new(tx: SyncSender<(PathBuf, Vec<DirScanEntry>)>) -> Self {
        Self {
            parent: None,
            buf: Vec::new(),
            tx: Some(tx),
        }
    }

    fn flush(&mut self) {
        let (Some(tx), Some(parent)) = (self.tx.as_ref(), self.parent.clone()) else {
            return;
        };
        if self.buf.is_empty() {
            return;
        }
        let batch = std::mem::take(&mut self.buf);
        // Blocking send provides backpressure: memory stays bounded even if
        // the SQLite writer is slower than the enumerators.
        let _ = tx.send((parent, batch));
    }
}

impl InventorySink for ChannelSink {
    fn record(&mut self, parent: &Path, entry: &InventoryEntry<'_>) {
        if self.parent.as_deref() != Some(parent) {
            self.flush();
            self.parent = Some(parent.to_path_buf());
        }
        self.buf.push(to_dir_scan_entry(entry));
        if self.buf.len() >= CHANNEL_BATCH {
            self.flush();
        }
    }

    fn record_error(&mut self, _path: &Path, _kind: InventoryErrorKind, _message: &str) {}

    fn merge(&mut self, mut other: Self) {
        self.flush();
        other.flush();
        if !other.buf.is_empty() {
            if let (Some(tx), Some(parent)) = (self.tx.as_ref(), other.parent.clone()) {
                let _ = tx.send((parent, std::mem::take(&mut other.buf)));
            }
        }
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
    let started = Instant::now();
    let mut writer = FullScanWriter::begin(db, spec)?;
    let (tx, rx) = sync_channel::<(PathBuf, Vec<DirScanEntry>)>(CHANNEL_DEPTH);
    let internal_cancel = AtomicBool::new(false);
    let combined = || {
        internal_cancel.load(Ordering::Relaxed) || cancel.map(|f| f()).unwrap_or(false)
    };
    let stats = std::thread::scope(|scope| {
        let root = spec.root.clone();
        let tx_thread = tx.clone();
        let handle = scope.spawn(move || {
            let skip = |p: &Path| exclude_paths.iter().any(|ex| p.starts_with(ex));
            let opts = InventoryOptions {
                root: &root,
                concurrency: concurrency.clamp(1, 8),
                same_device: true,
                skip: if exclude_paths.is_empty() { None } else { Some(&skip) },
                cancel: Some(&combined),
                disable_dataless_materialization: true,
                entries_counter: None,
            };
            let make_sink = {
                let tx = tx_thread;
                move || ChannelSink::new(tx.clone())
            };
            let mut walk = walk_inventory_with_sink::<ChannelSink, _>(&opts, make_sink);
            walk.sink.flush();
            let stats = walk.stats;
            drop(walk);
            stats
        });
        drop(tx);
        let mut write_error: Option<IndexError> = None;
        for (parent, batch) in rx {
            if write_error.is_some() {
                continue; // keep draining so producers unblock
            }
            if let Err(e) = writer.ingest_batch(&parent, &batch) {
                write_error = Some(e);
                internal_cancel.store(true, Ordering::Relaxed);
            }
        }
        let stats = handle.join().unwrap_or_default();
        (stats, write_error)
    });
    let (stats, write_error) = stats;
    if let Some(err) = write_error {
        writer.rollback();
        return Err(err);
    }
    if stats.cancelled || cancel.map(|f| f()).unwrap_or(false) {
        writer.rollback();
        return Err(IndexError::Busy("cancelled".to_string()));
    }
    writer.counters.errors = stats.errors;
    let mut report = writer.finish(coverage_json, cursor)?;
    report.elapsed_ms = started.elapsed().as_millis() as u64;
    report.db_bytes = db.size_on_disk();
    Ok(report)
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
    /// quarantine, index database itself).
    #[serde(default)]
    pub exclude_paths: Vec<PathBuf>,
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
}

/// Synchronize one scope: incrementally when a valid index and event hints are
/// available, otherwise (and on any consistency failure) via a full rebuild.
pub fn sync_scope(
    db: &mut IndexDb,
    req: &SyncRequest,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
) -> Result<SyncOutcome> {
    let started = Instant::now();
    let scope = req.scope.scope_fingerprint.clone();
    if !req.full_rebuild && !req.events_lost && !req.dirty.is_empty() {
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
                return Ok(SyncOutcome {
                    mode: "incremental".to_string(),
                    generation: report.generation,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    accounting: acct,
                    full: None,
                    incremental: Some(report),
                    fell_back_to_full: false,
                    fallback_reason: None,
                });
            }
            Ok(report) => {
                let reason = report.reason.clone().unwrap_or_else(|| "incremental_requires_full".to_string());
                let full = build_full_index_with_excludes(
                    db,
                    &req.scope,
                    req.concurrency.max(1),
                    cancel,
                    &req.coverage_json,
                    req.cursor.clone(),
                    &req.exclude_paths,
                )?;
                return Ok(SyncOutcome {
                    mode: "full".to_string(),
                    generation: full.generation,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    accounting: full.accounting.clone(),
                    full: Some(full),
                    incremental: Some(report),
                    fell_back_to_full: true,
                    fallback_reason: Some(reason),
                });
            }
            Err(e) if can_fallback(&e) => {
                let reason = e.to_string();
                let full = build_full_index_with_excludes(
                    db,
                    &req.scope,
                    req.concurrency.max(1),
                    cancel,
                    &req.coverage_json,
                    req.cursor.clone(),
                    &req.exclude_paths,
                )?;
                return Ok(SyncOutcome {
                    mode: "full".to_string(),
                    generation: full.generation,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    accounting: full.accounting.clone(),
                    full: Some(full),
                    incremental: None,
                    fell_back_to_full: true,
                    fallback_reason: Some(reason),
                });
            }
            Err(e) => return Err(e),
        }
    }
    if !req.full_rebuild && !req.events_lost && req.dirty.is_empty() {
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
                return Ok(SyncOutcome {
                    mode: "incremental".to_string(),
                    generation: report.generation,
                    elapsed_ms: started.elapsed().as_millis() as u64,
                    accounting: acct,
                    full: None,
                    incremental: Some(report),
                    fell_back_to_full: false,
                    fallback_reason: None,
                });
            }
        }
    }
    let full = build_full_index_with_excludes(
        db,
        &req.scope,
        req.concurrency.max(1),
        cancel,
        &req.coverage_json,
        req.cursor.clone(),
        &req.exclude_paths,
    )?;
    Ok(SyncOutcome {
        mode: "full".to_string(),
        generation: full.generation,
        elapsed_ms: started.elapsed().as_millis() as u64,
        accounting: full.accounting.clone(),
        full: Some(full),
        incremental: None,
        fell_back_to_full: req.full_rebuild || req.events_lost,
        fallback_reason: if req.full_rebuild {
            Some("full_rebuild_requested".to_string())
        } else if req.events_lost {
            Some("events_lost_or_cursor_invalid".to_string())
        } else {
            None
        },
    })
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
