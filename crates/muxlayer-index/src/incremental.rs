//! Incremental directory refresh over the persistent index.
//!
//! Events (FSEvents / USN / ReadDirectoryChangesW) are only dirty hints. The
//! engine re-enumerates the affected directory with the native enumerator,
//! diffs it against stored entries, updates file objects and directory
//! aggregates, and commits a new generation atomically. If directory/volume
//! identity or event continuity cannot be proven, callers must fall back to a
//! full rebuild (`requires_full_rescan`).

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::Instant;

use rusqlite::{params, OptionalExtension, Transaction, TransactionBehavior};
use serde::{Deserialize, Serialize};

use muxlayer_cleanup::inventory::{
    scan_directory_native, DirScanEntry, EntryKind, InventoryErrorKind,
};

use crate::db::IndexDb;
use crate::names::{decode_name, encode_name, encode_path};
use crate::query::{load_scope, path_for_dir, resolve_dir_path};
use crate::watcher::RefreshIntent;
use crate::writer::{
    compute_accounting_for_scope, file_object_meta, needs_clone_side_row, now_ms, volume_id_for, CursorUpdate,
    SCANNER_VERSION,
};
use crate::{IndexError, Result};

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ChangeEntry {
    pub path: String,
    /// file | dir | symlink | other
    pub kind: String,
    /// added | updated | removed
    pub change: String,
    pub old_size: Option<u64>,
    pub new_size: Option<u64>,
    pub old_allocated: Option<u64>,
    pub new_allocated: Option<u64>,
    pub identity: Option<String>,
}

/// Bounded description of what an incremental refresh changed. Consumers use
/// it to invalidate only affected business results; `truncated` forces a
/// conservative full re-derivation instead of guessing.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ChangeSet {
    pub added_entries: Vec<ChangeEntry>,
    pub removed_entries: Vec<ChangeEntry>,
    pub updated_entries: Vec<ChangeEntry>,
    pub changed_directories: Vec<PathBuf>,
    pub changed_file_identities: Vec<String>,
    pub truncated: bool,
    /// Aggregate facts about files removed through deleted subtrees so
    /// business modules can decide without forcing a global recompute.
    pub invalidated_subtree_files: u64,
    pub invalidated_subtree_max_file_bytes: u64,
    pub invalidated_subtree_unknown_size: bool,
    pub invalidated_subtrees: Vec<PathBuf>,
    pub previous_generation: i64,
    pub new_generation: i64,
    pub event_cursor: Option<i64>,
}

impl ChangeSet {
    pub fn is_empty(&self) -> bool {
        self.added_entries.is_empty()
            && self.removed_entries.is_empty()
            && self.updated_entries.is_empty()
            && self.invalidated_subtrees.is_empty()
            && self.invalidated_subtree_files == 0
            && self.invalidated_subtree_max_file_bytes == 0
            && !self.invalidated_subtree_unknown_size
    }

