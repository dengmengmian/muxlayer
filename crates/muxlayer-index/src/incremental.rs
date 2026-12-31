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
use crate::writer::{
    compute_accounting_for_scope, now_ms, volume_id_for, CursorUpdate, SCANNER_VERSION,
};
use crate::{IndexError, Result};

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
    /// True when the whole subtree below this directory must be re-walked
    /// (e.g. FSEvents MustScanSubDirs / USN journal wrap range).
    pub recursive: bool,
}

impl DirtyDir {
    pub fn new(path: PathBuf, reason: &str) -> Self {
        Self {
            path,
            reason: reason.to_string(),
            recursive: false,
        }
    }

    pub fn recursive(path: PathBuf, reason: &str) -> Self {
        Self {
            path,
            reason: reason.to_string(),
            recursive: true,
        }
    }
}

pub struct IncrementalWriter<'a> {
    tx: Transaction<'a>,
    /// Public scope fingerprint (index_scopes / generations / cursors).
    scope: String,
    /// Storage key for row tables (equals scope unless a rebuild swapped it).
    data_scope: String,
    volume_id: String,
    root_path: PathBuf,
    root_dir_id: i64,
    generation: i64,
    pub report: IncrementalReport,
    dirty_roots: Vec<(PathBuf, bool)>,
    pending_errors: u64,
    exclude_paths: Vec<PathBuf>,
    pending_dir_deletions: Vec<(i64, i64)>,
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
                    "SELECT identity_known, identity_hi, identity_lo FROM index_directories WHERE id = ?1 AND scope_fingerprint = ?2",
                    params![info.root_dir_id, data_scope],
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
        })
    }

    fn table_exists_dir(&self, path: &Path) -> Result<bool> {
        // resolve_dir_path accepts the public scope fingerprint and resolves
        // the storage key internally; passing the storage key here would make
        // every existing directory look new (forcing recursive rescans).
        Ok(resolve_dir_path(&self.tx, &self.scope, path)?.is_some())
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
        let mut targets: Vec<(PathBuf, bool)> = Vec::new();
        let root = self.root_path.clone();
        for d in dirty {
            if cancel.map(|c| c()).unwrap_or(false) {
                self.tx.rollback()?;
                return Err(IndexError::Busy("cancelled".to_string()));
            }
            let p = normalize_inside(&root, &d.path);
            let Some(p) = p else {
                // Event outside the indexed scope: ignore, not an error.
                continue;
            };
            let in_db = self.table_exists_dir(&p)?;
            let is_dir_now = std::fs::symlink_metadata(&p)
                .map(|m| m.file_type().is_dir() && !m.file_type().is_symlink())
                .unwrap_or(false);
            if in_db || is_dir_now {
                // A directory that just appeared at this path was never
                // indexed here (moved in / created with content); walk its
                // subtree unless it is an already-indexed directory whose
                // identity/subtree is preserved.
                let recursive = d.recursive || !in_db;
                targets.push((p.clone(), recursive));
                if !in_db {
                    if let Some(parent) = p.parent() {
                        targets.push((normalize_inside(&root, parent).unwrap_or(root.clone()), false));
                    }
                }
                if recursive {
                    // Recursive subtree refresh expands while walking.
                    self.dirty_roots.push((p, true));
                }
            } else if let Some(parent) = p.parent() {
                if let Some(parent) = normalize_inside(&root, parent) {
                    targets.push((parent, false));
                }
            } else {
                targets.push((root.clone(), false));
            }
        }
        // Deduplicate and order by depth (parents first).
        targets.sort_by(|a, b| {
            a.0.components()
                .count()
                .cmp(&b.0.components().count())
                .then_with(|| a.0.cmp(&b.0))
        });
        let mut merged: Vec<(PathBuf, bool)> = Vec::with_capacity(targets.len());
        for (path, recursive) in targets {
            if let Some(last) = merged.last_mut() {
                if last.0 == path {
                    last.1 |= recursive;
                    continue;
                }
            }
            merged.push((path, recursive));
        }

        for (path, recursive) in merged {
            if cancel.map(|c| c()).unwrap_or(false) {
                self.tx.rollback()?;
                return Err(IndexError::Busy("cancelled".to_string()));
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
        let mut summary_json: Option<String> = None;
        if unchanged {
            // Reuse the previous summary without re-scanning millions of rows
            // for a no-change recheck.
            let prev: Option<String> = self
                .tx
                .query_row(
                    "SELECT summary_json FROM index_accounting
                     WHERE scope_fingerprint = ?1 ORDER BY generation DESC LIMIT 1",
                    [&self.data_scope],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(json) = prev {
                if serde_json::from_str::<muxlayer_cleanup::accounting::AccountingSummary>(&json).is_ok() {
                    summary_json = Some(json);
                }
            }
        }
        let summary_json = match summary_json {
            Some(j) => j,
            None => {
                let summary = compute_accounting_for_scope(&self.tx, &self.data_scope, self.pending_errors)?;
                serde_json::to_string(&summary).unwrap_or_else(|_| "{}".to_string())
            }
        };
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

    fn next_generation(&mut self) -> i64 {
        self.generation
    }

    fn parent_id_and_depth(&self, dir_id: i64) -> Result<(i64, i64)> {
        let row: Option<(i64, i64)> = self
            .tx
            .prepare_cached("SELECT parent_id, depth FROM index_directories WHERE id = ?1 AND scope_fingerprint = ?2")?
            .query_row(params![dir_id, self.data_scope], |r| Ok((r.get(0)?, r.get(1)?)))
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
                    self.tx.execute(
                        "DELETE FROM index_directory_entries WHERE scope_fingerprint = ?1 AND child_dir_id = ?2",
                        params![self.data_scope, dir_id],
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
                 WHERE scope_fingerprint = ?1 AND dir_id = ?2",
            )?;
            let rows = stmt.query_map(params![self.data_scope, dir_id], |r| {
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
        let mut seen: HashSet<Vec<u8>> = HashSet::new();
        let mut seen_child_dirs: HashSet<i64> = HashSet::new();
        let mut moved_from_parents: HashSet<i64> = HashSet::new();
        let mut new_child_dirs: Vec<PathBuf> = Vec::new();
        for entry in entries {
            let name_bytes = encode_name(&entry.name);
            seen.insert(name_bytes.clone());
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
                    }
                }
                EntryKind::File => {
                    let object_id = self.upsert_object(entry, generation)?;
                    let old = existing.get(&name_bytes).cloned();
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
                }
                EntryKind::Symlink | EntryKind::Other => {
                    let old = existing.get(&name_bytes).cloned();
                    if old.is_some() {
                        self.report.entries_updated += 1;
                    } else {
                        self.report.entries_added += 1;
                    }
                    let object_id = if entry.kind == EntryKind::Symlink {
                        Some(self.upsert_object(entry, generation)?)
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
            self.tx.execute(
                "DELETE FROM index_directory_entries WHERE scope_fingerprint = ?1 AND dir_id = ?2 AND name = ?3",
                params![self.data_scope, dir_id, name],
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
                    self.delete_orphan_object(*obj)?;
                    self.refresh_surviving_object_nlink(*obj)?;
                }
            }
            self.report.entries_removed += 1;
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
                     WHERE scope_fingerprint = ?1 AND identity_known = 1 AND identity_hi = ?2 AND identity_lo = ?3",
                )?
                .query_row(
                    params![self.data_scope, entry.ino_hi as i64, entry.ino as i64],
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
                            flags = ?7, generation = ?8
                         WHERE id = ?1",
                        params![
                            id,
                            parent_id,
                            name,
                            new_depth,
                            entry.mtime_ns,
                            entry.ctime_ns,
                            entry.flags as i64,
                            self.generation
                        ],
                    )?;
                    // Remove the stale entry in the old parent if present.
                    self.tx.execute(
                        "DELETE FROM index_directory_entries WHERE scope_fingerprint = ?1 AND dir_id = ?2 AND child_dir_id = ?3",
                        params![self.data_scope, old_parent, id],
                    )?;
                    self.adjust_subtree_depth(id, new_depth - old_depth)?;
                    moved_from_parents.insert(old_parent);
                } else {
                    // Renamed in place: drop the old name entry if it pointed here.
                    self.tx.execute(
                        "DELETE FROM index_directory_entries WHERE scope_fingerprint = ?1 AND dir_id = ?2 AND child_dir_id = ?3 AND name != ?4",
                        params![self.data_scope, parent_id, id, name],
                    )?;
                    self.update_dir_row(id, parent_id, name, entry)?;
                }
                return Ok(id);
            }
        }
        // 3. Insert new directory row.
        let parent_depth = self.parent_id_and_depth(parent_id)?.1;
        self.tx.execute(
            "INSERT INTO index_directories(scope_fingerprint, volume_id, parent_id, depth, name,
                identity_known, identity_hi, identity_lo, mtime_ns, ctime_ns, flags, generation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                self.data_scope,
                self.volume_id,
                parent_id,
                parent_depth + 1,
                name,
                entry.identity_known as i64,
                entry.ino_hi as i64,
                entry.ino as i64,
                entry.mtime_ns,
                entry.ctime_ns,
                entry.flags as i64,
                self.generation
            ],
        )?;
        let id = self.tx.last_insert_rowid();
        self.tx.execute(
            "INSERT OR IGNORE INTO index_directory_aggregates(scope_fingerprint, dir_id, generation, depth)
             VALUES (?1, ?2, ?3, ?4)",
            params![self.data_scope, id, self.generation, parent_depth + 1],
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
                flags = ?9, generation = ?10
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
                entry.flags as i64,
                self.generation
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
        generation: i64,
    ) -> Result<()> {
        self.tx.execute(
            "INSERT INTO index_directory_entries(scope_fingerprint, dir_id, name, kind, file_object_id, child_dir_id, generation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
             ON CONFLICT(dir_id, name) DO UPDATE SET
                kind = excluded.kind,
                file_object_id = excluded.file_object_id,
                child_dir_id = excluded.child_dir_id,
                generation = excluded.generation",
            params![
                self.data_scope,
                dir_id,
                name,
                kind.as_u8() as i64,
                file_object_id,
                child_dir_id,
                generation
            ],
        )?;
        Ok(())
    }

    fn upsert_object(&self, entry: &DirScanEntry, generation: i64) -> Result<i64> {
        let kind = entry.kind.as_u8() as i64;
        if entry.identity_known {
            let mut stmt = self.tx.prepare_cached(
                "INSERT INTO index_file_objects(scope_fingerprint, volume_id, identity_known,
                    identity_hi, identity_lo, kind, nlink, nlink_known, logical_bytes,
                    allocated_bytes, allocated_known, mtime_ns, ctime_ns, flags, dataless,
                    clone_id, clone_known, clone_ref_count, ext_flags, generation)
                 VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
                 ON CONFLICT(scope_fingerprint, identity_known, identity_hi, identity_lo) WHERE identity_known = 1
                 DO UPDATE SET
                    kind = excluded.kind, nlink = excluded.nlink, nlink_known = excluded.nlink_known,
                    logical_bytes = excluded.logical_bytes, allocated_bytes = excluded.allocated_bytes,
                    allocated_known = excluded.allocated_known, mtime_ns = excluded.mtime_ns,
                    ctime_ns = excluded.ctime_ns, flags = excluded.flags, dataless = excluded.dataless,
                    clone_id = excluded.clone_id, clone_known = excluded.clone_known,
                    clone_ref_count = excluded.clone_ref_count, ext_flags = excluded.ext_flags,
                    generation = excluded.generation
                 RETURNING id",
            )?;
            let id: i64 = stmt.query_row(
                params![
                    self.data_scope,
                    self.volume_id,
                    entry.ino_hi as i64,
                    entry.ino as i64,
                    kind,
                    entry.nlink as i64,
                    entry.nlink_known as i64,
                    entry.logical_bytes as i64,
                    entry.allocated_bytes as i64,
                    entry.allocated_known as i64,
                    entry.mtime_ns,
                    entry.ctime_ns,
                    entry.flags as i64,
                    entry.dataless as i64,
                    entry.clone_id as i64,
                    entry.clone_known as i64,
                    entry.clone_ref_count as i64,
                    entry.ext_flags as i64,
                    generation
                ],
                |r| r.get(0),
            )?;
            Ok(id)
        } else {
            let mut stmt = self.tx.prepare_cached(
                "INSERT INTO index_file_objects(scope_fingerprint, volume_id, identity_known,
                    identity_hi, identity_lo, kind, nlink, nlink_known, logical_bytes,
                    allocated_bytes, allocated_known, mtime_ns, ctime_ns, flags, dataless,
                    clone_id, clone_known, clone_ref_count, ext_flags, generation)
                 VALUES (?1, ?2, 0, 0, 0, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17)
                 RETURNING id",
            )?;
            let id: i64 = stmt.query_row(
                params![
                    self.data_scope,
                    self.volume_id,
                    kind,
                    entry.nlink as i64,
                    entry.nlink_known as i64,
                    entry.logical_bytes as i64,
                    entry.allocated_bytes as i64,
                    entry.allocated_known as i64,
                    entry.mtime_ns,
                    entry.ctime_ns,
                    entry.flags as i64,
                    entry.dataless as i64,
                    entry.clone_id as i64,
                    entry.clone_known as i64,
                    entry.clone_ref_count as i64,
                    entry.ext_flags as i64,
                    generation
                ],
                |r| r.get(0),
            )?;
            Ok(id)
        }
    }

    fn refresh_surviving_object_nlink(&self, object_id: i64) -> Result<()> {
        let remaining: Option<(i64, Vec<u8>)> = self
            .tx
            .prepare_cached(
                "SELECT dir_id, name FROM index_directory_entries WHERE scope_fingerprint = ?1 AND file_object_id = ?2 LIMIT 1",
            )?
            .query_row(params![self.data_scope, object_id], |r| Ok((r.get(0)?, r.get(1)?)))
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
                            kind = ?2, nlink = ?3, nlink_known = ?4,
                            logical_bytes = ?5, allocated_bytes = ?6, allocated_known = ?7,
                            mtime_ns = ?8, ctime_ns = ?9, flags = ?10, dataless = ?11,
                            clone_id = ?12, clone_known = ?13, clone_ref_count = ?14, ext_flags = ?15,
                            generation = ?16
                         WHERE id = ?1 AND scope_fingerprint = ?17",
                        params![
                            object_id,
                            entry.kind.as_u8() as i64,
                            entry.nlink as i64,
                            entry.nlink_known as i64,
                            entry.logical_bytes as i64,
                            entry.allocated_bytes as i64,
                            entry.allocated_known as i64,
                            entry.mtime_ns,
                            entry.ctime_ns,
                            entry.flags as i64,
                            entry.dataless as i64,
                            entry.clone_id as i64,
                            entry.clone_known as i64,
                            entry.clone_ref_count as i64,
                            entry.ext_flags as i64,
                            self.generation,
                            self.data_scope
                        ],
                    )?;
                    return Ok(());
                }
            }
        }
        if let Some(nlink) = muxlayer_cleanup::inventory::file_link_count(&path) {
            self.tx.execute(
                "UPDATE index_file_objects SET nlink = ?2, nlink_known = 1 WHERE id = ?1 AND scope_fingerprint = ?3",
                params![object_id, nlink as i64, self.data_scope],
            )?;
        }
        Ok(())
    }

    fn delete_orphan_object(&self, object_id: i64) -> Result<()> {
        let referenced: i64 = self.tx.query_row(
            "SELECT COUNT(*) FROM index_directory_entries WHERE scope_fingerprint = ?1 AND file_object_id = ?2",
            params![self.data_scope, object_id],
            |r| r.get(0),
        )?;
        if referenced == 0 {
            // Unknown-identity objects are per-entry and can be removed; known
            // identity objects with zero entries are also unreachable.
            self.tx.execute(
                "DELETE FROM index_file_objects WHERE id = ?1 AND scope_fingerprint = ?2",
                params![object_id, self.data_scope],
            )?;
        }
        Ok(())
    }

    fn delete_subtree(&self, root_dir_id: i64) -> Result<()> {
        let mut ids: Vec<i64> = Vec::new();
        {
            let mut stmt = self.tx.prepare_cached(
                "WITH RECURSIVE sub(id) AS (
                    SELECT ?1
                    UNION ALL
                    SELECT d.id FROM index_directories d JOIN sub ON d.parent_id = sub.id
                    WHERE d.scope_fingerprint = ?2
                 )
                 SELECT id FROM sub",
            )?;
            let rows = stmt.query_map(params![root_dir_id, self.data_scope], |r| r.get::<_, i64>(0))?;
            for id in rows {
                ids.push(id?);
            }
        }
        for dir_id in &ids {
            let mut stmt = self.tx.prepare_cached(
                "SELECT file_object_id FROM index_directory_entries WHERE scope_fingerprint = ?1 AND dir_id = ?2 AND file_object_id IS NOT NULL",
            )?;
            let objs: Vec<i64> = stmt
                .query_map(params![self.data_scope, dir_id], |r| r.get(0))?
                .collect::<std::result::Result<Vec<_>, _>>()?;
            self.tx.execute(
                "DELETE FROM index_directory_entries WHERE scope_fingerprint = ?1 AND dir_id = ?2",
                params![self.data_scope, dir_id],
            )?;
            for obj in objs {
                self.delete_orphan_object(obj)?;
            }
            self.tx.execute(
                "DELETE FROM index_directory_aggregates WHERE scope_fingerprint = ?1 AND dir_id = ?2",
                params![self.data_scope, dir_id],
            )?;

        }
        for dir_id in &ids {
            self.tx.execute(
                "DELETE FROM index_directories WHERE scope_fingerprint = ?1 AND id = ?2",
                params![self.data_scope, dir_id],
            )?;
        }
        self.tx.execute(
            "DELETE FROM index_directory_entries WHERE scope_fingerprint = ?1 AND child_dir_id = ?2",
            params![self.data_scope, root_dir_id],
        )?;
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
                WHERE d.scope_fingerprint = ?2
             )
             UPDATE index_directories SET depth = depth + ?3
             WHERE scope_fingerprint = ?2 AND id IN (SELECT id FROM sub)",
            params![root_dir_id, self.data_scope, delta],
        )?;
        self.tx.execute(
            "WITH RECURSIVE sub(id) AS (
                SELECT ?1
                UNION ALL
                SELECT d.id FROM index_directories d JOIN sub ON d.parent_id = sub.id
                WHERE d.scope_fingerprint = ?2
             )
             UPDATE index_directory_aggregates SET depth = depth + ?3
             WHERE scope_fingerprint = ?2 AND dir_id IN (SELECT id FROM sub)",
            params![root_dir_id, self.data_scope, delta],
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
                    "SELECT parent_id FROM index_directories WHERE scope_fingerprint = ?1 AND id = ?2",
                )?
                .query_row(params![self.data_scope, child], |r| r.get(0))
                .optional()?;
            let Some(current_parent) = parent else {
                continue;
            };
            if current_parent != old_parent {
                // Directory was moved to another parent during this batch.
                continue;
            }
            let other_refs: i64 = self.tx.query_row(
                "SELECT COUNT(*) FROM index_directory_entries
                 WHERE scope_fingerprint = ?1 AND child_dir_id = ?2 AND dir_id != ?3",
                params![self.data_scope, child, old_parent],
                |r| r.get(0),
            )?;
            if other_refs > 0 {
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
             WHERE e.scope_fingerprint = ?1 AND e.dir_id = ?2",
            params![self.data_scope, dir_id],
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
             JOIN index_directory_aggregates a ON a.dir_id = d.id AND a.scope_fingerprint = d.scope_fingerprint
             WHERE d.scope_fingerprint = ?1 AND d.parent_id = ?2",
            params![self.data_scope, dir_id],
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
                 FROM index_directory_aggregates WHERE scope_fingerprint = ?1 AND dir_id = ?2",
            )?
            .query_row(params![self.data_scope, dir_id], |r| {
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
            "INSERT INTO index_directory_aggregates(scope_fingerprint, dir_id, generation, total_allocated,
                total_logical, file_count, dir_count, direct_bytes, shared_bytes, unknown_bytes, newest_mtime_ns, depth)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, NULL, ?11)
             ON CONFLICT(scope_fingerprint, dir_id) DO UPDATE SET
                generation = excluded.generation,
                total_allocated = excluded.total_allocated,
                total_logical = excluded.total_logical,
                file_count = excluded.file_count,
                dir_count = excluded.dir_count,
                direct_bytes = excluded.direct_bytes,
                shared_bytes = excluded.shared_bytes,
                unknown_bytes = excluded.unknown_bytes,
                depth = excluded.depth",
            params![
                self.data_scope,
                dir_id,
                self.generation,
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
                "UPDATE index_directory_aggregates SET generation = ?3,
                    total_allocated = MAX(0, total_allocated + ?4),
                    total_logical = MAX(0, total_logical + ?5),
                    file_count = MAX(0, file_count + ?6),
                    dir_count = MAX(0, dir_count + ?7),
                    shared_bytes = MAX(0, shared_bytes + ?8),
                    unknown_bytes = MAX(0, unknown_bytes + ?9)
                 WHERE scope_fingerprint = ?1 AND dir_id = ?2",
                params![
                    self.data_scope,
                    cur,
                    self.generation,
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
