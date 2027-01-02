//! Disk accounting primitives (allocated blocks, hardlink dedupe, symlink 0).
//!
//! All display sizes are `st_blocks * 512` (allocated), never logical size.
//! APFS clones/snapshots cannot be distinguished from stat alone and are
//! documented as an estimation boundary (`clone_uncertain`).

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::Path;

use crate::inventory::{
    walk_inventory, walk_inventory_polled, walk_inventory_serial, EntryKind, InventoryEntry,
    InventoryErrorKind, InventoryOptions, InventorySink, SerialInventoryOptions,
};
use serde::{Deserialize, Serialize};
use crate::platform::{meta_blocks, meta_dev, meta_ino, meta_nlink};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct SizeSummary {
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub files: u64,
    pub symlinks: u64,
    pub hardlinks_deduped: u64,
}

impl SizeSummary {
    pub fn merge(&mut self, other: &SizeSummary) {
        self.allocated_bytes = self.allocated_bytes.saturating_add(other.allocated_bytes);
        self.logical_bytes = self.logical_bytes.saturating_add(other.logical_bytes);
        self.files = self.files.saturating_add(other.files);
        self.symlinks = self.symlinks.saturating_add(other.symlinks);
        self.hardlinks_deduped = self
            .hardlinks_deduped
            .saturating_add(other.hardlinks_deduped);
    }
}

#[derive(Debug, Default)]
pub struct SizeAccumulator {
    seen_inodes: HashSet<(u64, u64, u64)>,
    pub summary: SizeSummary,
}

impl SizeAccumulator {
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a regular file's metadata, deduplicating multi-link inodes so the
    /// same physical blocks are counted once.
    pub fn add_file(&mut self, meta: &fs::Metadata) {
        let key = (meta_dev(meta), 0u64, meta_ino(meta));
        if meta_nlink(meta) > 1 && !self.seen_inodes.insert(key) {
            self.summary.hardlinks_deduped += 1;
            return;
        }
        self.summary.allocated_bytes = self
            .summary
            .allocated_bytes
            .saturating_add(meta_blocks(meta).saturating_mul(512));
        self.summary.logical_bytes = self.summary.logical_bytes.saturating_add(meta.len());
        self.summary.files += 1;
    }

    pub fn add_symlink(&mut self) {
        self.summary.symlinks += 1;
    }