    /// Merge another bounded change observation into this set. `limit` caps
    /// each path/entry list; exceeding it marks the merged set truncated so
    /// consumers fall back conservatively instead of losing evidence.
    pub fn merge_bounded(&mut self, other: &Self, limit: usize) {
        if other.is_empty() && !other.truncated {
            return;
        }
        self.truncated |= other.truncated;
        if self.previous_generation == 0
            || (other.previous_generation > 0
                && other.previous_generation < self.previous_generation)
        {
            self.previous_generation = other.previous_generation;
        }
        self.new_generation = self.new_generation.max(other.new_generation);
        self.event_cursor = self.event_cursor.max(other.event_cursor);
        self.invalidated_subtree_files = self
            .invalidated_subtree_files
            .saturating_add(other.invalidated_subtree_files);
        self.invalidated_subtree_max_file_bytes = self
            .invalidated_subtree_max_file_bytes
            .max(other.invalidated_subtree_max_file_bytes);
        self.invalidated_subtree_unknown_size |= other.invalidated_subtree_unknown_size;
        let mut truncated = self.truncated;
        for (dst, src) in [
            (&mut self.added_entries, &other.added_entries),
            (&mut self.removed_entries, &other.removed_entries),
            (&mut self.updated_entries, &other.updated_entries),
        ] {
            for e in src {
                if dst.len() >= limit {
                    truncated = true;
                    break;
                }
                dst.push(e.clone());
            }
        }
        for d in &other.changed_directories {
            if self.changed_directories.len() >= limit {
                truncated = true;
                break;
            }
            if !self.changed_directories.contains(d) {
                self.changed_directories.push(d.clone());
            }
        }
        for id in &other.changed_file_identities {
            if self.changed_file_identities.len() >= limit {
                truncated = true;
                break;
            }
            if !self.changed_file_identities.contains(id) {
                self.changed_file_identities.push(id.clone());
            }
        }
        for p in &other.invalidated_subtrees {
            if self.invalidated_subtrees.len() >= limit {
                truncated = true;
                break;
            }
            if !self.invalidated_subtrees.contains(p) {
                self.invalidated_subtrees.push(p.clone());
            }
        }
        self.truncated = truncated;
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct IncrementalReport {
    pub generation: i64,
    pub dirs_refreshed: u64,
    pub dirs_skipped: u64,
    pub entries_added: u64,
    pub entries_updated: u64,
    pub entries_removed: u64,
    pub unreadable_dirs: u64,
    /// Directories refreshed with a direct-children diff.
    #[serde(default)]
    pub direct_refreshes: u64,
    /// Directories refreshed with a recursive subtree walk.
    #[serde(default)]
    pub subtree_refreshes: u64,
    /// File/symlink entries observed in refreshed directories (including
    /// unchanged entries). Diagnostic for "did we really avoid the tree?".
    #[serde(default)]
    pub entries_observed: u64,
    /// Full-scope reconciliations requested by the event source.
    #[serde(default)]
    pub scope_reconciliations: u64,
    /// How the scope accounting summary was obtained:
    /// `reused` (no change), `incremental_delta`, or `full_recompute`.
    #[serde(default)]
    pub accounting_mode: String,
    #[serde(default)]
    pub changes: ChangeSet,
    pub elapsed_ms: u64,
    /// True when the index cannot guarantee consistency from events alone and
    /// the caller must run a full rebuild (e.g. volume changed, permission
    /// boundary, journal wrap / dropped events).
    pub requires_full_rescan: bool,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DirtyDir {
    pub path: PathBuf,
    pub reason: String,
    /// Refresh scope for this hint. Legacy `DirtyDir::new` requests a direct
    /// children refresh; `DirtyDir::recursive` requests a subtree refresh.
    #[serde(default)]
    pub intent: RefreshIntent,
}

impl DirtyDir {
    pub fn new(path: PathBuf, reason: &str) -> Self {
        Self {
            path,
            reason: reason.to_string(),
            intent: RefreshIntent::RefreshDirectChildren,
        }
    }

    pub fn with_intent(path: PathBuf, reason: &str, intent: RefreshIntent) -> Self {
        Self {
            path,
            reason: reason.to_string(),
            intent,
        }
    }

    pub fn recursive(path: PathBuf, reason: &str) -> Self {
        Self::with_intent(path, reason, RefreshIntent::RefreshSubtree)
    }

    pub fn is_recursive(&self) -> bool {
        matches!(self.intent, RefreshIntent::RefreshSubtree | RefreshIntent::ReconcileScope)
    }
}

#[derive(Debug, Clone)]
struct ObjectSnapshot {
    kind: i64,
    nlink_known: i64,
    nlink: i64,
    allocated_known: i64,
    allocated: i64,
    logical: i64,
    clone_known: i64,
    ext_flags: i64,
    clone_ref_count: i64,
    mtime_ns: Option<i64>,
    ctime_ns: Option<i64>,
    flags: i64,
    dataless: i64,
}

#[derive(Debug, Clone, Copy, Default)]
struct EntryKindDelta {
    files: i64,
    dirs: i64,
    symlinks: i64,
}

impl EntryKindDelta {
    fn add(&mut self, kind: i64, delta: i64) {
        match kind {
            0 => self.files += delta,
            1 => self.dirs += delta,
            2 => self.symlinks += delta,
            _ => {}
        }
    }
}

pub struct IncrementalWriter<'a> {
    tx: Transaction<'a>,
    /// Public scope fingerprint (index_scopes / generations / cursors).
    scope: String,
    /// Storage key for row tables (equals scope unless a rebuild swapped it).
    data_scope: String,
    /// Integer id of `data_scope` in index_storage_keys (row tables use it).
    data_scope_id: i64,
    volume_id: String,
    root_path: PathBuf,
    root_dir_id: i64,
    generation: i64,
    pub report: IncrementalReport,
    dirty_roots: Vec<(PathBuf, bool)>,
    pending_errors: u64,
    exclude_paths: Vec<PathBuf>,
    pending_dir_deletions: Vec<(i64, i64)>,
    /// Incremental accounting support: before-state of every touched file
    /// object (None = row did not exist) and entry-kind count deltas.
    tracked_objects: HashMap<i64, Option<ObjectSnapshot>>,
    entry_deltas: EntryKindDelta,
    accounting_safe: bool,
    accounting_dirty: bool,
    previous_generation: i64,
    changes: ChangeSet,
}

impl<'a> IncrementalWriter<'a> {
    /// Begin an incremental transaction for `scope`. Returns an error with
    /// `requires_full_rescan` semantics when no usable baseline exists.
    pub fn begin(db: &'a mut IndexDb, scope: &str) -> Result<Self> {
        Self::begin_with_excludes(db, scope, Vec::new())
    }

    pub fn begin_with_excludes(
        db: &'a mut IndexDb,
        scope: &str,
        exclude_paths: Vec<PathBuf>,
    ) -> Result<Self> {
        let tx = db
            .conn
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let info = load_scope(&tx, scope)?
            .ok_or_else(|| IndexError::Invalid("no_active_index".to_string()))?;
        if info.active_generation <= 0 {
            return Err(IndexError::Invalid("no_active_index".to_string()));
        }
        let data_scope = if info.storage_key.is_empty() {
            scope.to_string()
        } else {
            info.storage_key.clone()
        };
        let data_scope_id = crate::schema::scope_id_for_key(&tx, &data_scope)?
            .ok_or_else(|| IndexError::Invalid("scope_storage_missing".to_string()))?;
        let live_volume = volume_id_for(&info.root_path);
        if live_volume != info.volume_id {
            return Err(IndexError::Invalid(format!(
                "volume_changed:{}->{}",
                info.volume_id, live_volume
            )));
        }
        // The indexed root must still be the same directory identity. A
        // remount/replacement (same path, different inode) cannot be applied
        // incrementally. Row tables are keyed by the resolved storage key.
        let (live_known, live_hi, live_lo) = crate::writer::dir_identity_of(&info.root_path);
        if live_known {
            let stored: Option<(i64, i64, i64)> = tx
                .query_row(
                    "SELECT identity_known, identity_hi, identity_lo FROM index_directories WHERE id = ?1 AND scope_id = ?2",
                    params![info.root_dir_id, data_scope_id],
                    |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                )
                .optional()?;
            if let Some((known, hi, lo)) = stored {
                if known != 0 && (hi as u64 != live_hi || lo as u64 != live_lo) {
                    return Err(IndexError::Invalid("root_identity_changed".to_string()));
                }
            }
        }
        let started = now_ms();
        tx.execute(
            "INSERT INTO index_generations(scope_fingerprint, scanner_version, rule_version, started_ms, status)
             VALUES (?1, ?2, 1, ?3, 'building')",
            params![scope, SCANNER_VERSION, started],
        )?;
        let generation = tx.last_insert_rowid();
        Ok(Self {
            tx,
            scope: scope.to_string(),
            data_scope,
            data_scope_id,
            volume_id: info.volume_id.clone(),
            root_path: info.root_path.clone(),
            root_dir_id: info.root_dir_id,
            generation,
            report: IncrementalReport {
                generation,
                ..Default::default()
            },
            dirty_roots: Vec::new(),
            pending_errors: 0,
            exclude_paths,
            pending_dir_deletions: Vec::new(),
            tracked_objects: HashMap::new(),
            entry_deltas: EntryKindDelta::default(),
            accounting_safe: true,
            accounting_dirty: false,
            previous_generation: info.active_generation,
            changes: ChangeSet::default(),
        })
    }

    fn record_change(&mut self, entry: ChangeEntry) {
        const LIMIT: usize = 4096;
        let total = self.changes.added_entries.len()
            + self.changes.removed_entries.len()
            + self.changes.updated_entries.len();
        if total >= LIMIT {
            self.changes.truncated = true;
            return;
        }
        if let Some(identity) = entry.identity.as_ref() {
            if !self.changes.changed_file_identities.contains(identity) {
                if self.changes.changed_file_identities.len() < LIMIT {
                    self.changes.changed_file_identities.push(identity.clone());
                } else {
                    self.changes.truncated = true;
                }
            }
        }
        match entry.change.as_str() {
            "added" => self.changes.added_entries.push(entry),
            "removed" => self.changes.removed_entries.push(entry),
            _ => self.changes.updated_entries.push(entry),
        }
    }

    fn record_changed_dir(&mut self, path: &Path) {
        const LIMIT: usize = 4096;
        let p = path.to_path_buf();
        if !self.changes.changed_directories.contains(&p) {
            if self.changes.changed_directories.len() < LIMIT {
                self.changes.changed_directories.push(p);
            } else {
                self.changes.truncated = true;
            }
        }
    }

    fn object_snapshot(&self, id: i64) -> Result<Option<ObjectSnapshot>> {
        self.tx
            .prepare_cached(
                "SELECT f.kind, f.nlink_known, f.nlink, f.allocated_known, f.allocated_bytes,
                        f.logical_bytes, f.clone_known, f.ext_flags, f.clone_ref_count,
                        f.mtime_ns, f.ctime_ns, f.flags, f.dataless
                 FROM index_file_objects f
                 WHERE f.id = ?1 AND f.scope_id = ?2",
            )?
            .query_row(params![id, self.data_scope_id], |r| {
                Ok(ObjectSnapshot {
                    kind: r.get(0)?,
                    nlink_known: r.get(1)?,
                    nlink: r.get(2)?,
                    allocated_known: r.get(3)?,
                    allocated: r.get(4)?,
                    logical: r.get(5)?,
                    clone_known: r.get(6)?,
                    ext_flags: r.get(7)?,
                    clone_ref_count: r.get(8)?,
                    mtime_ns: r.get(9)?,
                    ctime_ns: r.get(10)?,
                    flags: r.get(11)?,
                    dataless: r.get(12)?,
                })
            })
            .optional()
            .map_err(Into::into)
    }

    /// Capture an object's state before it is modified/deleted. Must be called
    /// before the mutation; repeated calls are no-ops.
    fn track_object(&mut self, id: i64) -> Result<()> {
        self.accounting_dirty = true;
        if self.tracked_objects.contains_key(&id) {
            return Ok(());
        }
        let before = self.object_snapshot(id)?;
        self.tracked_objects.insert(id, before);
        Ok(())
    }

    /// Register a newly inserted object id (before-state is None unless an
    /// earlier identity lookup already captured it).
    fn track_new_object(&mut self, id: i64) {
        self.accounting_dirty = true;
        self.tracked_objects.entry(id).or_insert(None);
    }

    /// Capture the existing object row for this identity before upsert, when
    /// the same physical file object is updated or referenced from elsewhere.
    fn track_identity_before_upsert(&mut self, entry: &DirScanEntry) -> Result<()> {
        if !entry.identity_known {
            return Ok(());
        }
        let existing: Option<i64> = self
            .tx
            .prepare_cached(
                "SELECT id FROM index_file_objects
                 WHERE scope_id = ?1 AND identity_known = 1
                   AND identity_hi = ?2 AND identity_lo = ?3",
            )?
            .query_row(
                params![self.data_scope_id, entry.ino_hi as i64, entry.ino as i64],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(id) = existing {
            self.track_object(id)?;
        }
        Ok(())
    }

    fn track_entry_kind(&mut self, kind: i64, delta: i64) {
        if delta != 0 {
            self.accounting_dirty = true;
            self.entry_deltas.add(kind, delta);
        }
    }

    fn track_removed_entry_kinds_by_child(&mut self, child_dir_id: i64) -> Result<()> {
        let rows: Vec<(i64, i64)> = {
            let mut stmt = self.tx.prepare_cached(
                "SELECT kind FROM index_directory_entries
                 WHERE scope_id = ?1
                   AND dir_id = (SELECT parent_id FROM index_directories WHERE id = ?2 AND scope_id = ?1)
                   AND name = (SELECT name FROM index_directories WHERE id = ?2 AND scope_id = ?1)",
            )?;
            let mapped = stmt
                .query_map(params![self.data_scope_id, child_dir_id], |r| {
                    Ok((r.get::<_, i64>(0)?, 1i64))
                })?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            mapped
        };
        for (kind, count) in rows {
            self.track_entry_kind(kind, -count);
        }
        Ok(())
    }

    fn table_exists_dir(&self, path: &Path) -> Result<bool> {
        // resolve_dir_path accepts the public scope fingerprint and resolves
        // the storage key internally; passing the storage key here would make
        // every existing directory look new (forcing recursive rescans).
        Ok(resolve_dir_path(&self.tx, &self.scope, path)?.is_some())
    }

    /// True when the live directory identity differs from the stored row at
    /// `path`. Unknown identities are treated as unchanged (no false replace).
    fn dir_identity_changed(&self, path: &Path) -> Result<bool> {
        let Some(id) = resolve_dir_path(&self.tx, &self.scope, path)? else {
            return Ok(false);
        };
        let stored: Option<(i64, i64, i64)> = self
            .tx
            .prepare_cached(
                "SELECT identity_known, identity_hi, identity_lo FROM index_directories WHERE id = ?1 AND scope_id = ?2",
            )?
            .query_row(params![id, self.data_scope_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?))
            })
            .optional()?;
        let Some((known, hi, lo)) = stored else {
            return Ok(false);
        };
        let (live_known, live_hi, live_lo) = crate::writer::dir_identity_of(path);
        Ok(known != 0
            && live_known
            && (hi as u64 != live_hi || lo as u64 != live_lo))
    }

    /// Apply a set of dirty paths. Parent directories are refreshed before
    /// children so newly created/removed directories resolve correctly.
    pub fn apply_dirty(
        mut self,
        dirty: &[DirtyDir],
        cancel: Option<&(dyn Fn() -> bool + Sync)>,
        cursor: Option<CursorUpdate>,
    ) -> Result<IncrementalReport> {
        let started = Instant::now();
        let root = self.root_path.clone();
        if dirty
            .iter()
            .any(|d| d.intent == RefreshIntent::ReconcileScope)
        {
            self.report.requires_full_rescan = true;
            self.report.reason = Some("scope_reconcile_requested".to_string());
            self.report.scope_reconciliations += 1;
            self.tx.rollback()?;
            return Ok(self.report);
        }
        // path -> (intent, reason)
        let mut targets: std::collections::BTreeMap<PathBuf, RefreshIntent> =
            std::collections::BTreeMap::new();
        for d in dirty {
            if cancel.map(|c| c()).unwrap_or(false) {
                self.tx.rollback()?;
                return Err(IndexError::Busy("cancelled".to_string()));
            }
            let Some(p) = normalize_inside(&root, &d.path) else {
                // Event outside the indexed scope: ignore, not an error.
                continue;
            };
            let mut intent = d.intent;
            if intent == RefreshIntent::RefreshEntry {
                // Entry hint: reconcile the entry via its parent's direct
                // children. A directory path itself is never treated as a
                // recursive subtree request.
                let target = p
                    .parent()
                    .and_then(|parent| normalize_inside(&root, parent))
                    .unwrap_or_else(|| root.clone());
                targets
                    .entry(target)
                    .and_modify(|existing| *existing = existing.merge(RefreshIntent::RefreshDirectChildren))
                    .or_insert(RefreshIntent::RefreshDirectChildren);
                continue;
            }
            let in_db = self.table_exists_dir(&p)?;
            let is_dir_now = std::fs::symlink_metadata(&p)
                .map(|m| m.file_type().is_dir() && !m.file_type().is_symlink())
                .unwrap_or(false);
            if is_dir_now && in_db && intent != RefreshIntent::RefreshSubtree {
                // The directory at this path may have been replaced (same path,
                // new identity). A replaced directory cannot be diffed in place:
                // reconcile its parent so the stale subtree is removed and the
                // new tree is indexed recursively.
                if self.dir_identity_changed(&p)? {
                    if p == root {
                        self.report.requires_full_rescan = true;
                        self.report.reason = Some("root_identity_changed".to_string());
                        self.tx.rollback()?;
                        return Ok(self.report);
                    }
                    let parent = p
                        .parent()
                        .and_then(|parent| normalize_inside(&root, parent))
                        .unwrap_or_else(|| root.clone());
                    targets
                        .entry(parent)
                        .and_modify(|existing| {
                            *existing = existing.merge(RefreshIntent::RefreshDirectChildren)
                        })
                        .or_insert(RefreshIntent::RefreshDirectChildren);
                    continue;
                }
            }
            if in_db || is_dir_now {
                // A directory that just appeared at this path was never indexed
                // here (moved in / created with content); walk its subtree.
                if !in_db {
                    intent = RefreshIntent::RefreshSubtree;
                    if let Some(parent) = p.parent() {
                        let parent = normalize_inside(&root, parent).unwrap_or(root.clone());
                        targets
                            .entry(parent)
                            .and_modify(|existing| {
                                *existing = existing.merge(RefreshIntent::RefreshDirectChildren)
                            })
                            .or_insert(RefreshIntent::RefreshDirectChildren);
                    }
                }
                targets
                    .entry(p.clone())
                    .and_modify(|existing| *existing = existing.merge(intent))
                    .or_insert(intent);
                if intent == RefreshIntent::RefreshSubtree {
                    self.dirty_roots.push((p, true));
                }
            } else if let Some(parent) = p.parent() {
                if let Some(parent) = normalize_inside(&root, parent) {
                    targets
                        .entry(parent)
                        .and_modify(|existing| {
                            *existing = existing.merge(RefreshIntent::RefreshDirectChildren)
                        })
                        .or_insert(RefreshIntent::RefreshDirectChildren);
                } else {
                    targets
                        .entry(root.clone())
                        .and_modify(|existing| {
                            *existing = existing.merge(RefreshIntent::RefreshDirectChildren)
                        })
                        .or_insert(RefreshIntent::RefreshDirectChildren);
                }
            } else {
                targets
                    .entry(root.clone())
                    .and_modify(|existing| {
                        *existing = existing.merge(RefreshIntent::RefreshDirectChildren)
                    })
                    .or_insert(RefreshIntent::RefreshDirectChildren);
            }
        }
        // A subtree refresh covers every descendant target; a direct refresh
        // does NOT cover descendants (R9-089).
        let subtree_roots: Vec<PathBuf> = targets
            .iter()
            .filter(|(_, intent)| **intent == RefreshIntent::RefreshSubtree)
            .map(|(path, _)| path.clone())
            .collect();
        targets.retain(|path, _| {
            !subtree_roots
                .iter()
                .any(|root| root != path && path.starts_with(root))
        });
        let mut merged: Vec<(PathBuf, bool)> = targets
            .into_iter()
            .map(|(path, intent)| (path, intent == RefreshIntent::RefreshSubtree))
            .collect();
        // Order by depth (parents first), then path for deterministic output.
        merged.sort_by(|a, b| {
            a.0.components()
                .count()
                .cmp(&b.0.components().count())
                .then_with(|| a.0.cmp(&b.0))
        });

        for (path, recursive) in merged {
            if cancel.map(|c| c()).unwrap_or(false) {
                self.tx.rollback()?;
                return Err(IndexError::Busy("cancelled".to_string()));
            }
            if recursive {
                self.report.subtree_refreshes += 1;
            } else {
                self.report.direct_refreshes += 1;
            }
            self.refresh_directory(&path, recursive, cancel)?;
        }
        if cancel.map(|c| c()).unwrap_or(false) {
            self.tx.rollback()?;
            return Err(IndexError::Busy("cancelled".to_string()));
        }
        self.flush_pending_dir_deletions()?;
        if cancel.map(|c| c()).unwrap_or(false) {
            self.tx.rollback()?;
            return Err(IndexError::Busy("cancelled".to_string()));
        }

        // Pending dirty rows are cleared now that all requested paths were
        // processed; loss indicators are handled by the caller (full rescan).
        self.tx.execute(
            "DELETE FROM index_dirty_directories WHERE root_key = ?1",
            [&self.scope],
        )?;
        let completed = now_ms();
        let active = self.generation;
        let unchanged = self.report.entries_added == 0
            && self.report.entries_updated == 0
            && self.report.entries_removed == 0
            && self.report.unreadable_dirs == 0;
        let prev_json: Option<String> = self
            .tx
            .query_row(
                "SELECT summary_json FROM index_accounting
                 WHERE scope_fingerprint = ?1 ORDER BY generation DESC LIMIT 1",
                [&self.data_scope],
                |r| r.get(0),
            )
            .optional()?;
        let prev_summary = prev_json
            .as_deref()
            .and_then(|json| {
                serde_json::from_str::<muxlayer_cleanup::accounting::AccountingSummary>(json).ok()
            });
        let mut summary_json: Option<String> = None;
        let mut accounting_mode = "full_recompute";
        if unchanged {
            // Reuse the previous summary without re-scanning millions of rows
            // for a no-change recheck.
            if let Some(json) = prev_json {
                if prev_summary.is_some() {
                    summary_json = Some(json);
                    accounting_mode = "reused";
                }
            }
        }
        // Common single-file changes update the accounting summary from the
        // touched objects and entry-kind deltas instead of re-reading the
        // whole scope (R9-090). Any hardlink/clone/unknown/unsafe change falls
        // back to the authoritative full computation.
        if summary_json.is_none() && self.accounting_dirty && self.accounting_safe {
            if let Some(prev) = prev_summary.as_ref() {
                if let Some(updated) = self.try_incremental_accounting(prev)? {
                    if let Ok(json) = serde_json::to_string(&updated) {
                        summary_json = Some(json);
                        accounting_mode = "incremental_delta";
                    }
                }
            }
        }
        let summary_json = match summary_json {
            Some(j) => j,
            None => {
                let summary = compute_accounting_for_scope(&self.tx, self.data_scope_id, self.pending_errors)?;
                serde_json::to_string(&summary).unwrap_or_else(|_| "{}".to_string())
            }
        };
        self.report.accounting_mode = accounting_mode.to_string();
        self.changes.previous_generation = self.previous_generation;
        self.changes.new_generation = active;
        self.changes.event_cursor = cursor.as_ref().map(|c| c.cursor);
        self.report.changes = std::mem::take(&mut self.changes);
        self.tx.execute(
            "UPDATE index_generations SET completed_ms = ?2, status = 'completed', stats_json = ?3 WHERE id = ?1",
            params![
                active,
                completed,
                serde_json::to_string(&self.report).unwrap_or_else(|_| "{}".to_string())
            ],
        )?;
        self.tx.execute(
            "UPDATE index_scopes SET active_generation = ?2, updated_ms = ?3 WHERE scope_fingerprint = ?1",
            params![self.scope, active, completed],
        )?;
        self.tx.execute(
            "INSERT INTO index_volumes(volume_id, mount_point, fs_type, capabilities, updated_ms, last_generation)
             VALUES (?1, '', 'unknown', '', ?2, ?3)
             ON CONFLICT(volume_id) DO UPDATE SET updated_ms = excluded.updated_ms, last_generation = excluded.last_generation",
            params![self.volume_id, completed, active],
        )?;
        self.tx.execute(
            "INSERT INTO index_accounting(volume_id, scope_fingerprint, generation, summary_json)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(volume_id, scope_fingerprint, generation) DO UPDATE SET summary_json = excluded.summary_json",
            params![self.volume_id, self.data_scope, active, summary_json],
        )?;
        if let Some(c) = cursor {
            let key = self.scope.clone();
            self.tx.execute(
                "INSERT INTO index_change_cursors(volume_id, root_key, journal_kind, journal_id, cursor, cursor_valid_from, updated_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(volume_id, root_key) DO UPDATE SET
                    journal_kind = excluded.journal_kind,
                    journal_id = excluded.journal_id,
                    cursor = excluded.cursor,
                    cursor_valid_from = excluded.cursor_valid_from,
                    updated_ms = excluded.updated_ms",
                params![self.volume_id, key, c.journal_kind, c.journal_id, c.cursor, c.valid_from, completed],
            )?;
        }
        // Prune old accounting rows for this scope.
        self.tx.execute(
            "DELETE FROM index_accounting WHERE scope_fingerprint = ?1 AND generation < ?2",
            params![self.data_scope, active],
        )?;
        self.tx.commit()?;
        self.report.elapsed_ms = started.elapsed().as_millis() as u64;
        Ok(self.report)
    }

    /// Apply object-level and entry-kind deltas to the previous summary when
    /// every touched object is a plain unique file (or a non-file object) and
    /// the previous summary had no unknown/shared uncertainty. Returns None
    /// when the authoritative full recomputation is required.
    fn try_incremental_accounting(
        &self,
        prev: &muxlayer_cleanup::accounting::AccountingSummary,
    ) -> Result<Option<muxlayer_cleanup::accounting::AccountingSummary>> {
        if prev.unknown_bytes != 0
            || prev.confidence == "unknown"
            || prev.files == 0
        {
            return Ok(None);
        }
        let contribution = |snap: Option<&ObjectSnapshot>| -> Option<(i128, i128, i128)> {
            let Some(s) = snap else {
                return Some((0, 0, 0));
            };
            if s.kind != 0 {
                return Some((0, 0, 0));
            }
            let clone_shared =
                s.clone_known != 0 && (s.ext_flags as u64 & 0x40) != 0 && s.clone_ref_count > 1;
            let maybe_shared = s.clone_known != 0
                && (s.ext_flags as u64 & 0x1) != 0
                && !((s.ext_flags as u64 & 0x40) != 0 && s.clone_ref_count > 1);
            let plain = s.allocated_known == 1
                && s.nlink_known == 1
                && s.nlink <= 1
                && !clone_shared
                && !maybe_shared;
            if !plain {
                return None;
            }
            Some((
                1,
                i128::from(s.logical.max(0)),
                i128::from(s.allocated.max(0)),
            ))
        };
        let mut old_obj: i128 = 0;
        let mut old_logical: i128 = 0;
        let mut old_alloc: i128 = 0;
        let mut new_obj: i128 = 0;
        let mut new_logical: i128 = 0;
        let mut new_alloc: i128 = 0;
        for (id, before) in &self.tracked_objects {
            let Some((o, l, a)) = contribution(before.as_ref()) else {
                return Ok(None);
            };
            old_obj += o;
            old_logical += l;
            old_alloc += a;
            let after = self.object_snapshot(*id)?;
            let Some((o, l, a)) = contribution(after.as_ref()) else {
                return Ok(None);
            };
            new_obj += o;
            new_logical += l;
            new_alloc += a;
        }
        let d_obj = new_obj - old_obj;
        let d_logical = new_logical - old_logical;
        let d_alloc = new_alloc - old_alloc;
        let d_entries_files = i128::from(self.entry_deltas.files);
        let d_dirs = i128::from(self.entry_deltas.dirs);
        let d_symlinks = i128::from(self.entry_deltas.symlinks);

        let files = i128::from(prev.files) + d_obj;
        let entries_files_prev = i128::from(prev.files) + i128::from(prev.hardlinks_deduped);
        let entries_files = entries_files_prev + d_entries_files;
        let hardlinks_deduped = entries_files - files;
        let logical = i128::from(prev.logical_bytes) + d_logical;
        let allocated = i128::from(prev.allocated_bytes) + d_alloc;
        let attributed = i128::from(prev.attributed_bytes) + d_alloc;
        let reclaimable = i128::from(prev.estimated_reclaimable_bytes) + d_alloc;
        let dirs = i128::from(prev.dirs) + d_dirs;
        let symlinks = i128::from(prev.symlinks) + d_symlinks;
        if [
            files,
            entries_files,
            hardlinks_deduped,
            logical,
            allocated,
            attributed,
            reclaimable,
            dirs,
            symlinks,
        ]
        .iter()
        .any(|v| *v < 0)
            || hardlinks_deduped > entries_files
        {
            return Ok(None);
        }
        let mut next = prev.clone();
        next.files = files as u64;
        next.hardlinks_deduped = hardlinks_deduped as u64;
        next.logical_bytes = logical as u64;
        next.allocated_bytes = allocated as u64;
        next.attributed_bytes = attributed as u64;
        next.estimated_reclaimable_bytes = reclaimable as u64;
        next.dirs = dirs as u64;
        next.symlinks = symlinks as u64;
        if self.pending_errors > 0 {
            next.confidence = "estimated".to_string();
        }
        Ok(Some(next))
    }

    fn next_generation(&mut self) -> i64 {
        self.generation
    }

    fn parent_id_and_depth(&self, dir_id: i64) -> Result<(i64, i64)> {
        let row: Option<(i64, i64)> = self
            .tx
            .prepare_cached("SELECT parent_id, depth FROM index_directories WHERE id = ?1 AND scope_id = ?2")?
            .query_row(params![dir_id, self.data_scope_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        row.ok_or_else(|| IndexError::Invalid(format!("directory {dir_id} missing")))
    }

    fn is_excluded(&self, path: &Path) -> bool {
        self.exclude_paths
            .iter()
            .any(|ex| path == ex || path.starts_with(ex))
    }

    fn refresh_directory(
        &mut self,
        path: &Path,
        recursive: bool,
        cancel: Option<&(dyn Fn() -> bool + Sync)>,
    ) -> Result<()> {
        if cancel.map(|c| c()).unwrap_or(false) {
            return Err(IndexError::Busy("cancelled".to_string()));
        }
        if self.is_excluded(path) {
            self.report.dirs_skipped += 1;
            return Ok(());
        }
        let Some(dir_id) = resolve_dir_path(&self.tx, &self.scope, path)? else {
            // Path does not exist in the index (e.g. deleted before parent was
            // refreshed). Nothing to diff; parent refresh handles removal.
            self.report.dirs_skipped += 1;
            return Ok(());
        };
        let scan = match scan_directory_native(path, cancel) {
            Ok(scan) => scan,
            Err((kind, msg)) => {
                if kind == InventoryErrorKind::NotFound {
                    // Directory disappeared: delete its subtree and remove it
                    // from its parent entry, then refresh ancestors.
                    if dir_id == self.root_dir_id {
                        self.report.requires_full_rescan = true;
                        self.report.reason = Some("root_missing".to_string());
                        return Ok(());
                    }
                    let meta = self.parent_id_and_depth(dir_id)?;
                    self.track_removed_entry_kinds_by_child(dir_id)?;
                    self.tx.execute(
                        "DELETE FROM index_directory_entries WHERE scope_id = ?1
                           AND dir_id = (SELECT parent_id FROM index_directories WHERE id = ?2 AND scope_id = ?1)
                           AND name = (SELECT name FROM index_directories WHERE id = ?2 AND scope_id = ?1)",
                        params![self.data_scope_id, dir_id],
                    )?;
                    self.delete_subtree(dir_id)?;
                    let parent_path = parent_path_of(&self.root_path, path);
                    if let Some(parent_path) = parent_path {
                        let _ = parent_path;
                    }
                    self.recompute_and_propagate(meta.0)?;
                    self.report.entries_removed += 1;
                    return Ok(());
                }
                if kind == InventoryErrorKind::PermissionDenied {
                    self.report.unreadable_dirs += 1;
                    self.pending_errors += 1;
                    return Ok(());
                }
                self.report.unreadable_dirs += 1;
                self.pending_errors += 1;
                let _ = msg;
                return Ok(());
            }
        };
        if scan.stats.cancelled || cancel.map(|c| c()).unwrap_or(false) {
            return Err(IndexError::Busy("cancelled".to_string()));
        }
        if !scan.errors.is_empty() {
            // Partial enumeration: do not delete entries we could not verify.
            self.pending_errors += scan.errors.len() as u64;
            self.report.unreadable_dirs += 1;
            return Ok(());
        }
        self.report.entries_observed = self
            .report
            .entries_observed
            .saturating_add(scan.entries.len() as u64);
        let new_dirs = self.diff_directory(dir_id, path, &scan.entries)?;
        self.recompute_and_propagate(dir_id)?;
        self.report.dirs_refreshed += 1;

        if recursive {
            // Re-walk all current subdirectories below this directory.
            for entry in &scan.entries {
                if cancel.map(|c| c()).unwrap_or(false) {
                    return Err(IndexError::Busy("cancelled".to_string()));
                }
                if entry.kind == EntryKind::Dir {
                    let child = path.join(&entry.name);
                    self.refresh_directory(&child, true, cancel)?;
                }
            }
        } else {
            // Newly created / replaced directories may already contain files
            // before the event was processed; index their subtree now.
            for child in new_dirs {
                if cancel.map(|c| c()).unwrap_or(false) {
                    return Err(IndexError::Busy("cancelled".to_string()));
                }
                self.refresh_directory(&child, true, cancel)?;
            }
        }
        Ok(())
    }

    fn diff_directory(
        &mut self,
        dir_id: i64,
        dir_path: &Path,
        entries: &[DirScanEntry],
    ) -> Result<Vec<PathBuf>> {
        let generation = self.next_generation();
        let mut existing: HashMap<Vec<u8>, (i64, Option<i64>, Option<i64>)> = HashMap::new();
        {
            let mut stmt = self.tx.prepare_cached(
                "SELECT name, kind, file_object_id, child_dir_id FROM index_directory_entries
                 WHERE scope_id = ?1 AND dir_id = ?2",
            )?;
            let rows = stmt.query_map(params![self.data_scope_id, dir_id], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                ))
            })?;
            for row in rows {
                let (name, kind, fobj, cdir) = row?;
                existing.insert(name, (kind, fobj, cdir));
            }
        }
        let entries: Vec<DirScanEntry> = entries
            .iter()
            .filter(|e| !self.is_excluded(&dir_path.join(&e.name)))
            .cloned()
            .collect();
        let entries = entries.as_slice();
        let mut old_kinds = [0i64; 4];
        for (kind, _, _) in existing.values() {
            if (0..4).contains(kind) {
                old_kinds[*kind as usize] += 1;
            }
        }
        let mut new_kinds = [0i64; 4];
        for entry in entries {
            let k = entry.kind.as_u8() as usize;
            if k < 4 {
                new_kinds[k] += 1;
            }
        }
        let mut seen: HashSet<Vec<u8>> = HashSet::new();
        let mut seen_child_dirs: HashSet<i64> = HashSet::new();
        let mut moved_from_parents: HashSet<i64> = HashSet::new();
        let mut new_child_dirs: Vec<PathBuf> = Vec::new();
        for entry in entries {
            let name_bytes = encode_name(&entry.name);
            seen.insert(name_bytes.clone());
            if let Some((old_kind, _, _)) = existing.get(&name_bytes) {
                if *old_kind != entry.kind.as_u8() as i64 {
                    // File <-> directory/symlink kind transitions need a
                    // conservative full business re-derivation.
                    self.changes.truncated = true;
                }
            }
            match entry.kind {
                EntryKind::Dir => {
                    let old_dir_entry = existing.get(&name_bytes);
                    let mut is_new_child = match old_dir_entry {
                        Some((kind, _, child)) => {
                            *kind != 1 || child.is_none()
                        }
                        None => true,
                    };
                    if !is_new_child {
                        if let Some((_, _, Some(old_id))) = old_dir_entry {
                            let old_ident: Option<(i64, i64, i64)> = self
                                .tx
                                .prepare_cached("SELECT identity_known, identity_hi, identity_lo FROM index_directories WHERE id = ?1")?
                                .query_row([*old_id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                                .optional()?;
                            if let Some((k, hi, lo)) = old_ident {
                                if k != 0 && entry.identity_known
                                    && (hi != entry.ino_hi as i64 || lo != entry.ino as i64)
                                {
                                    is_new_child = true;
                                }
                            }
                        }
                    }
                    if is_new_child {
                        new_child_dirs.push(dir_path.join(&entry.name));
                    }
                    let child_id = self.ensure_child_dir(
                        dir_id,
                        dir_path,
                        &name_bytes,
                        entry,
                        existing.get(&name_bytes).and_then(|(_, _, c)| *c),
                        &mut moved_from_parents,
                    )?;
                    seen_child_dirs.insert(child_id);
                    let old = existing.get(&name_bytes);
                    let old_child = old.and_then(|(_, _, c)| *c);
                    let changed = old_child != Some(child_id)
                        || old.map(|(k, _, _)| *k) != Some(1);
                    self.upsert_entry_row(
                        dir_id,
                        &name_bytes,
                        EntryKind::Dir,
                        None,
                        Some(child_id),
                        generation,
                    )?;
                    if let Some((_, old_fobj, old_cdir)) = old {
                        if let Some(obj) = old_fobj {
                            self.track_object(*obj)?;
                            self.delete_orphan_object(*obj)?;
                        }
                        if let Some(c) = old_cdir {
                            if *c != child_id {
                                self.pending_dir_deletions.push((dir_id, *c));
                            }
                        }
                    }
                    if changed {
                        self.report.entries_added += 1;
                        let path = dir_path.join(&entry.name);
                        self.record_changed_dir(dir_path);
                        self.record_change(ChangeEntry {
                            path: path.to_string_lossy().into_owned(),
                            kind: "dir".to_string(),
                            change: if old_child.is_some() { "updated" } else { "added" }.to_string(),
                            old_size: None,
                            new_size: None,
                            old_allocated: None,
                            new_allocated: None,
                            identity: if entry.identity_known {
                                Some(format!("{}:{}", entry.ino_hi, entry.ino))
                            } else {
                                None
                            },
                        });
                    }
                }
                EntryKind::File => {
                    let old = existing.get(&name_bytes).cloned();
                    let old_fact = match &old {
                        Some((_, Some(obj), _)) => self.object_snapshot(*obj)?,
                        _ => None,
                    };
                    if let Some((_, Some(obj), _)) = &old {
                        self.track_object(*obj)?;
                    }
                    self.track_identity_before_upsert(entry)?;
                    let object_id = self.upsert_object(entry, dir_id, &name_bytes, generation)?;
                    self.track_new_object(object_id);
                    let old_ident = match old {
                        Some((0, Some(obj), _)) => self
                            .tx
                            .prepare_cached("SELECT identity_known, identity_hi, identity_lo FROM index_file_objects WHERE id = ?1")?
                            .query_row([obj], |r| {
                                Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
                            })
                            .optional()?,
                        _ => None,
                    };
                    // Update the directory entry to the new object first, so
                    // orphan cleanup afterwards sees the true reference count.
                    self.upsert_entry_row(
                        dir_id,
                        &name_bytes,
                        EntryKind::File,
                        Some(object_id),
                        None,
                        generation,
                    )?;
                    match old {
                        Some((0, Some(obj), _)) => {
                            let same_ident = matches!(
                                old_ident,
                                Some((k, hi, lo))
                                    if (k != 0) == entry.identity_known
                                        && hi == entry.ino_hi as i64
                                        && lo == entry.ino as i64
                            );
                            if same_ident {
                                self.report.entries_updated += 1;
                            } else {
                                self.report.entries_added += 1;
                            }
                            if obj != object_id {
                                self.delete_orphan_object(obj)?;
                            }
                        }
                        Some((_, old_fobj, old_cdir)) => {
                            self.report.entries_updated += 1;
                            if let Some(obj) = old_fobj {
                                if obj != object_id {
                                    self.delete_orphan_object(obj)?;
                                }
                            }
                            if let Some(c) = old_cdir {
                                self.pending_dir_deletions.push((dir_id, c));
                            }
                        }
                        None => {
                            self.report.entries_added += 1;
                        }
                    }
                    let same_object = old_fact.as_ref().map(|f| {
                        f.kind == EntryKind::File.as_u8() as i64
                            && f.nlink_known == entry.nlink_known as i64
                            && f.nlink == entry.nlink as i64
                            && f.allocated_known == entry.allocated_known as i64
                            && f.allocated == entry.allocated_bytes as i64
                            && f.logical == entry.logical_bytes as i64
                            && f.clone_known == entry.clone_known as i64
                            && f.ext_flags == entry.ext_flags as i64
                            && f.clone_ref_count == entry.clone_ref_count as i64
                            && f.mtime_ns == entry.mtime_ns
                            && f.ctime_ns == entry.ctime_ns
                            && f.flags == entry.flags as i64
                            && f.dataless == entry.dataless as i64
                    });
                    if old.is_none() || same_object != Some(true) {
                        let path = dir_path.join(&entry.name);
                        self.record_changed_dir(dir_path);
                        let change = if old.is_none() {
                            "added"
                        } else {
                            "updated"
                        };
                        let identity = if entry.identity_known {
                            Some(format!("{}:{}", entry.ino_hi, entry.ino))
                        } else {
                            None
                        };
                        self.record_change(ChangeEntry {
                            path: path.to_string_lossy().into_owned(),
                            kind: "file".to_string(),
                            change: change.to_string(),
                            old_size: old_fact.as_ref().map(|f| f.logical.max(0) as u64),
                            new_size: Some(entry.logical_bytes),
                            old_allocated: old_fact
                                .as_ref()
                                .filter(|f| f.allocated_known == 1)
                                .map(|f| f.allocated.max(0) as u64),
                            new_allocated: if entry.allocated_known {
                                Some(entry.allocated_bytes)
                            } else {
                                None
                            },
                            identity,
                        });
                    }
                }
                EntryKind::Symlink | EntryKind::Other => {
                    let old = existing.get(&name_bytes).cloned();
                    let old_fact = match &old {
                        Some((_, Some(obj), _)) => self.object_snapshot(*obj)?,
                        _ => None,
                    };
                    if let Some((_, Some(obj), _)) = &old {
                        self.track_object(*obj)?;
                    }
                    if old.is_some() {
                        self.report.entries_updated += 1;
                    } else {
                        self.report.entries_added += 1;
                    }
                    let object_id = if entry.kind == EntryKind::Symlink {
                        self.track_identity_before_upsert(entry)?;
                        let id = self.upsert_object(entry, dir_id, &name_bytes, generation)?;
                        self.track_new_object(id);
                        Some(id)
                    } else {
                        None
                    };
                    self.upsert_entry_row(
                        dir_id,
                        &name_bytes,
                        entry.kind,
                        object_id,
                        None,
                        generation,
                    )?;
                    if let Some((_, old_fobj, old_cdir)) = old {
                        if let Some(obj) = old_fobj {
                            if Some(obj) != object_id {
                                self.delete_orphan_object(obj)?;
                            }
                        }
                        if let Some(c) = old_cdir {
                            self.pending_dir_deletions.push((dir_id, c));
                        }
                    }
                    let path = dir_path.join(&entry.name);
                    self.record_changed_dir(dir_path);
                    self.record_change(ChangeEntry {
                        path: path.to_string_lossy().into_owned(),
                        kind: if entry.kind == EntryKind::Symlink {
                            "symlink".to_string()
                        } else {
                            "other".to_string()
                        },
                        change: if existing.contains_key(&name_bytes) {
                            "updated".to_string()
                        } else {
                            "added".to_string()
                        },
                        old_size: old_fact.as_ref().map(|f| f.logical.max(0) as u64),
                        new_size: Some(entry.logical_bytes),
                        old_allocated: old_fact
                            .as_ref()
                            .filter(|f| f.allocated_known == 1)
                            .map(|f| f.allocated.max(0) as u64),
                        new_allocated: if entry.allocated_known {
                            Some(entry.allocated_bytes)
                        } else {
                            None
                        },
                        identity: if entry.identity_known {
                            Some(format!("{}:{}", entry.ino_hi, entry.ino))
                        } else {
                            None
                        },
                    });
                }
            }
        }
        // Remove entries that no longer exist in this directory.
        let removed_names: Vec<Vec<u8>> = existing
            .keys()
            .filter(|k| !seen.contains(*k))
            .cloned()
            .collect();
        for name in removed_names {
            if let Some((kind, fobj, cdir)) = existing.get(&name) {
                let old_fact = match fobj {
                    Some(obj) => self.object_snapshot(*obj)?,
                    None => None,
                };
                let kind_name = match *kind {
                    0 => "file",
                    1 => "dir",
                    2 => "symlink",
                    _ => "other",
                };
                self.record_changed_dir(dir_path);
                self.record_change(ChangeEntry {
                    path: dir_path.join(decode_name(&name)).to_string_lossy().into_owned(),
                    kind: kind_name.to_string(),
                    change: "removed".to_string(),
                    old_size: old_fact.as_ref().map(|f| f.logical.max(0) as u64),
                    new_size: None,
                    old_allocated: old_fact
                        .as_ref()
                        .filter(|f| f.allocated_known == 1)
                        .map(|f| f.allocated.max(0) as u64),
                    new_allocated: None,
                    identity: None,
                });
                let _ = cdir;
            }
            self.tx.execute(
                "DELETE FROM index_directory_entries WHERE scope_id = ?1 AND dir_id = ?2 AND name = ?3",
                params![self.data_scope_id, dir_id, name],
            )?;
            if let Some((kind, fobj, cdir)) = existing.get(&name) {
                if *kind == 1 && cdir.is_some() {
                    let child = cdir.unwrap();
                    if seen_child_dirs.contains(&child) {
                        // Directory was renamed/moved within this refresh; its
                        // subtree is still live under its new name.
                        continue;
                    }
                    self.pending_dir_deletions.push((dir_id, child));
                } else if let Some(obj) = fobj {
                    self.track_object(*obj)?;
                    self.delete_orphan_object(*obj)?;
                    self.refresh_surviving_object_nlink(*obj)?;
                }
            }
            self.report.entries_removed += 1;
        }
        for kind in 0..4 {
            let delta = new_kinds[kind] - old_kinds[kind];
            self.track_entry_kind(kind as i64, delta);
        }
        for old_parent in moved_from_parents {
            if old_parent != dir_id && old_parent > 0 {
                self.recompute_and_propagate(old_parent)?;
            }
        }
        Ok(new_child_dirs)
    }

    fn ensure_child_dir(
        &mut self,
        parent_id: i64,
        parent_path: &Path,
        name: &[u8],
        entry: &DirScanEntry,
        old_child_same_name: Option<i64>,
        moved_from_parents: &mut HashSet<i64>,
    ) -> Result<i64> {
        // 1. Same path row already exists: reuse only when the directory
        // identity is unchanged. A replaced directory (new inode at the same
        // name) must drop the stale subtree and be indexed fresh.
        if let Some(id) = old_child_same_name {
            let old_ident: Option<(i64, i64, i64)> = self
                .tx
                .prepare_cached(
                    "SELECT identity_known, identity_hi, identity_lo FROM index_directories WHERE id = ?1",
                )?
                .query_row([id], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
                .optional()?;
            let replaced = match old_ident {
                Some((k, hi, lo)) if k != 0 && entry.identity_known => {
                    hi != entry.ino_hi as i64 || lo != entry.ino as i64
                }
                _ => false,
            };
            if replaced {
                self.delete_subtree(id)?;
            } else {
                self.update_dir_row(id, parent_id, name, entry)?;
                return Ok(id);
            }
        }
        // 2. Match by stable directory identity (rename/move).
        if entry.identity_known {
            let by_ident: Option<(i64, i64)> = self
                .tx
                .prepare_cached(
                    "SELECT id, parent_id FROM index_directories
                     WHERE scope_id = ?1 AND identity_known = 1 AND identity_hi = ?2 AND identity_lo = ?3",
                )?
                .query_row(
                    params![self.data_scope_id, entry.ino_hi as i64, entry.ino as i64],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((id, old_parent)) = by_ident {
                if old_parent != parent_id {
                    let old_depth = self.parent_id_and_depth(id)?.1;
                    let new_depth = self.parent_id_and_depth(parent_id)?.1 + 1;
                    self.tx.execute(
                        "UPDATE index_directories SET parent_id = ?2, name = ?3, depth = ?4,
                            mtime_ns = COALESCE(?5, mtime_ns), ctime_ns = COALESCE(?6, ctime_ns),
                            flags = ?7
                         WHERE id = ?1",
                        params![
                            id,
                            parent_id,
                            name,
                            new_depth,
                            entry.mtime_ns,
                            entry.ctime_ns,
                            entry.flags as i64
                        ],
                    )?;
                    // Remove the stale entry in the old parent if present.
                    self.tx.execute(
                        "DELETE FROM index_directory_entries WHERE scope_id = ?1 AND dir_id = ?2 AND child_dir_id = ?3",
                        params![self.data_scope_id, old_parent, id],
                    )?;
                    self.adjust_subtree_depth(id, new_depth - old_depth)?;
                    moved_from_parents.insert(old_parent);
                } else {
                    // Renamed in place: drop the old name entry if it pointed here.
                    self.tx.execute(
                        "DELETE FROM index_directory_entries WHERE scope_id = ?1 AND dir_id = ?2 AND child_dir_id = ?3 AND name != ?4",
                        params![self.data_scope_id, parent_id, id, name],
                    )?;
                    self.update_dir_row(id, parent_id, name, entry)?;
                }
                return Ok(id);
            }
        }
        // 3. Insert new directory row.
        let parent_depth = self.parent_id_and_depth(parent_id)?.1;
        self.tx.execute(
            "INSERT INTO index_directories(scope_id, parent_id, depth, name,
                identity_known, identity_hi, identity_lo, mtime_ns, ctime_ns, flags)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                self.data_scope_id,
                parent_id,
                parent_depth + 1,
                name,
                entry.identity_known as i64,
                entry.ino_hi as i64,
                entry.ino as i64,
                entry.mtime_ns,
                entry.ctime_ns,
                entry.flags as i64
            ],
        )?;
        let id = self.tx.last_insert_rowid();
        self.tx.execute(
            "INSERT OR IGNORE INTO index_directory_aggregates(scope_id, dir_id, depth)
             VALUES (?1, ?2, ?3)",
            params![self.data_scope_id, id, parent_depth + 1],
        )?;
        let _ = parent_path;
        Ok(id)
    }

    fn update_dir_row(
        &self,
        id: i64,
        parent_id: i64,
        name: &[u8],
        entry: &DirScanEntry,
    ) -> Result<()> {
        self.tx.execute(
            "UPDATE index_directories SET parent_id = ?2, name = ?3,
                identity_known = CASE WHEN ?4 THEN 1 ELSE identity_known END,
                identity_hi = CASE WHEN ?4 THEN ?5 ELSE identity_hi END,
                identity_lo = CASE WHEN ?4 THEN ?6 ELSE identity_lo END,
                mtime_ns = COALESCE(?7, mtime_ns), ctime_ns = COALESCE(?8, ctime_ns),
                flags = ?9
             WHERE id = ?1",
            params![
                id,
                parent_id,
                name,
                entry.identity_known as i64,
                entry.ino_hi as i64,
                entry.ino as i64,
                entry.mtime_ns,
                entry.ctime_ns,
                entry.flags as i64
            ],
        )?;
        Ok(())
    }

    fn upsert_entry_row(
        &self,
        dir_id: i64,
        name: &[u8],
        kind: EntryKind,
        file_object_id: Option<i64>,
        child_dir_id: Option<i64>,
        _generation: i64,
    ) -> Result<()> {
        self.tx.execute(
            "INSERT INTO index_directory_entries(scope_id, dir_id, name, kind, file_object_id, child_dir_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)
             ON CONFLICT(scope_id, dir_id, name) DO UPDATE SET
                kind = excluded.kind,
                file_object_id = excluded.file_object_id,
                child_dir_id = excluded.child_dir_id",
            params![
                self.data_scope_id,
                dir_id,
                name,
                kind.as_u8() as i64,
                file_object_id,
                child_dir_id
            ],
        )?;
        Ok(())
    }

    fn upsert_object(
        &self,
        entry: &DirScanEntry,
        dir_id: i64,
        name: &[u8],
        _generation: i64,
    ) -> Result<i64> {
        if entry.identity_known {
            let mut stmt = self.tx.prepare_cached(
                "INSERT INTO index_file_objects(scope_id, meta,
                    identity_hi, identity_lo, nlink, logical_bytes,
                    allocated_bytes, mtime_ns, ctime_ns,
                    rep_dir_id, rep_name)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(scope_id, identity_hi, identity_lo) WHERE identity_known = 1
                 DO UPDATE SET
                    meta = excluded.meta, nlink = excluded.nlink,
                    logical_bytes = excluded.logical_bytes, allocated_bytes = excluded.allocated_bytes,
                    mtime_ns = excluded.mtime_ns,
                    ctime_ns = excluded.ctime_ns,
                    rep_dir_id = excluded.rep_dir_id,
                    rep_name = excluded.rep_name
                 RETURNING id",
            )?;
            let id: i64 = stmt.query_row(
                params![
                    self.data_scope_id,
                    file_object_meta(entry),
                    entry.ino_hi as i64,
                    entry.ino as i64,
                    entry.nlink as i64,
                    entry.logical_bytes as i64,
                    entry.allocated_bytes as i64,
                    entry.mtime_ns,
                    entry.ctime_ns,
                    dir_id,
                    name
                ],
                |r| r.get(0),
            )?;
            self.upsert_file_clone(id, entry)?;
            Ok(id)
        } else {
            let mut stmt = self.tx.prepare_cached(
                "INSERT INTO index_file_objects(scope_id, meta,
                    identity_hi, identity_lo, nlink, logical_bytes,
                    allocated_bytes, mtime_ns, ctime_ns,
                    rep_dir_id, rep_name)
                 VALUES (?1, ?2, 0, 0, ?3, ?4, ?5, ?6, ?7, ?8, ?9)
                 RETURNING id",
            )?;
            let id: i64 = stmt.query_row(
                params![
                    self.data_scope_id,
                    file_object_meta(entry),
                    entry.nlink as i64,
                    entry.logical_bytes as i64,
                    entry.allocated_bytes as i64,
                    entry.mtime_ns,
                    entry.ctime_ns,
                    dir_id,
                    name
                ],
                |r| r.get(0),
            )?;
            self.upsert_file_clone(id, entry)?;
            Ok(id)
        }
    }

