//! Derive business module views (disk tree + shared snapshot for large/dupes)
//! directly from a published SQLite inventory generation — no filesystem
//! directory enumeration (Batch A.1.1).
//!
//! One streaming pass over the index per scope builds the disk node tree and
//! the compact shared snapshot; packages/system-metadata subtrees are excluded
//! from both views using the same semantics as the direct disk walker.

use std::collections::{HashMap, HashSet};
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use muxlayer_cleanup::access;
use muxlayer_cleanup::disk::{self, DiskNode, DiskScanSnapshot, CATEGORY_COUNT};
use muxlayer_cleanup::scope::is_system_metadata_dir;
use muxlayer_cleanup::types::{InventoryScopeVersion, InventoryVersion};
use muxlayer_cleanup::snapshot::{
    child_dir_flags, PermissionDeniedGroup, ScanCounters, ScanCoverage, ScanSnapshot,
    ScanSnapshotMeta, SnapDir, SnapFile, DIR_HAS_GIT, DIR_HIDDEN, FILE_DATALESS, FILE_HIDDEN,
};

use crate::names::{display_name, encode_name};
use crate::query;
use crate::{IndexError, Result};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeriveScope {
    pub scope_fingerprint: String,
    pub root: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeriveOptions {
    pub scope_fingerprint: String,
    pub scope_kind: String,
    pub scope_label_key: String,
    pub roots: Vec<String>,
    pub roots_display: Vec<String>,
    pub volume_ids: Vec<String>,
    pub exclusions: Vec<String>,
    pub home: Option<std::path::PathBuf>,
    pub generation: u64,
    pub snapshot_min_bytes: u64,
    pub record_limit: usize,
    pub snapshot_id: String,
    pub now_ms: i64,
    pub coverage_partial: bool,
    pub permission_denied: u64,
    pub partial_reason: Option<String>,
    /// Revision of protection rules/authorization inputs captured by the
    /// caller when derivation started (R9-095). Non-zero in production.
    #[serde(default)]
    pub protection_revision: u64,
    /// Revision of scan/cleanup configuration inputs captured by the caller
    /// (thresholds, keep days, scope settings, algorithm versions).
    #[serde(default)]
    pub configuration_revision: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeriveStats {
    pub scopes: usize,
    pub directories: u64,
    pub file_entries: u64,
    pub unique_file_objects: u64,
    pub symlinks: u64,
    pub snapshot_files: u64,
    pub snapshot_truncated: bool,
    pub permission_denied: u64,
    pub elapsed_ms: u64,
}

#[derive(Debug)]
pub struct DerivedViews {
    pub disk: DiskScanSnapshot,
    pub snapshot: ScanSnapshot,
    pub stats: DeriveStats,
    /// Legacy `(scope_fingerprint, active_generation)` pairs.
    pub generations: Vec<(String, i64)>,
    /// Exact persisted input version captured inside the same read
    /// transaction as the derived rows. Publication must verify this version
    /// is still current instead of re-reading a later generation.
    pub inventory_version: InventoryVersion,
}

struct RawDir {
    id: i64,
    parent_id: i64,
    name: String,
    ino_hi: u64,
    ino_lo: u64,
    mtime_ns: Option<i64>,
}

struct LocalDir {
    id: i64,
    path: String,
    flags: u32,
    has_git: bool,
    hidden_system: bool,
    snap_idx: Option<usize>,
    node_idx: Option<usize>,
    pkg_owner: Option<i64>,
    is_pkg: bool,
}

fn parse_dev(volume_id: &str) -> u64 {
    volume_id
        .strip_prefix("dev:")
        .or_else(|| volume_id.strip_prefix("winvol:"))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}


fn ns_to_ms(ns: i64) -> i64 {
    ns.div_euclid(1_000_000)
}
fn ns_to_subsec(ns: i64) -> i64 {
    ns.rem_euclid(1_000_000_000)
}

fn empty_node(id: usize, path: String, name: String, parent: Option<usize>, depth: u32) -> DiskNode {
    DiskNode {
        id,
        path,
        name,
        parent,
        depth,
        logical_bytes: 0,
        allocated_bytes: 0,
        hardlinked_bytes: 0,
        file_count: 0,
        dir_count: 0,
        symlink_count: 0,
        inaccessible_count: 0,
        mount_point: false,
        package: false,
        categories: [0u64; CATEGORY_COUNT],
        children: Vec::new(),
        removed: false,
    }
}

pub fn derive_views(
    conn: &Connection,
    scopes: &[DeriveScope],
    opts: &DeriveOptions,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
) -> Result<DerivedViews> {
    // All queries (scope key, directory rows, .git markers, entries/objects)
    // must observe one immutable SQLite snapshot. A deferred read transaction
    // pins the WAL snapshot at the first SELECT; an already-open transaction
    // is reused (caller owns commit/rollback).
    if conn.is_autocommit() {
        let tx = rusqlite::Transaction::new_unchecked(
            conn,
            rusqlite::TransactionBehavior::Deferred,
        )?;
        let out = derive_views_inner(&tx, scopes, opts, cancel)?;
        tx.commit()?;
        Ok(out)
    } else {
        derive_views_inner(conn, scopes, opts, cancel)
    }
}

fn derive_views_inner(
    conn: &Connection,
    scopes: &[DeriveScope],
    opts: &DeriveOptions,
    cancel: Option<&(dyn Fn() -> bool + Sync)>,
) -> Result<DerivedViews> {
    let started = std::time::Instant::now();
    let multi = scopes.len() > 1;
    let mut stats = DeriveStats {
        scopes: scopes.len(),
        ..Default::default()
    };
    let mut generations: Vec<(String, i64)> = Vec::new();
    let mut snap_dirs: Vec<SnapDir> = Vec::new();
    let mut snap_files: Vec<SnapFile> = Vec::new();
    let mut nodes: Vec<DiskNode> = Vec::new();
    // Cross-scope physical object dedup: the same volume+object may appear
    // under multiple roots (hardlink); every path stays visible in the
    // snapshot, while physical bytes/count are attributed once globally.
    // The volume string is part of the key so even an unknown/zero device id
    // cannot merge objects from two different volumes.
    let mut seen_hardlinks: HashSet<(String, u64, u64)> = HashSet::new();
    let mut inventory_scopes: Vec<InventoryScopeVersion> = Vec::with_capacity(scopes.len());
    if multi {
        nodes.push(empty_node(0, String::new(), "多目录".to_string(), None, 0));
    }

    for (scope_index, ds) in scopes.iter().enumerate() {
        if cancel.map(|c| c()).unwrap_or(false) {
            return Err(IndexError::Busy("cancelled".to_string()));
        }
        let data_scope = query::data_scope_key(conn, &ds.scope_fingerprint)?;
        let scope_info = query::load_scope(conn, &ds.scope_fingerprint)?
            .ok_or_else(|| IndexError::Invalid("no_active_index".to_string()))?;
        generations.push((ds.scope_fingerprint.clone(), scope_info.active_generation));
        let storage_key = if scope_info.storage_key.is_empty() {
            data_scope.clone()
        } else {
            scope_info.storage_key.clone()
        };
        inventory_scopes.push(InventoryScopeVersion {
            scope_fingerprint: ds.scope_fingerprint.clone(),
            root: ds.root.clone(),
            volume_id: scope_info.volume_id.clone(),
            storage_key,
            generation: scope_info.active_generation.max(0) as u64,
            root_dir_id: scope_info.root_dir_id,
            coverage_partial: opts.coverage_partial,
        });
        let dev = parse_dev(&scope_info.volume_id);
        let root_dir_id = scope_info.root_dir_id;

        // ---- 1. Directory rows (single query, parents precede children) ----
        let mut raw: Vec<RawDir> = Vec::new();
        {
            let mut stmt = conn.prepare_cached(
                "SELECT id, parent_id, name, identity_hi, identity_lo, mtime_ns
                 FROM index_directories
                 WHERE scope_fingerprint = ?1
                 ORDER BY depth ASC, id ASC",
            )?;
            let rows = stmt.query_map([&data_scope], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                ))
            })?;
            for row in rows {
                let (id, parent_id, name_bytes, hi, lo, mtime) = row?;
                raw.push(RawDir {
                    id,
                    parent_id,
                    name: display_name(&name_bytes),
                    // SQLite INTEGER is signed 64-bit; cast back bit-for-bit
                    // so u64 values with the high bit set are preserved.
                    ino_hi: hi as u64,
                    ino_lo: lo as u64,
                    mtime_ns: mtime,
                });
            }
        }
        // `.git` directory children mark their parent (and descendants inherit
        // DIR_HAS_GIT via child_dir_flags) exactly like the direct walker.
        let mut git_parents: HashSet<i64> = HashSet::new();
        {
            let mut stmt = conn.prepare_cached(
                "SELECT DISTINCT dir_id FROM index_directory_entries
                 WHERE scope_fingerprint = ?1 AND kind = 1 AND name = ?2",
            )?;
            let marker = encode_name(std::ffi::OsStr::new(".git"));
            let rows = stmt.query_map(params![&data_scope, marker], |r| r.get::<_, i64>(0))?;
            for row in rows {
                git_parents.insert(row?);
            }
        }

        // ---- 2. Build local directory metadata, snap dirs and disk nodes ----
        let mut local: Vec<LocalDir> = Vec::with_capacity(raw.len());
        let mut gi_by_id: HashMap<i64, usize> = HashMap::with_capacity(raw.len());
        let mut package_desc: HashMap<i64, u64> = HashMap::new();
        let mut package_cat: HashMap<i64, usize> = HashMap::new();
        for (li, rd) in raw.iter().enumerate() {
            let parent_li = gi_by_id.get(&rd.parent_id).copied();
            let is_root = rd.id == root_dir_id || rd.parent_id == 0 || parent_li.is_none();
            let (path, parent_flags) = match parent_li {
                Some(p) if !is_root => {
                    let pdir = &local[p];
                    let pf = if git_parents.contains(&raw[p].id) {
                        pdir.flags | DIR_HAS_GIT
                    } else {
                        pdir.flags
                    };
                    (
                        format!("{}/{}", pdir.path.trim_end_matches('/'), rd.name),
                        pf,
                    )
                }
                _ => (ds.root.clone(), 0u32),
            };
            let hidden_name = rd.name.starts_with('.');
            let mut flags = if is_root {
                let mut f = if hidden_name { DIR_HIDDEN } else { 0 };
                if git_parents.contains(&rd.id) {
                    f |= DIR_HAS_GIT;
                }
                f
            } else {
                let mut f =
                    child_dir_flags(&rd.name, parent_flags, Path::new(&path), opts.home.as_deref());
                if git_parents.contains(&rd.id) {
                    f |= DIR_HAS_GIT;
                }
                f
            };
            if is_root && hidden_name {
                flags |= DIR_HIDDEN;
            }
            let hidden_system = is_system_metadata_dir(&rd.name)
                || parent_li.map(|p| local[p].hidden_system).unwrap_or(false);
            let parent_pkg = parent_li.and_then(|p| local[p].pkg_owner);
            let is_pkg = !is_root && disk::is_package_name(&rd.name);
            let pkg_owner = parent_pkg.or(if is_pkg { Some(rd.id) } else { None });
            if let (Some(pkg), Some(p)) = (parent_pkg, parent_li) {
                let _ = p;
                // Any directory below a package (including a nested package
                // look-alike) is accounted inside the outer package node.
                *package_desc.entry(pkg).or_insert(0) += 1;
            }
            // Snapshot: packages and system-metadata subtrees are not recorded
            // (same semantics as the direct walker / SnapshotBuilder).
            let snap_eligible = !hidden_system && parent_pkg.is_none() && !is_pkg;
            let snap_idx = if snap_eligible {
                let parent_snap = parent_li.and_then(|p| local[p].snap_idx);
                let idx = snap_dirs.len();
                snap_dirs.push(SnapDir {
                    path: path.clone(),
                    parent: parent_snap.map(|i| i as u32),
                    root_index: scope_index as u16,
                    flags,
                    mtime_ms: ns_to_ms(rd.mtime_ns.unwrap_or(0)),
                    mtime_nsec: ns_to_subsec(rd.mtime_ns.unwrap_or(0)),
                    dev,
                    ino: rd.ino_lo,
                    ino_hi: rd.ino_hi,
                    removed: false,
                });
                Some(idx)
            } else {
                None
            };
            // Disk node visibility: skip system metadata subtrees and anything
            // below a package. Package nodes themselves are visible leaves.
            let mut node_idx: Option<usize> = None;
            if !hidden_system && parent_pkg.is_none() {
                let parent_node = if is_root {
                    None
                } else {
                    parent_li.and_then(|p| local[p].node_idx)
                };
                if is_root || parent_node.is_some() {
                    let node_id = if !multi && is_root {
                        0
                    } else {
                        nodes.len()
                    };
                    let depth = if is_root {
                        0
                    } else {
                        parent_node.map(|p| nodes[p].depth + 1).unwrap_or(1)
                    };
                    let mut node = empty_node(
                        node_id,
                        path.clone(),
                        rd.name.clone(),
                        if is_root { None } else { parent_node },
                        depth,
                    );
                    node.package = is_pkg;
                    if multi && is_root {
                        node.parent = Some(0);
                        nodes[0].children.push(node_id);
                    } else if let Some(pn) = parent_node {
                        nodes[pn].children.push(node_id);
                    }
                    if node_id == nodes.len() {
                        nodes.push(node);
                    } else {
                        nodes[node_id] = node;
                    }
                    if is_pkg {
                        let parent_path = Path::new(&path)
                            .parent()
                            .map(|p| p.to_path_buf())
                            .unwrap_or_default();
                        let cat =
                            disk::categorize_derived(&rd.name, &parent_path, flags & DIR_HAS_GIT != 0, true);
                        package_cat.insert(rd.id, cat);
                    }
                    node_idx = Some(node_id);
                }
            }
            gi_by_id.insert(rd.id, li);
            local.push(LocalDir {
                id: rd.id,
                path: path.clone(),
                flags,
                has_git: flags & DIR_HAS_GIT != 0,
                hidden_system,
                snap_idx,
                node_idx,
                pkg_owner,
                is_pkg,
            });
        }
        // Package node dir_count = number of descendant directories inside it.
        for (pkg_id, count) in &package_desc {
            if let Some(&li) = gi_by_id.get(pkg_id) {
                if let Some(node_id) = local[li].node_idx {
                    nodes[node_id].dir_count = nodes[node_id].dir_count.saturating_add(*count);
                }
            }
        }
        stats.directories += raw.len() as u64;

        // ---- 3. Stream file/symlink entries once ----
        let mut stmt = conn.prepare_cached(
            "SELECT e.dir_id, e.name, e.kind,
                    f.logical_bytes, f.allocated_bytes, f.allocated_known,
                    f.mtime_ns, f.ctime_ns, f.identity_known, f.identity_hi, f.identity_lo,
                    f.nlink, f.nlink_known, f.dataless
             FROM index_directory_entries e
             LEFT JOIN index_file_objects f
               ON f.id = e.file_object_id AND f.scope_fingerprint = e.scope_fingerprint
             WHERE e.scope_fingerprint = ?1 AND e.kind IN (0, 2)",
        )?;
        let rows = stmt.query_map([&data_scope], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, Vec<u8>>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, Option<i64>>(4)?,
                r.get::<_, Option<i64>>(5)?,
                r.get::<_, Option<i64>>(6)?,
                r.get::<_, Option<i64>>(7)?,
                r.get::<_, Option<i64>>(8)?,
                r.get::<_, Option<i64>>(9)?,
                r.get::<_, Option<i64>>(10)?,
                r.get::<_, Option<i64>>(11)?,
                r.get::<_, Option<i64>>(12)?,
                r.get::<_, Option<i64>>(13)?,
            ))
        })?;
        let mut scope_files = 0u64;
        for row in rows {
            let (
                dir_id,
                name_bytes,
                kind,
                logical,
                allocated,
                allocated_known,
                mtime_ns,
                ctime_ns,
                ik,
                ihi,
                ilo,
                nlink,
                nlink_known,
                dataless,
            ) = row?;
            let Some(&li) = gi_by_id.get(&dir_id) else {
                continue;
            };
            if local[li].hidden_system {
                continue; // system-metadata subtrees are skipped entirely
            }
            let owner_li = local[li]
                .pkg_owner
                .and_then(|pid| gi_by_id.get(&pid).copied())
                .unwrap_or(li);
            let Some(node_id) = local[owner_li].node_idx else {
                continue;
            };
            if kind == 2 {
                stats.symlinks += 1;
                nodes[node_id].symlink_count += 1;
                continue;
            }
            scope_files += 1;
            let logical = logical.unwrap_or(0).max(0) as u64;
            let allocated = if allocated_known.unwrap_or(0) != 0 {
                allocated.unwrap_or(0).max(0) as u64
            } else {
                0
            };
            let identity_known = ik.unwrap_or(0) != 0;
            let ino_hi = ihi.unwrap_or(0) as u64;
            let ino = ilo.unwrap_or(0) as u64;
            let nlink_val = nlink.unwrap_or(1).max(1) as u64;
            let nlink_known = nlink_known.unwrap_or(0) != 0;
            let hardlinked = nlink_known && nlink_val > 1;
            let counted = if hardlinked && identity_known {
                seen_hardlinks.insert((scope_info.volume_id.clone(), ino_hi, ino))
            } else {
                true
            };
            if counted {
                stats.unique_file_objects += 1;
            }
            let name = display_name(&name_bytes);
            if counted {
                let cat = if local[owner_li].is_pkg {
                    package_cat
                        .get(&local[owner_li].id)
                        .copied()
                        .unwrap_or(0)
                } else {
                    disk::categorize_derived(
                        &name,
                        Path::new(&local[li].path),
                        local[li].has_git,
                        false,
                    )
                };
                let node = &mut nodes[node_id];
                node.allocated_bytes = node.allocated_bytes.saturating_add(allocated);
                node.logical_bytes = node.logical_bytes.saturating_add(logical);
                node.file_count += 1;
                if hardlinked {
                    node.hardlinked_bytes = node.hardlinked_bytes.saturating_add(allocated);
                }
                node.categories[cat] = node.categories[cat].saturating_add(allocated);
            }
            if logical >= opts.snapshot_min_bytes {
                if let Some(snap_dir_idx) = local[li].snap_idx {
                    if snap_files.len() >= opts.record_limit {
                        stats.snapshot_truncated = true;
                    } else {
                        let mut flags = 0u32;
                        if dataless.unwrap_or(0) != 0 {
                            flags |= FILE_DATALESS;
                        }
                        if name.starts_with('.') {
                            flags |= FILE_HIDDEN;
                        }
                        let mtime = mtime_ns.unwrap_or(0);
                        let ctime = ctime_ns.unwrap_or(0);
                        snap_files.push(SnapFile {
                            dir: snap_dir_idx as u32,
                            name,
                            size: logical,
                            allocated,
                            mtime_ms: ns_to_ms(mtime),
                            mtime_nsec: ns_to_subsec(mtime),
                            ctime_ms: ns_to_ms(ctime),
                            dev,
                            ino,
                            ino_hi,
                            nlink: if identity_known && nlink_known {
                                nlink_val as u32
                            } else {
                                1
                            },
                            flags,
                        });
                    }
                }
            }
        }
        stats.file_entries += scope_files;
        access::record_index_read(3, raw.len() as u64 + scope_files);
        let _ = &raw;
        let _ = &local;
    }

    // ---- 4. Bottom-up node aggregation ----
    let root_list: Vec<usize> = if multi {
        nodes[0].children.clone()
    } else {
        vec![0usize]
    };
    let mut post: Vec<usize> = Vec::with_capacity(nodes.len());
    let mut visited = vec![false; nodes.len()];
    let mut stack: Vec<(usize, bool)> = root_list.into_iter().rev().map(|r| (r, false)).collect();
    while let Some((id, expanded)) = stack.pop() {
        if id >= nodes.len() {
            continue;
        }
        if expanded {
            post.push(id);
            continue;
        }
        if visited[id] {
            continue;
        }
        visited[id] = true;
        stack.push((id, true));
        for &c in nodes[id].children.iter().rev() {
            stack.push((c, false));
        }
    }
    for id in 0..nodes.len() {
        if !visited[id] {
            post.push(id);
        }
    }
    for &id in &post {
        let children = nodes[id].children.clone();
        if id == 0 && multi {
            continue;
        }
        for c in children {
            let ch = &nodes[c];
            let (alloc, logical, hard, files, dirs, syms, cats) = (
                ch.allocated_bytes,
                ch.logical_bytes,
                ch.hardlinked_bytes,
                ch.file_count,
                ch.dir_count,
                ch.symlink_count,
                ch.categories,
            );
            let p = &mut nodes[id];
            p.allocated_bytes = p.allocated_bytes.saturating_add(alloc);
            p.logical_bytes = p.logical_bytes.saturating_add(logical);
            p.hardlinked_bytes = p.hardlinked_bytes.saturating_add(hard);
            p.file_count = p.file_count.saturating_add(files);
            p.dir_count = p.dir_count.saturating_add(dirs).saturating_add(1);
            p.symlink_count = p.symlink_count.saturating_add(syms);
            for i in 0..CATEGORY_COUNT {
                p.categories[i] = p.categories[i].saturating_add(cats[i]);
            }
        }
    }
    if multi {
        let roots = nodes[0].children.clone();
        for c in roots {
            let ch = &nodes[c];
            let (alloc, logical, hard, files, dirs, syms, cats) = (
                ch.allocated_bytes,
                ch.logical_bytes,
                ch.hardlinked_bytes,
                ch.file_count,
                ch.dir_count,
                ch.symlink_count,
                ch.categories,
            );
            let p = &mut nodes[0];
            p.allocated_bytes = p.allocated_bytes.saturating_add(alloc);
            p.logical_bytes = p.logical_bytes.saturating_add(logical);
            p.hardlinked_bytes = p.hardlinked_bytes.saturating_add(hard);
            p.file_count = p.file_count.saturating_add(files);
            p.dir_count = p.dir_count.saturating_add(dirs).saturating_add(1);
            p.symlink_count = p.symlink_count.saturating_add(syms);
            for i in 0..CATEGORY_COUNT {
                p.categories[i] = p.categories[i].saturating_add(cats[i]);
            }
        }
    }
    let root_node = nodes
        .first()
        .cloned()
        .unwrap_or_else(|| empty_node(0, String::new(), "empty".to_string(), None, 0));
    let duration_ms = started.elapsed().as_millis() as i64;
    let complete = !opts.coverage_partial;
    let partial_reason = if complete {
        None
    } else {
        opts.partial_reason
            .clone()
            .or_else(|| Some("coverage_partial".to_string()))
    };
    let counters = ScanCounters {
        directories_enumerated: 0,
        files_enumerated: 0,
        metadata_lookups: 0,
        cache_hits: 1,
        snapshot_reused: true,
        snapshot_reuse_reason: Some("derived_from_index".to_string()),
        full_rescan_count: 0,
        elapsed_ms: duration_ms,
        ..Default::default()
    };
    let permission_groups = if opts.permission_denied > 0 {
        vec![PermissionDeniedGroup {
            category: "permission_denied".to_string(),
            count: opts.permission_denied,
            samples: Vec::new(),
        }]
    } else {
        Vec::new()
    };
    let coverage = ScanCoverage {
        scope_kind: opts.scope_kind.clone(),
        scope_label_key: opts.scope_label_key.clone(),
        scope_fingerprint: opts.scope_fingerprint.clone(),
        roots_scanned: opts.roots.clone(),
        roots_display: if opts.roots_display.is_empty() {
            opts.roots.clone()
        } else {
            opts.roots_display.clone()
        },
        volume_ids: opts.volume_ids.clone(),
        volumes_discovered: 0,
        volumes_scanned: opts.volume_ids.len() as u32,
        skipped_volumes: Vec::new(),
        exclusions: opts.exclusions.clone(),
        directories_checked: stats.directories,
        files_checked: stats.file_entries,
        total_allocated_bytes: root_node.allocated_bytes,
        total_logical_bytes: root_node.logical_bytes,
        skipped_items: 0,
        permission_denied_dirs: opts.permission_denied,
        system_protected_skips: 0,
        user_excluded_items: 0,
        cloud_placeholders: 0,
        special_path_skips: 0,
        unknown_unattributed_bytes: None,
        complete,
        partial_reason: partial_reason.clone(),
        permission_groups: permission_groups.clone(),
        snapshot_id: Some(opts.snapshot_id.clone()),
        snapshot_min_recorded_bytes: opts.snapshot_min_bytes,
        recorded_files: snap_files.len() as u64,
        recorded_allocated_bytes: snap_files.iter().map(|f| f.allocated).sum(),
        recorded_logical_bytes: snap_files.iter().map(|f| f.size).sum(),
        totals_basis: "derived_from_index".to_string(),
        tree_truncated: false,
        tree_nodes_materialized: nodes.len() as u64,
        tree_nodes_omitted: 0,
        snapshot_truncated: stats.snapshot_truncated,
        counters: counters.clone(),
    };
    let disk_snapshot = DiskScanSnapshot {
        scan_id: opts.snapshot_id.clone(),
        root: if opts.roots.len() == 1 {
            opts.roots[0].clone()
        } else {
            "多目录".to_string()
        },
        root_id: 0,
        nodes,
        scanned_at_ms: opts.now_ms,
        duration_ms,
        state: "completed".to_string(),
        cancelled: false,
        errors: disk::DiskErrorCounts {
            permission_denied: opts.permission_denied,
            not_found: 0,
            other: 0,
            samples: Vec::new(),
            truncated: false,
        },
        total_logical_bytes: root_node.logical_bytes,
        total_allocated_bytes: root_node.allocated_bytes,
        total_files: root_node.file_count,
        total_dirs: root_node.dir_count,
        total_symlinks: root_node.symlink_count,
        inaccessible_dirs: 0,
        clone_uncertain: false,
        fs_type: "unknown".to_string(),
        read_only_volume: false,
        local_volume: true,
        network_volume: false,
        refreshed_at_ms: None,
        version: 1,
        coverage,
    };
    let recorded_allocated: u64 = snap_files.iter().map(|f| f.allocated).sum();
    let recorded_logical: u64 = snap_files.iter().map(|f| f.size).sum();
    let inventory_version = InventoryVersion {
        scopes: inventory_scopes,
        protection_revision: opts.protection_revision,
        configuration_revision: opts.configuration_revision,
    };
    let meta = ScanSnapshotMeta {
        snapshot_id: opts.snapshot_id.clone(),
        generation: opts.generation,
        scanned_at_ms: opts.now_ms,
        refreshed_at_ms: None,
        duration_ms,
        scope_kind: opts.scope_kind.clone(),
        scope_label_key: opts.scope_label_key.clone(),
        scope_fingerprint: opts.scope_fingerprint.clone(),
        roots: opts.roots.clone(),
        roots_display: opts.roots_display.clone(),
        volume_ids: opts.volume_ids.clone(),
        exclusions: opts.exclusions.clone(),
        min_recorded_size_bytes: opts.snapshot_min_bytes,
        state: "completed".to_string(),
        complete,
        partial_reason: partial_reason.clone(),
        version: 1,
        dirs_total: stats.directories,
        files_total: stats.file_entries,
        recorded_files: snap_files.len() as u64,
        recorded_allocated_bytes: recorded_allocated,
        recorded_logical_bytes: recorded_logical,
        totals_basis: "full_scan".to_string(),
        snapshot_record_truncated: stats.snapshot_truncated,
        incremental_refresh_count: 0,
        total_allocated_bytes: root_node.allocated_bytes,
        total_logical_bytes: root_node.logical_bytes,
        permission_denied: opts.permission_denied,
        cloud_placeholders: 0,
        excluded_items: 0,
        skipped_special_paths: 0,
        skipped_system_metadata: 0,
        permission_groups,
        denied_samples: Vec::new(),
        coverage_notes: vec!["derived_from_index".to_string()],
        inventory_version: Some(inventory_version.clone()),
    };
    stats.elapsed_ms = started.elapsed().as_millis() as u64;
    stats.permission_denied = opts.permission_denied;
    stats.snapshot_files = snap_files.len() as u64;
    Ok(DerivedViews {
        disk: disk_snapshot,
        snapshot: ScanSnapshot {
            meta,
            dirs: snap_dirs,
            files: snap_files,
        },
        stats,
        generations,
        inventory_version,
    })
}

/// Verify that every scope in `version` is still the published generation and
/// storage key in the index. Used before publishing derived business results
/// and when validating cached shared snapshots.
pub fn verify_inventory_version(
    conn: &Connection,
    version: &InventoryVersion,
) -> Result<bool> {
    if version.scopes.is_empty() {
        return Ok(false);
    }
    for expected in &version.scopes {
        let row: Option<(i64, String, String, i64)> = conn
            .query_row(
                "SELECT active_generation, storage_key, volume_id, root_dir_id
                 FROM index_scopes WHERE scope_fingerprint = ?1",
                [&expected.scope_fingerprint],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        let Some((active, storage_key, volume_id, root_dir_id)) = row else {
            return Ok(false);
        };
        let storage_key = if storage_key.is_empty() {
            expected.scope_fingerprint.clone()
        } else {
            storage_key
        };
        if active <= 0
            || active.max(0) as u64 != expected.generation
            || storage_key != expected.storage_key
            || volume_id != expected.volume_id
            || root_dir_id != expected.root_dir_id
        {
            return Ok(false);
        }
    }
    Ok(true)
}