    pub fn merge(&mut self, other: SizeAccumulator) {
        self.summary.merge(&other.summary);
        for key in other.seen_inodes {
            self.seen_inodes.insert(key);
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DirSummary {
    pub size: SizeSummary,
    pub newest_mtime_ms: Option<i64>,
    pub newest_source_mtime_ms: Option<i64>,
    pub error: Option<String>,
}

/// Summarize one directory tree without following symlinks and without
/// crossing into other filesystems. Permission errors are reported as errors,
/// never silently treated as empty.
pub fn summarize_dir(path: &Path, skip: &dyn Fn(&Path) -> bool) -> DirSummary {
    summarize_dir_cancellable(path, skip, None)
}

/// Fast path when no path exclusion filter is needed (skips per-entry path
/// construction). Same semantics as `summarize_dir_cancellable` with `|_| false`.
pub fn summarize_dir_fast(path: &Path) -> DirSummary {
    // No cancellation callback -> safe to use bounded parallel workers.
    let workers = std::thread::available_parallelism()
        .map(|n| n.get().min(4))
        .unwrap_or(1)
        .max(1);
    let opts = InventoryOptions {
        root: path,
        concurrency: workers,
        same_device: true,
        skip: None,
        cancel: None,
        disable_dataless_materialization: true,
        entries_counter: None,
        consumer: crate::access::current_consumer(),
    };
    walk_inventory::<AccountingSink>(&opts).sink.into_summary()
}

/// Cancellable fast summary. Uses the same bounded parallel native walk as
/// the non-cancellable path: cancellation never forces callers back onto the
/// serial fallback.
pub fn summarize_dir_cancellable_fast(
    path: &Path,
    cancel: Option<&dyn Fn() -> bool>,
) -> DirSummary {
    let workers = std::thread::available_parallelism()
        .map(|n| n.get().min(4))
        .unwrap_or(1)
        .max(1);
    let walk = walk_inventory_polled::<AccountingSink, _>(
        path,
        workers,
        true,
        None,
        cancel,
        AccountingSink::default,
    );
    let mut summary = walk.sink.into_summary();
    if walk.stats.cancelled || cancel.map(|f| f()).unwrap_or(false) {
        summary.error = Some("已取消".to_string());
    }
    summary
}

/// Summarize a directory tree with an optional cancellation check. When
/// cancelled, `error` is set to `Some("已取消")` and a partial summary is
/// returned; callers must treat it as aborted, never as a complete size.
pub fn summarize_dir_cancellable(
    path: &Path,
    skip: &dyn Fn(&Path) -> bool,
    cancel: Option<&dyn Fn() -> bool>,
) -> DirSummary {
    let opts = SerialInventoryOptions {
        root: path,
        same_device: true,
        skip: Some(skip),
        cancel,
        disable_dataless_materialization: true,
        entries_counter: None,
        consumer: crate::access::current_consumer(),
    };
    let walk = walk_inventory_serial::<AccountingSink>(&opts);
    walk.sink.into_summary()
}

#[derive(Default)]
struct AccountingSink {
    single_allocated: u64,
    single_logical: u64,
    single_files: u64,
    /// Multi-link files keyed by (dev, ino); merged across workers so the same
    /// file object is never counted twice even if enumerated from two dirs.
    multi: HashMap<(u64, u64, u64), (u64, u64)>,
    multi_occurrences: u64,
    symlinks: u64,
    newest_mtime_ms: Option<i64>,
    error: Option<String>,
}

impl AccountingSink {
    fn into_summary(mut self) -> DirSummary {
        let mut allocated = self.single_allocated;
        let mut logical = self.single_logical;
        let mut files = self.single_files;
        for (alloc, log) in self.multi.values() {
            allocated = allocated.saturating_add(*alloc);
            logical = logical.saturating_add(*log);
            files += 1;
        }
        let hardlinks_deduped = self
            .multi_occurrences
            .saturating_sub(self.multi.len() as u64);
        DirSummary {
            size: SizeSummary {
                allocated_bytes: allocated,
                logical_bytes: logical,
                files,
                symlinks: self.symlinks,
                hardlinks_deduped,
            },
            newest_mtime_ms: self.newest_mtime_ms,
            newest_source_mtime_ms: None,
            error: self.error.take(),
        }
    }
}

impl InventorySink for AccountingSink {
    fn record(&mut self, _parent: &Path, entry: &InventoryEntry<'_>) {
        match entry.kind {
            EntryKind::File => {
                if entry.nlink > 1 {
                    self.multi_occurrences = self.multi_occurrences.saturating_add(1);
                    self.multi
                        .entry((entry.dev, entry.ino_hi, entry.ino))
                        .or_insert((entry.allocated_bytes, entry.logical_bytes));
                } else {
                    self.single_files = self.single_files.saturating_add(1);
                    self.single_allocated =
                        self.single_allocated.saturating_add(entry.allocated_bytes);
                    self.single_logical = self.single_logical.saturating_add(entry.logical_bytes);
                }
                if let Some(ns) = entry.mtime_ns {
                    let ms = ns / 1_000_000;
                    self.newest_mtime_ms = Some(self.newest_mtime_ms.map_or(ms, |cur| cur.max(ms)));
                }
            }
            EntryKind::Symlink => {
                self.symlinks = self.symlinks.saturating_add(1);
            }
            EntryKind::Dir | EntryKind::Other => {}
        }
    }

    fn record_error(&mut self, path: &Path, _kind: InventoryErrorKind, message: &str) {
        if self.error.is_none() {
            self.error = Some(format!("{}: {message}", path.display()));
        }
    }

    fn merge(&mut self, other: Self) {
        self.single_allocated = self.single_allocated.saturating_add(other.single_allocated);
        self.single_logical = self.single_logical.saturating_add(other.single_logical);
        self.single_files = self.single_files.saturating_add(other.single_files);
        self.multi_occurrences = self
            .multi_occurrences
            .saturating_add(other.multi_occurrences);
        for (k, v) in other.multi {
            self.multi.entry(k).or_insert(v);
        }
        self.symlinks = self.symlinks.saturating_add(other.symlinks);
        if let Some(ms) = other.newest_mtime_ms {
            self.newest_mtime_ms = Some(self.newest_mtime_ms.map_or(ms, |cur| cur.max(ms)));
        }
        if self.error.is_none() {
            self.error = other.error;
        }
    }
}

/// Summarize a single regular file; symlinks/non-regular return None.
pub fn stat_file(path: &Path) -> Option<SizeSummary> {
    crate::access::record(crate::access::AccessKind::FileMetadata, 1);
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() {
        return None;
    }
    let mut acc = SizeAccumulator::new();
    acc.add_file(&meta);
    Some(acc.summary)
}


/// Confidence level attached to every accounting figure.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AccountingConfidence {
    /// Every contributing metadata field was observed directly and no
    /// unobservable sharing remains (e.g. no partial clones / external links).
    Observed,
    /// Derived from allocation metadata with some sharing uncertainty
    /// (partial APFS clones, unknown allocation sizes, unverified links).
    Estimated,
    /// Metadata missing or unsupported; not usable as a release figure.
    Unknown,
}

impl AccountingConfidence {
    pub fn as_str(self) -> &'static str {
        match self {
            AccountingConfidence::Observed => "observed",
            AccountingConfidence::Estimated => "estimated",
            AccountingConfidence::Unknown => "unknown",
        }
    }
}

/// Version of the `AccountingSummary` contract. Stored alongside the JSON in
/// `index_accounting.summary_json`; any mismatch is treated as invalid cache
/// and recomputed instead of being reinterpreted under new semantics.
pub const ACCOUNTING_CONTRACT_VERSION: u32 = 2;

/// Unified, self-describing space accounting.
///
/// Field semantics (single source of truth for every consumer):
/// - `accounting_version`: contract version. Old/absent versions are never
///   trusted under the current field meanings.
/// - `logical_bytes`: sum of logical file lengths (excludes symlinks).
/// - `attributed_bytes`: naive sum of per-path allocated sizes (hard links and
///   clones counted once per directory entry). Useful for "size on disk as
///   seen from a path", never for physical volume totals.
/// - `allocated_bytes`: deduplicated physical allocation estimate inside this
///   scope (hard links by `(dev, ino)`, full APFS clones by `(dev, clone_id)`).
/// - `shared_bytes`: physical allocation belonging to objects that share
///   blocks (hard links, APFS full clones, or reported may-share files).
/// - `unknown_bytes`: allocation that cannot be proven (allocation unknown or
///   partial clone sharing not exposed by the filesystem).
/// - `eligible_bytes` / `recommended_bytes`: business layer only, after
///   protection and rule checks; never inferred from directory names.
/// - `selected_bytes`: business layer only, bytes in the current selection.
/// - `estimated_physical_releasable_bytes`: physical-layer estimate assuming
///   the entire scope were removed (`allocated_bytes` minus bytes that remain
///   referenced outside this scope, minus unknown/still-shared bytes). It is
///   NOT a cleanup recommendation and must not be shown as user-reclaimable
///   space. Reclaimable business estimates live on the candidate/selection
///   layer (`CandidateAccounting` / `GlobalAccounting`).
/// - `quarantined_bytes`: bytes moved to quarantine by execution.
/// - `purged_bytes`: bytes permanently deleted by execution.
/// - `observed_volume_delta_bytes`: measured volume free-space delta after
///   an operation (may be influenced by unrelated background activity).
///
/// Additivity: only `allocated_bytes` with the same scope/volume is a
/// physical total; `attributed_bytes` and per-module numbers must be deduped
/// through file object identity before summing.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountingSummary {
    #[serde(default)]
    pub accounting_version: u32,
    pub logical_bytes: u64,
    pub attributed_bytes: u64,
    pub allocated_bytes: u64,
    pub shared_bytes: u64,
    pub unknown_bytes: u64,
    pub eligible_bytes: u64,
    pub recommended_bytes: u64,
    pub selected_bytes: u64,
    pub estimated_physical_releasable_bytes: u64,
    pub quarantined_bytes: u64,
    pub purged_bytes: u64,
    pub observed_volume_delta_bytes: Option<i64>,
    pub confidence: String,
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    pub hardlinks_deduped: u64,
    pub clone_aliases: u64,
    pub symlinks_bytes: u64,
}