    fn upsert_file_clone(&self, object_id: i64, entry: &DirScanEntry) -> Result<()> {
        if needs_clone_side_row(entry) {
            // Any entry-level change can alter the in-scope occurrence count;
            // drop the cached link_entries value so readers fall back to the
            // authoritative entry scan rather than trusting a stale count.
            self.tx.execute(
                "INSERT INTO index_file_clone(scope_id, file_object_id, clone_id, link_entries)
                 VALUES (?1, ?2, ?3, NULL)
                 ON CONFLICT(scope_id, file_object_id) DO UPDATE SET
                    clone_id = excluded.clone_id,
                    link_entries = NULL",
                params![self.data_scope_id, object_id, entry.clone_id as i64],
            )?;
        } else {
            self.tx.execute(
                "DELETE FROM index_file_clone WHERE scope_id = ?1 AND file_object_id = ?2",
                params![self.data_scope_id, object_id],
            )?;
        }
        Ok(())
    }

    fn clear_link_entries(&self, object_id: i64) -> Result<()> {
        self.tx.execute(
            "UPDATE index_file_clone SET link_entries = NULL
             WHERE scope_id = ?1 AND file_object_id = ?2 AND link_entries IS NOT NULL",
            params![self.data_scope_id, object_id],
        )?;
        self.tx.execute(
            "DELETE FROM index_file_clone
             WHERE scope_id = ?1 AND file_object_id = ?2 AND clone_id = 0 AND link_entries IS NULL",
            params![self.data_scope_id, object_id],
        )?;
        Ok(())
    }

    fn refresh_surviving_object_nlink(&self, object_id: i64) -> Result<()> {
        self.clear_link_entries(object_id)?;
        let remaining: Option<(i64, Vec<u8>)> = self
            .tx
            .prepare_cached(
                "SELECT dir_id, name FROM index_directory_entries WHERE scope_id = ?1 AND file_object_id = ?2 ORDER BY dir_id, name LIMIT 1",
            )?
            .query_row(params![self.data_scope_id, object_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((dir_id, name)) = remaining else {
            return Ok(());
        };
        let dir_path = path_for_dir(&self.tx, &self.scope, dir_id)?;
        let path = dir_path.join(decode_name(&name));
        // Re-enumerate the surviving entry's parent through the native
        // enumerator so link count, ctime/mtime and APFS clone metadata stay
        // exact after a hard link is removed elsewhere.
        if let Ok(scan) = scan_directory_native(&dir_path, None) {
            if scan.errors.is_empty() {
                if let Some(entry) = scan
                    .entries
                    .iter()
                    .find(|e| encode_name(&e.name) == name)
                {
                    self.tx.execute(
                        "UPDATE index_file_objects SET
                            meta = ?2, nlink = ?3,
                            logical_bytes = ?4, allocated_bytes = ?5,
                            mtime_ns = ?6, ctime_ns = ?7,
                            rep_dir_id = ?9, rep_name = ?10
                         WHERE id = ?1 AND scope_id = ?8",
                        params![
                            object_id,
                            file_object_meta(entry),
                            entry.nlink as i64,
                            entry.logical_bytes as i64,
                            entry.allocated_bytes as i64,
                            entry.mtime_ns,
                            entry.ctime_ns,
                            self.data_scope_id,
                            dir_id,
                            name
                        ],
                    )?;
                    self.upsert_file_clone(object_id, entry)?;
                    return Ok(());
                }
            }
        }
        if let Some(nlink) = muxlayer_cleanup::inventory::file_link_count(&path) {
            self.tx.execute(
                "UPDATE index_file_objects SET nlink = ?2, meta = meta | 8 WHERE id = ?1 AND scope_id = ?3",
                params![object_id, nlink as i64, self.data_scope_id],
            )?;
        }
        Ok(())
    }

    fn delete_orphan_object(&self, object_id: i64) -> Result<()> {
        // Fast path: the stored representative entry still references this
        // object (PK lookup, no full scan). If it was the deleted entry, only
        // multi-link objects need a fallback scan for another surviving path.
        let row: Option<(i64, Vec<u8>, i64, i64)> = self
            .tx
            .prepare_cached(
                "SELECT rep_dir_id, rep_name, nlink_known, nlink FROM index_file_objects WHERE id = ?1 AND scope_id = ?2",
            )?
            .query_row(params![object_id, self.data_scope_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?))
            })
            .optional()?;
        let Some((rep_dir, rep_name, nlink_known, nlink)) = row else {
            return Ok(());
        };
        let mut referenced = false;
        if rep_dir != 0 {
            let still: Option<i64> = self
                .tx
                .prepare_cached(
                    "SELECT file_object_id FROM index_directory_entries WHERE scope_id = ?1 AND dir_id = ?2 AND name = ?3",
                )?
                .query_row(
                    params![self.data_scope_id, rep_dir, rep_name],
                    |r| r.get::<_, Option<i64>>(0),
                )
                .optional()?
                .flatten();
            if still == Some(object_id) {
                referenced = true;
            }
        }
        if !referenced && (nlink_known == 0 || nlink > 1) {
            // Fallback for hard-linked (or link-count-unknown) objects whose
            // representative path was removed: scan entries for another
            // reference and repair rep.
            let other: Option<(i64, Vec<u8>)> = self
                .tx
                .prepare_cached(
                    "SELECT dir_id, name FROM index_directory_entries WHERE scope_id = ?1 AND file_object_id = ?2 ORDER BY dir_id, name LIMIT 1",
                )?
                .query_row(params![self.data_scope_id, object_id], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            if let Some((d, n)) = other {
                self.tx.execute(
                    "UPDATE index_file_objects SET rep_dir_id = ?2, rep_name = ?3 WHERE id = ?1 AND scope_id = ?4",
                    params![object_id, d, n, self.data_scope_id],
                )?;
                referenced = true;
            }
        }
        if referenced {
            self.clear_link_entries(object_id)?;
        } else {
            self.tx.execute(
                "DELETE FROM index_file_clone WHERE scope_id = ?1 AND file_object_id = ?2",
                params![self.data_scope_id, object_id],
            )?;
            self.tx.execute(
                "DELETE FROM index_file_objects WHERE id = ?1 AND scope_id = ?2",
                params![object_id, self.data_scope_id],
            )?;
        }
        Ok(())
    }

    fn delete_subtree(&mut self, root_dir_id: i64) -> Result<()> {
        if let Ok(path) = path_for_dir(&self.tx, &self.scope, root_dir_id) {
            if !self.changes.invalidated_subtrees.contains(&path) {
                if self.changes.invalidated_subtrees.len() >= 4096 {
                    self.changes.truncated = true;
                } else {
                    self.changes.invalidated_subtrees.push(path);
                }
            }
        }
        // Capture the parent entry coordinates before the directory rows are
        // deleted; the final DELETE below otherwise evaluates its subquery
        // against an already-deleted directory and silently removes nothing.
        let root_parent_entry: Option<(i64, Vec<u8>)> = self
            .tx
            .prepare_cached(
                "SELECT parent_id, name FROM index_directories WHERE id = ?1 AND scope_id = ?2",
            )?
            .query_row(params![root_dir_id, self.data_scope_id], |r| {
                Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
            })
            .optional()?;
        let mut ids: Vec<i64> = Vec::new();
        {
            let mut stmt = self.tx.prepare_cached(
                "WITH RECURSIVE sub(id) AS (
                    SELECT ?1
                    UNION ALL
                    SELECT d.id FROM index_directories d JOIN sub ON d.parent_id = sub.id
                    WHERE d.scope_id = ?2
                 )
                 SELECT id FROM sub",
            )?;
            let rows = stmt.query_map(params![root_dir_id, self.data_scope_id], |r| r.get::<_, i64>(0))?;
            for id in rows {
                ids.push(id?);
            }
        }
        for dir_id in &ids {
            let rows: Vec<(i64, Option<i64>, Option<i64>)> = {
                let mut stmt = self.tx.prepare_cached(
                    "SELECT e.kind, e.file_object_id, f.logical_bytes
                     FROM index_directory_entries e
                     LEFT JOIN index_file_objects f ON f.id = e.file_object_id AND f.scope_id = e.scope_id
                     WHERE e.scope_id = ?1 AND e.dir_id = ?2",
                )?;
                let mapped = stmt
                    .query_map(params![self.data_scope_id, dir_id], |r| {
                        Ok((r.get(0)?, r.get(1)?, r.get(2)?))
                    })?
                    .collect::<std::result::Result<Vec<_>, _>>()?;
                mapped
            };
            for (kind, obj, logical) in &rows {
                self.track_entry_kind(*kind, -1);
                if *kind == 0 {
                    self.changes.invalidated_subtree_files = self
                        .changes
                        .invalidated_subtree_files
                        .saturating_add(1);
                    match logical {
                        Some(bytes) => {
                            let bytes = (*bytes).max(0) as u64;
                            self.changes.invalidated_subtree_max_file_bytes = self
                                .changes
                                .invalidated_subtree_max_file_bytes
                                .max(bytes);
                        }
                        None => self.changes.invalidated_subtree_unknown_size = true,
                    }
                }
                if let Some(obj) = obj {
                    self.track_object(*obj)?;
                }
            }
            self.tx.execute(
                "DELETE FROM index_directory_entries WHERE scope_id = ?1 AND dir_id = ?2",
                params![self.data_scope_id, dir_id],
            )?;
            for (_, obj, _) in rows {
                if let Some(obj) = obj {
                    self.delete_orphan_object(obj)?;
                }
            }
            self.tx.execute(
                "DELETE FROM index_directory_aggregates WHERE scope_id = ?1 AND dir_id = ?2",
                params![self.data_scope_id, dir_id],
            )?;

        }
        for dir_id in &ids {
            self.tx.execute(
                "DELETE FROM index_directories WHERE scope_id = ?1 AND id = ?2",
                params![self.data_scope_id, dir_id],
            )?;
        }
        if let Some((parent_id, name)) = root_parent_entry {
            if parent_id != 0 {
                self.tx.execute(
                    "DELETE FROM index_directory_entries
                     WHERE scope_id = ?1 AND dir_id = ?2 AND name = ?3 AND child_dir_id = ?4",
                    params![self.data_scope_id, parent_id, name, root_dir_id],
                )?;
            }
        }
        Ok(())
    }