impl Default for AccountingSummary {
    fn default() -> Self {
        Self {
            accounting_version: ACCOUNTING_CONTRACT_VERSION,
            logical_bytes: 0,
            attributed_bytes: 0,
            allocated_bytes: 0,
            shared_bytes: 0,
            unknown_bytes: 0,
            eligible_bytes: 0,
            recommended_bytes: 0,
            selected_bytes: 0,
            estimated_physical_releasable_bytes: 0,
            quarantined_bytes: 0,
            purged_bytes: 0,
            observed_volume_delta_bytes: None,
            confidence: String::new(),
            files: 0,
            dirs: 0,
            symlinks: 0,
            hardlinks_deduped: 0,
            clone_aliases: 0,
            symlinks_bytes: 0,
        }
    }
}

impl AccountingSummary {
    /// Parse a persisted summary only when it carries the current contract
    /// version. Old JSON without a version, or JSON written by another
    /// version, returns `None` so callers recompute from the index tables.
    pub fn from_json_checked(json: &str) -> Option<Self> {
        let parsed = serde_json::from_str::<Self>(json).ok()?;
        (parsed.accounting_version == ACCOUNTING_CONTRACT_VERSION).then_some(parsed)
    }

    pub fn add_quarantined(&mut self, bytes: u64) {
        self.quarantined_bytes = self.quarantined_bytes.saturating_add(bytes);
    }