    fn adjust_subtree_depth(&self, root_dir_id: i64, delta: i64) -> Result<()> {
        if delta == 0 {
            return Ok(());
        }
        self.tx.execute(
            "WITH RECURSIVE sub(id) AS (
                SELECT ?1
                UNION ALL
                SELECT d.id FROM index_directories d JOIN sub ON d.parent_id = sub.id
                WHERE d.scope_id = ?2
             )
             UPDATE index_directories SET depth = depth + ?3
             WHERE scope_id = ?2 AND id IN (SELECT id FROM sub)",
            params![root_dir_id, self.data_scope_id, delta],
        )?;
        self.tx.execute(
            "WITH RECURSIVE sub(id) AS (
                SELECT ?1
                UNION ALL
                SELECT d.id FROM index_directories d JOIN sub ON d.parent_id = sub.id
                WHERE d.scope_id = ?2
             )
             UPDATE index_directory_aggregates SET depth = depth + ?3
             WHERE scope_id = ?2 AND dir_id IN (SELECT id FROM sub)",
            params![root_dir_id, self.data_scope_id, delta],
        )?;
        Ok(())
    }

    fn flush_pending_dir_deletions(&mut self) -> Result<()> {
        let pending = std::mem::take(&mut self.pending_dir_deletions);
        let mut seen: HashSet<i64> = HashSet::new();
        for (old_parent, child) in pending {
            if !seen.insert(child) {
                continue;
            }
            let parent: Option<i64> = self
                .tx
                .prepare_cached(
                    "SELECT parent_id FROM index_directories WHERE scope_id = ?1 AND id = ?2",
                )?
                .query_row(params![self.data_scope_id, child], |r| r.get(0))
                .optional()?;
            let Some(current_parent) = parent else {
                continue;
            };
            if current_parent != old_parent {
                // Directory was moved to another parent during this batch.
                continue;
            }
            // A move elsewhere is represented by the directory row's current
            // parent; if it changed, this pending deletion is stale.
            let current_parent_now: Option<i64> = self
                .tx
                .prepare_cached("SELECT parent_id FROM index_directories WHERE id = ?1 AND scope_id = ?2")?
                .query_row(params![child, self.data_scope_id], |r| r.get(0))
                .optional()?;
            if current_parent_now != Some(old_parent) {
                continue;
            }
            self.delete_subtree(child)?;
            if old_parent > 0 {
                self.recompute_and_propagate(old_parent)?;
            }
        }
        Ok(())
    }

    fn recompute_and_propagate(&self, dir_id: i64) -> Result<()> {
        #[derive(Debug, Clone, Copy, Default, PartialEq)]
        struct Totals {
            total_alloc: i64,
            total_logical: i64,
            files: i64,
            dirs: i64,
            shared: i64,
            unknown: i64,
        }
        let (direct_files, direct_alloc, direct_logical, direct_dirs, direct_unknown, direct_shared): (i64, i64, i64, i64, i64, i64) = self.tx.query_row(
            "SELECT
                COUNT(CASE WHEN e.kind = 0 THEN 1 END),
                COALESCE(SUM(CASE WHEN e.kind = 0 AND f.allocated_known = 1 THEN f.allocated_bytes ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN e.kind = 0 THEN f.logical_bytes ELSE 0 END), 0),
                COUNT(CASE WHEN e.kind = 1 THEN 1 END),
                COALESCE(SUM(CASE WHEN e.kind = 0 AND f.allocated_known = 0 THEN f.logical_bytes ELSE 0 END), 0),
                COALESCE(SUM(CASE WHEN e.kind = 0 AND f.allocated_known = 1 AND f.nlink_known = 1 AND f.nlink > 1 THEN f.allocated_bytes ELSE 0 END), 0)
             FROM index_directory_entries e
             LEFT JOIN index_file_objects f ON f.id = e.file_object_id
             WHERE e.scope_id = ?1 AND e.dir_id = ?2",
            params![self.data_scope_id, dir_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )?;
        let (child_alloc, child_logical, child_files, child_dirs, child_shared, child_unknown): (i64, i64, i64, i64, i64, i64) = self.tx.query_row(
            "SELECT
                COALESCE(SUM(a.total_allocated), 0),
                COALESCE(SUM(a.total_logical), 0),
                COALESCE(SUM(a.file_count), 0),
                COALESCE(SUM(a.dir_count), 0),
                COALESCE(SUM(a.shared_bytes), 0),
                COALESCE(SUM(a.unknown_bytes), 0)
             FROM index_directories d
             JOIN index_directory_aggregates a ON a.dir_id = d.id AND a.scope_id = d.scope_id
             WHERE d.scope_id = ?1 AND d.parent_id = ?2",
            params![self.data_scope_id, dir_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                ))
            },
        )?;
        let new_totals = Totals {
            total_alloc: direct_alloc + child_alloc,
            total_logical: direct_logical + child_logical,
            files: direct_files + child_files,
            dirs: direct_dirs + child_dirs,
            shared: direct_shared + child_shared,
            unknown: direct_unknown + child_unknown,
        };
        let old: Option<(i64, i64, i64, i64, i64, i64)> = self
            .tx
            .prepare_cached(
                "SELECT total_allocated, total_logical, file_count, dir_count, shared_bytes, unknown_bytes
                 FROM index_directory_aggregates WHERE scope_id = ?1 AND dir_id = ?2",
            )?
            .query_row(params![self.data_scope_id, dir_id], |r| {
                Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?))
            })
            .optional()?;
        let old_totals = old
            .map(|(a, l, f, d, sh, un)| Totals {
                total_alloc: a,
                total_logical: l,
                files: f,
                dirs: d,
                shared: sh,
                unknown: un,
            })
            .unwrap_or_default();
        let depth = self.parent_id_and_depth(dir_id)?.1;
        self.tx.execute(
            "INSERT INTO index_directory_aggregates(scope_id, dir_id, total_allocated,
                total_logical, file_count, dir_count, direct_bytes, shared_bytes, unknown_bytes, newest_mtime_ns, depth)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10)
             ON CONFLICT(scope_id, dir_id) DO UPDATE SET
                total_allocated = excluded.total_allocated,
                total_logical = excluded.total_logical,
                file_count = excluded.file_count,
                dir_count = excluded.dir_count,
                direct_bytes = excluded.direct_bytes,
                shared_bytes = excluded.shared_bytes,
                unknown_bytes = excluded.unknown_bytes,
                depth = excluded.depth",
            params![
                self.data_scope_id,
                dir_id,
                new_totals.total_alloc,
                new_totals.total_logical,
                new_totals.files,
                new_totals.dirs,
                direct_alloc,
                new_totals.shared,
                new_totals.unknown,
                depth
            ],
        )?;
        let delta = Totals {
            total_alloc: new_totals.total_alloc - old_totals.total_alloc,
            total_logical: new_totals.total_logical - old_totals.total_logical,
            files: new_totals.files - old_totals.files,
            dirs: new_totals.dirs - old_totals.dirs,
            shared: new_totals.shared - old_totals.shared,
            unknown: new_totals.unknown - old_totals.unknown,
        };
        if delta == Totals::default() {
            return Ok(());
        }
        // Propagate delta to ancestors.
        let mut cur = self.parent_id_and_depth(dir_id)?.0;
        let mut guard = 0;
        while cur > 0 && guard < 4096 {
            guard += 1;
            self.tx.execute(
                "UPDATE index_directory_aggregates SET
                    total_allocated = MAX(0, total_allocated + ?3),
                    total_logical = MAX(0, total_logical + ?4),
                    file_count = MAX(0, file_count + ?5),
                    dir_count = MAX(0, dir_count + ?6),
                    shared_bytes = MAX(0, shared_bytes + ?7),
                    unknown_bytes = MAX(0, unknown_bytes + ?8)
                 WHERE scope_id = ?1 AND dir_id = ?2",
                params![
                    self.data_scope_id,
                    cur,
                    delta.total_alloc,
                    delta.total_logical,
                    delta.files,
                    delta.dirs,
                    delta.shared,
                    delta.unknown
                ],
            )?;
            let parent = self.parent_id_and_depth(cur)?.0;
            if parent == cur {
                break;
            }
            cur = parent;
        }
        Ok(())
    }
}