    pub fn add_purged(&mut self, bytes: u64) {
        self.purged_bytes = self.purged_bytes.saturating_add(bytes);
    }

    pub fn set_business(
        &mut self,
        eligible_bytes: u64,
        recommended_bytes: u64,
    ) {
        self.eligible_bytes = eligible_bytes;
        self.recommended_bytes = recommended_bytes;
    }

    pub fn set_selected(&mut self, selected_bytes: u64) {
        self.selected_bytes = selected_bytes;
    }

    pub fn observe_volume_delta(&mut self, before: Option<u64>, after: Option<u64>) {
        self.observed_volume_delta_bytes = match (before, after) {
            (Some(b), Some(a)) => Some(a as i64 - b as i64),
            _ => None,
        };
    }
}

#[derive(Debug, Default)]
struct ObjectAgg {
    logical: u64,
    allocated: u64,
    allocated_known: bool,
    nlink: u64,
    nlink_known: bool,
    occurrences: u64,
    clone_id: u64,
    clone_ref_count: u32,
    clone_known: bool,
    ext_flags: u64,
}

impl ObjectAgg {
    fn shares_all_clone(&self) -> bool {
        self.clone_known
            && self.ext_flags & crate::inventory::EF_SHARES_ALL_BLOCKS != 0
            && self.clone_ref_count > 1
    }

    fn maybe_partial_shared(&self) -> bool {
        self.clone_known
            && self.ext_flags & crate::inventory::EF_MAY_SHARE_BLOCKS != 0
            && !self.shares_all_clone()
    }
}

/// Accumulates a unified AccountingSummary from inventory entries.
#[derive(Debug, Default)]
pub struct UnifiedAccountingSink {
    objects: HashMap<(u64, u64, u64), ObjectAgg>,
    anonymous_logical: u64,
    anonymous_allocated: u64,
    anonymous_allocated_known: bool,
    anonymous_unknown: u64,
    anonymous_files: u64,
    anonymous_link_ok: bool,
    files: u64,
    dirs: u64,
    symlinks: u64,
    attributed_bytes: u64,
    errors: u64,
}

impl InventorySink for UnifiedAccountingSink {
    fn record(&mut self, _parent: &Path, entry: &InventoryEntry<'_>) {
        match entry.kind {
            EntryKind::File => {
                self.files = self.files.saturating_add(1);
                self.attributed_bytes = self
                    .attributed_bytes
                    .saturating_add(if entry.allocated_known { entry.allocated_bytes } else { 0 });
                if !entry.identity_known {
                    if self.anonymous_files == 0 {
                        self.anonymous_allocated_known = entry.allocated_known;
                        self.anonymous_link_ok =
                            entry.nlink_known && entry.nlink <= 1;
                    } else {
                        self.anonymous_allocated_known &= entry.allocated_known;
                        self.anonymous_link_ok &=
                            entry.nlink_known && entry.nlink <= 1;
                    }
                    self.anonymous_files = self.anonymous_files.saturating_add(1);
                    self.anonymous_logical = self.anonymous_logical.saturating_add(entry.logical_bytes);
                    self.anonymous_allocated =
                        self.anonymous_allocated.saturating_add(entry.allocated_bytes);
                    if !entry.allocated_known {
                        self.anonymous_unknown = self.anonymous_unknown.saturating_add(entry.logical_bytes);
                    }
                    return;
                }
                let key = (entry.dev, entry.ino_hi, entry.ino);
                let agg = self.objects.entry(key).or_insert_with(|| ObjectAgg {
                    logical: entry.logical_bytes,
                    allocated: entry.allocated_bytes,
                    allocated_known: entry.allocated_known,
                    nlink: entry.nlink,
                    nlink_known: entry.nlink_known,
                    occurrences: 0,
                    clone_id: entry.clone_id,
                    clone_ref_count: entry.clone_ref_count,
                    clone_known: entry.clone_known,
                    ext_flags: entry.ext_flags,
                });
                agg.occurrences = agg.occurrences.saturating_add(1);
                agg.nlink_known &= entry.nlink_known;
                if !entry.clone_known {
                    agg.clone_known = false;
                } else if agg.clone_id == 0 {
                    agg.clone_id = entry.clone_id;
                    agg.clone_ref_count = entry.clone_ref_count;
                    agg.ext_flags = entry.ext_flags;
                }
                if !entry.allocated_known {
                    agg.allocated_known = false;
                }
            }
            EntryKind::Dir => self.dirs = self.dirs.saturating_add(1),
            EntryKind::Symlink => self.symlinks = self.symlinks.saturating_add(1),
            EntryKind::Other => {}
        }
    }

    fn record_error(&mut self, _path: &Path, _kind: InventoryErrorKind, _message: &str) {
        self.errors = self.errors.saturating_add(1);
    }

    fn merge(&mut self, other: Self) {
        self.files = self.files.saturating_add(other.files);
        self.dirs = self.dirs.saturating_add(other.dirs);
        self.symlinks = self.symlinks.saturating_add(other.symlinks);
        self.attributed_bytes = self.attributed_bytes.saturating_add(other.attributed_bytes);
        self.anonymous_logical = self.anonymous_logical.saturating_add(other.anonymous_logical);
        self.anonymous_allocated = self
            .anonymous_allocated
            .saturating_add(other.anonymous_allocated);
        if self.anonymous_files == 0 {
            self.anonymous_allocated_known = other.anonymous_allocated_known;
            self.anonymous_link_ok = other.anonymous_link_ok;
        } else if other.anonymous_files > 0 {
            self.anonymous_allocated_known &= other.anonymous_allocated_known;
            self.anonymous_link_ok &= other.anonymous_link_ok;
        }
        self.anonymous_unknown = self.anonymous_unknown.saturating_add(other.anonymous_unknown);
        self.anonymous_files = self.anonymous_files.saturating_add(other.anonymous_files);
        self.errors = self.errors.saturating_add(other.errors);
        for (key, o) in other.objects {
            match self.objects.entry(key) {
                std::collections::hash_map::Entry::Vacant(v) => {
                    v.insert(o);
                }
                std::collections::hash_map::Entry::Occupied(mut e) => {
                    let agg = e.get_mut();
                    agg.occurrences = agg.occurrences.saturating_add(o.occurrences);
                    agg.allocated_known &= o.allocated_known;
                    agg.nlink_known &= o.nlink_known;
                    agg.clone_known &= o.clone_known;
                }
            }
        }
    }
}