fn normalize_inside(root: &Path, path: &Path) -> Option<PathBuf> {
    let p = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    if p == root || p.starts_with(root) {
        Some(p)
    } else {
        None
    }
}

fn parent_path_of(root: &Path, path: &Path) -> Option<PathBuf> {
    if path == root {
        return None;
    }
    path.parent().map(|p| p.to_path_buf())
}

/// Load a stored change cursor for a scope.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredCursor {
    pub journal_kind: String,
    pub journal_id: String,
    pub cursor: i64,
    pub cursor_valid_from: i64,
    pub updated_ms: i64,
}

pub fn load_cursor(
    conn: &rusqlite::Connection,
    scope: &str,
) -> Result<Option<StoredCursor>> {
    let scope_info = load_scope(conn, scope)?;
    let Some(info) = scope_info else {
        return Ok(None);
    };
    let row = conn
        .query_row(
            "SELECT journal_kind, journal_id, cursor, cursor_valid_from, updated_ms
             FROM index_change_cursors WHERE volume_id = ?1 AND root_key = ?2",
            params![info.volume_id, scope],
            |r| {
                Ok(StoredCursor {
                    journal_kind: r.get(0)?,
                    journal_id: r.get(1)?,
                    cursor: r.get(2)?,
                    cursor_valid_from: r.get(3)?,
                    updated_ms: r.get(4)?,
                })
            },
        )
        .optional()?;
    Ok(row)
}

/// Persist dirty directory hints (used by watchers and crash recovery).
pub fn enqueue_dirty(
    conn: &rusqlite::Connection,
    scope: &str,
    paths: &[PathBuf],
    reason: &str,
    generation: i64,
) -> Result<u64> {
    let info = load_scope(conn, scope)?
        .ok_or_else(|| IndexError::Invalid("scope_missing".to_string()))?;
    let mut inserted = 0u64;
    for path in paths {
        inserted += conn.execute(
            "INSERT INTO index_dirty_directories(volume_id, root_key, path, reason, generation_first_seen)
             VALUES (?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(volume_id, root_key, path) DO UPDATE SET reason = excluded.reason",
            params![
                info.volume_id,
                scope,
                encode_path(path),
                reason,
                generation
            ],
        )? as u64;
    }
    Ok(inserted)
}

/// Full or incremental synchronization entry point used by the coordinator.
pub fn refresh_scope(
    db: &mut IndexDb,
    scope: &str,
    dirty: &[DirtyDir],
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
    cursor: Option<CursorUpdate>,
) -> Result<IncrementalReport> {
    refresh_scope_with_excludes(db, scope, dirty, cancel, cursor, Vec::new())
}

pub fn refresh_scope_with_excludes(
    db: &mut IndexDb,
    scope: &str,
    dirty: &[DirtyDir],
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
    cursor: Option<CursorUpdate>,
    exclude_paths: Vec<PathBuf>,
) -> Result<IncrementalReport> {
    let writer = IncrementalWriter::begin_with_excludes(db, scope, exclude_paths)?;
    writer.apply_dirty(dirty, cancel, cursor)
}

pub fn mark_dirty_paths_as_deleted(
    conn: &rusqlite::Connection,
    scope: &str,
) -> Result<()> {
    conn.execute(
        "DELETE FROM index_dirty_directories WHERE root_key = ?1",
        [scope],
    )?;
    Ok(())
}

pub fn decoded_dir_name(raw: &[u8]) -> String {
    decode_name(raw).to_string_lossy().into_owned()
}