impl UnifiedAccountingSink {
    pub fn into_summary(self) -> AccountingSummary {
        let mut logical = self.anonymous_logical;
        let mut allocated = if self.anonymous_allocated_known {
            self.anonymous_allocated
        } else {
            0
        };
        let mut shared = 0u64;
        let mut unknown = self.anonymous_unknown;
        let files = self.files;
        let mut hardlinks_deduped = 0u64;
        let mut clone_aliases = 0u64;
        let mut reclaimable = 0u64;
        let mut estimated = self.anonymous_files > 0 && !self.anonymous_allocated_known;
        if self.anonymous_files > 0 && self.anonymous_allocated_known {
            if self.anonymous_link_ok {
                reclaimable = reclaimable.saturating_add(self.anonymous_allocated);
            } else {
                estimated = true;
            }
        }
        // Clone groups: physical allocation counted once per clone_id.
        let mut clone_groups: HashMap<(u64, u64, u64), (u64, u32, u64, u64, bool)> = HashMap::new();
        for (key, agg) in &self.objects {
            logical = logical.saturating_add(agg.logical);
            if !agg.allocated_known {
                unknown = unknown.saturating_add(agg.logical);
                estimated = true;
                continue;
            }
            if agg.shares_all_clone() {
                let g = clone_groups
                    .entry((key.0, key.1, agg.clone_id))
                    .or_insert((agg.allocated, agg.clone_ref_count, 0, 0, true));
                g.2 = g.2.saturating_add(1); // distinct inodes in group
                g.3 = g.3.saturating_add(agg.occurrences);
                g.4 &= agg.nlink_known;
                if agg.occurrences > 1 {
                    hardlinks_deduped = hardlinks_deduped.saturating_add(agg.occurrences - 1);
                }
                continue;
            }
            allocated = allocated.saturating_add(agg.allocated);
            if agg.maybe_partial_shared() {
                unknown = unknown.saturating_add(agg.allocated);
                shared = shared.saturating_add(agg.allocated);
                estimated = true;
            } else if !agg.nlink_known {
                // Link count unavailable: allocation is known but reclaimability
                // and possible external sharing cannot be proven.
                if agg.occurrences > 1 {
                    shared = shared.saturating_add(agg.allocated);
                    hardlinks_deduped = hardlinks_deduped.saturating_add(agg.occurrences - 1);
                }
                estimated = true;
            } else if agg.nlink > 1 || agg.occurrences > 1 {
                shared = shared.saturating_add(agg.allocated);
                if agg.occurrences > 1 {
                    hardlinks_deduped = hardlinks_deduped.saturating_add(agg.occurrences - 1);
                }
                if agg.occurrences >= agg.nlink {
                    // All hard links to this object are inside the scope.
                    reclaimable = reclaimable.saturating_add(agg.allocated);
                }
            } else {
                reclaimable = reclaimable.saturating_add(agg.allocated);
            }
        }
        for (_, (alloc, refcnt, distinct, occurrences, nlink_known)) in &clone_groups {
            allocated = allocated.saturating_add(*alloc);
            clone_aliases = clone_aliases.saturating_add(distinct.saturating_sub(1));
            if *refcnt > 1 || *distinct > 1 || *occurrences > 1 {
                shared = shared.saturating_add(*alloc);
            }
            if !*nlink_known {
                estimated = true;
            } else if *distinct >= *refcnt as u64 {
                // All full clones of this data stream are inside the scope.
                reclaimable = reclaimable.saturating_add(*alloc);
            } else {
                estimated = true;
            }
        }
        if unknown > 0 {
            estimated = true;
        }
        // Unknown bytes can never be claimed as reclaimable.
        reclaimable = reclaimable.saturating_sub(unknown.min(reclaimable));
        let confidence = if self.files == 0 && self.errors > 0 {
            AccountingConfidence::Unknown
        } else if estimated || self.errors > 0 {
            AccountingConfidence::Estimated
        } else {
            AccountingConfidence::Observed
        };
        AccountingSummary {
            accounting_version: ACCOUNTING_CONTRACT_VERSION,
            logical_bytes: logical,
            attributed_bytes: self.attributed_bytes,
            allocated_bytes: allocated,
            shared_bytes: shared,
            unknown_bytes: unknown,
            eligible_bytes: 0,
            recommended_bytes: 0,
            selected_bytes: 0,
            estimated_physical_releasable_bytes: reclaimable,
            quarantined_bytes: 0,
            purged_bytes: 0,
            observed_volume_delta_bytes: None,
            confidence: confidence.as_str().to_string(),
            files,
            dirs: self.dirs,
            symlinks: self.symlinks,
            hardlinks_deduped,
            clone_aliases,
            symlinks_bytes: 0,
        }
    }
}

/// Walk one tree and return the unified accounting summary. Uses the bounded
/// parallel native enumerator, including when a cancel callback is supplied.
pub fn walk_accounting(
    path: &Path,
    concurrency: usize,
    cancel: Option<&dyn Fn() -> bool>,
) -> (AccountingSummary, crate::inventory::InventoryStats) {
    let walk = walk_inventory_polled::<UnifiedAccountingSink, _>(
        path,
        concurrency.max(1),
        true,
        None,
        cancel,
        UnifiedAccountingSink::default,
    );
    let mut summary = walk.sink.into_summary();
    if walk.stats.cancelled && summary.confidence != "unknown" {
        summary.confidence = "estimated".to_string();
    }
    (summary, walk.stats)
}

/// Observe available bytes on the volume containing `path` (best-effort).
#[allow(unsafe_code)]
pub fn available_bytes(path: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = CString::new(path.as_os_str().as_bytes()).ok()?;
        let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
        let rc = unsafe { libc::statvfs(c.as_ptr(), &mut st) };
        if rc == 0 {
            let bsize = if st.f_frsize > 0 { st.f_frsize as u64 } else { st.f_bsize as u64 };
            Some((st.f_bavail as u64).saturating_mul(bsize))
        } else {
            None
        }
    }
    #[cfg(not(unix))]
    {
        let _ = path;
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;
    use tempfile::TempDir;

    fn base(tmp: &TempDir) -> std::path::PathBuf {
        fs::canonicalize(tmp.path()).unwrap()
    }

    #[test]
    fn hardlinks_are_counted_once_and_symlinks_are_zero() {
        let tmp = TempDir::new().unwrap();
        let root = base(&tmp);
        let dir = root.join("d");
        fs::create_dir_all(&dir).unwrap();
        fs::write(dir.join("a.bin"), vec![1u8; 4096]).unwrap();
        fs::hard_link(dir.join("a.bin"), dir.join("b.bin")).unwrap();
        let outside = root.join("outside.bin");
        fs::write(&outside, vec![2u8; 8192]).unwrap();
        symlink(&outside, dir.join("link.bin")).unwrap();

        let summary = summarize_dir_fast(&dir);
        assert!(summary.error.is_none());
        assert_eq!(
            summary.size.files, 1,
            "hardlink duplicate is not a second file"
        );
        assert_eq!(summary.size.hardlinks_deduped, 1);
        assert_eq!(summary.size.symlinks, 1);
        assert!(summary.size.allocated_bytes >= 4096);
        assert!(
            summary.size.allocated_bytes < 12288,
            "symlink target must not be counted"
        );
    }

    #[test]
    fn sparse_file_uses_allocated_blocks_not_logical_size() {
        let tmp = TempDir::new().unwrap();
        let root = base(&tmp);
        let file = root.join("sparse.bin");
        fs::File::create(&file)
            .unwrap()
            .set_len(16 * 1024 * 1024)
            .unwrap();
        let summary = stat_file(&file).unwrap();
        assert_eq!(summary.logical_bytes, 16 * 1024 * 1024);
        assert!(summary.allocated_bytes < summary.logical_bytes);
        assert_eq!(summary.files, 1);
    }

    fn entry<'a>(name: &'a std::ffi::OsStr, kind: EntryKind, ino: u64, nlink: u64, logical: u64, allocated: u64) -> InventoryEntry<'a> {
        InventoryEntry {
            name,
            kind,
            dev: 1,
            ino,
            ino_hi: 0,
            identity_known: ino != 0,
            nlink,
            nlink_known: true,
            logical_bytes: logical,
            allocated_bytes: allocated,
            allocated_known: true,
            mtime_ns: Some(0),
            ctime_ns: Some(0),
            flags: 0,
            dataless: false,
            clone_id: 0,
            clone_known: false,
            clone_ref_count: 0,
            ext_flags: 0,
        }
    }

    #[test]
    fn unified_accounting_dedupes_hardlinks_and_clones() {
        let tmp = TempDir::new().unwrap();
        let root = base(&tmp);
        let dir = root.join("scope");
        fs::create_dir_all(&dir).unwrap();
        let a = dir.join("a.bin");
        fs::write(&a, vec![3u8; 1024 * 1024]).unwrap();
        fs::hard_link(&a, dir.join("a-hard.bin")).unwrap();
        let clone = dir.join("a-clone.bin");
        let mut cloned = false;
        #[cfg(target_os = "macos")]
        {
            if crate::inventory::macos_test_clonefile(&a, &clone).is_ok() {
                cloned = true;
            }
        }
        let (summary, stats) = walk_accounting(&dir, 4, None);
        assert!(!stats.cancelled);
        assert_eq!(summary.files, if cloned { 3 } else { 2 });
        assert!(summary.hardlinks_deduped >= 1);
        assert!(summary.shared_bytes > 0);
        // Physical allocation counts the object once, not once per alias.
        assert!(summary.allocated_bytes < summary.attributed_bytes);
        if cloned {
            assert_eq!(summary.clone_aliases, 1);
            assert_eq!(summary.confidence, "observed");
            // Both distinct inodes and all clone refs are inside the scope, and
            // both hard links are inside, so the physical bytes are reclaimable.
            assert_eq!(summary.estimated_physical_releasable_bytes, summary.allocated_bytes);
        } else {
            assert_eq!(summary.confidence, "observed");
        }
    }

    #[test]
    fn external_hardlink_is_shared_and_not_reclaimable() {
        let tmp = TempDir::new().unwrap();
        let root = base(&tmp);
        let dir = root.join("scope");
        fs::create_dir_all(&dir).unwrap();
        let inside = dir.join("inside.bin");
        fs::write(&inside, vec![5u8; 512 * 1024]).unwrap();
        fs::hard_link(&inside, root.join("outside.bin")).unwrap();
        let (summary, _) = walk_accounting(&dir, 2, None);
        assert_eq!(summary.files, 1);
        assert!(summary.shared_bytes > 0);
        assert_eq!(summary.estimated_physical_releasable_bytes, 0);
    }

    #[test]
    fn unknown_allocation_and_partial_clone_are_not_claimed_reclaimable() {
        use std::ffi::OsStr;
        let mut sink = UnifiedAccountingSink::default();
        let mut e = entry(OsStr::new("unknown.bin"), EntryKind::File, 10, 1, 4096, 0);
        e.allocated_known = false;
        sink.record(Path::new("/x"), &e);
        let mut p = entry(OsStr::new("partial.bin"), EntryKind::File, 11, 1, 8192, 8192);
        p.clone_known = true;
        p.clone_id = 12;
        p.clone_ref_count = 1;
        p.ext_flags = crate::inventory::EF_MAY_SHARE_BLOCKS;
        sink.record(Path::new("/x"), &p);
        let s = sink.into_summary();
        assert!(s.unknown_bytes >= 4096);
        assert_eq!(s.estimated_physical_releasable_bytes, 0);
        assert_eq!(s.confidence, "estimated");
    }

    #[test]
    fn cancellable_fast_uses_parallel_walk_and_cancels() {
        let tmp = TempDir::new().unwrap();
        let root = base(&tmp);
        for d in 0..4 {
            let dir = root.join(format!("d{d}"));
            fs::create_dir_all(&dir).unwrap();
            for f in 0..8 {
                fs::write(dir.join(format!("f{f}.bin")), vec![1u8; 4096]).unwrap();
            }
        }
        let s = summarize_dir_cancellable_fast(&root, None);
        assert!(s.error.is_none());
        assert_eq!(s.size.files, 32);
        let cancelled = summarize_dir_cancellable_fast(&root, Some(&|| true));
        assert_eq!(cancelled.error.as_deref(), Some("已取消"));
    }

    #[test]
    fn available_bytes_reports_volume_capacity() {
        let tmp = TempDir::new().unwrap();
        let bytes = available_bytes(tmp.path()).unwrap_or(0);
        assert!(bytes > 0);
    }

    #[test]
    fn symlink_is_not_followed_by_stat_file() {
        let tmp = TempDir::new().unwrap();
        let root = base(&tmp);
        let real = root.join("real");
        fs::write(&real, vec![0u8; 2048]).unwrap();
        let link = root.join("link");
        symlink(&real, &link).unwrap();
        assert!(stat_file(&link).is_none());
    }

    #[test]
    fn accounting_summary_contract_version_and_old_json_are_not_reinterpreted() {
        let summary = AccountingSummary {
            files: 2,
            allocated_bytes: 4096,
            estimated_physical_releasable_bytes: 4096,
            confidence: "observed".to_string(),
            ..Default::default()
        };
        assert_eq!(summary.accounting_version, ACCOUNTING_CONTRACT_VERSION);
        let json = serde_json::to_string(&summary).unwrap();
        assert!(json.contains(r#""estimatedPhysicalReleasableBytes":4096"#));
        assert!(!json.contains(r#""estimatedReclaimableBytes""#));
        assert_eq!(
            AccountingSummary::from_json_checked(&json)
                .expect("current version parses")
                .estimated_physical_releasable_bytes,
            4096
        );

        // Old v1 JSON: no version, old physical field name, missing new fields.
        let old = r#"{"logicalBytes":4096,"attributedBytes":4096,"allocatedBytes":4096,"sharedBytes":0,"unknownBytes":0,"eligibleBytes":0,"recommendedBytes":0,"estimatedReclaimableBytes":4096,"quarantinedBytes":0,"observedFreeSpaceDeltaBytes":null,"confidence":"observed","files":2,"dirs":0,"symlinks":0,"hardlinksDeduped":0,"cloneAliases":0}"#;
        assert!(
            AccountingSummary::from_json_checked(old).is_none(),
            "old JSON must be invalidated, never read as the new physical field"
        );
        // Future/mixed version is also rejected.
        let mut future = serde_json::to_value(&summary).unwrap();
        future["accountingVersion"] = serde_json::json!(ACCOUNTING_CONTRACT_VERSION + 1);
        assert!(AccountingSummary::from_json_checked(&future.to_string()).is_none());
        // Corrupt/truncated JSON is rejected.
        assert!(AccountingSummary::from_json_checked("{not json").is_none());
        assert!(AccountingSummary::from_json_checked("").is_none());
    }

    #[test]
    fn execution_layer_fields_are_distinct_from_physical_estimate() {
        let mut s = AccountingSummary::default();
        s.set_business(100, 50);
        s.set_selected(40);
        s.add_quarantined(30);
        s.add_purged(10);
        s.observe_volume_delta(Some(1_000), Some(1_040));
        assert_eq!(s.eligible_bytes, 100);
        assert_eq!(s.recommended_bytes, 50);
        assert_eq!(s.selected_bytes, 40);
        assert_eq!(s.quarantined_bytes, 30);
        assert_eq!(s.purged_bytes, 10);
        assert_eq!(s.observed_volume_delta_bytes, Some(40));
        assert_eq!(s.estimated_physical_releasable_bytes, 0);
    }
}
