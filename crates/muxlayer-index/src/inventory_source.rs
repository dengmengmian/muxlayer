//! Persisted-index implementation of the shared cleanup inventory source.
//!
//! All reads happen inside one deferred read transaction so Smart, Developer
//! and ecosystem consumers observe a single published generation. Directory
//! enumeration never touches the filesystem; rows are read from SQLite and
//! counted through `muxlayer_cleanup::access`.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use rusqlite::{params, params_from_iter, Connection, OptionalExtension};

use muxlayer_cleanup::access;
use muxlayer_cleanup::inventory_source::{
    classify_project_rel_path, InventorySource, MarkerHit, PathFacts, ProjectSizeRequest,
    ProjectSizeResult, SourceEntry, SourceKind,
};
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::types::{InventoryScopeVersion, InventoryVersion, ScanIdentity};

use crate::names::{decode_name, display_name, encode_name};
use crate::query::{self, ScopeInfo};
use crate::IndexError;

pub struct IndexInventorySource {
    conn: Mutex<Connection>,
    scopes: Vec<ScopeInfo>,
    version: InventoryVersion,
    dir_cache: Mutex<HashMap<PathBuf, Option<ResolvedDir>>>,
    /// Storage keys whose active published coverage is partial/cancelled/missing.
    partial_keys: HashSet<String>,
}

#[derive(Clone)]
struct ResolvedDir {
    data_scope: String,
    path: PathBuf,
    dir_id: i64,
    volume_id: String,
    dev: u64,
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

fn kind_from_kind(kind: i64) -> SourceKind {
    match kind {
        0 => SourceKind::File,
        1 => SourceKind::Dir,
        2 => SourceKind::Symlink,
        _ => SourceKind::Other,
    }
}

fn file_facts(
    kind: i64,
    logical: i64,
    allocated: i64,
    allocated_known: Option<i64>,
    mtime_ns: Option<i64>,
    identity_known: Option<i64>,
    identity_hi: Option<i64>,
    identity_lo: Option<i64>,
    volume_id: &str,
) -> PathFacts {
    match kind {
        2 => PathFacts {
            kind: "symlink".to_string(),
            accessible: false,
            size_known: true,
            mtime_ms: mtime_ns.map(ns_to_ms),
            error: Some("symlink".to_string()),
            ..Default::default()
        },
        0 => {
            let alloc_known = allocated_known.unwrap_or(0) != 0;
            let id_known = identity_known.unwrap_or(0) != 0;
            let ino_hi = identity_hi.unwrap_or(0) as u64;
            let ino = identity_lo.unwrap_or(0) as u64;
            let alloc = if alloc_known { allocated.max(0) as u64 } else { 0 };
            let logical = logical.max(0) as u64;
            PathFacts {
                kind: "file".to_string(),
                accessible: true,
                size_known: alloc_known,
                allocated_bytes: alloc,
                logical_bytes: logical,
                files: 1,
                mtime_ms: mtime_ns.map(ns_to_ms),
                identity: if id_known {
                    Some(ScanIdentity {
                        dev: parse_dev(volume_id),
                        ino,
                        ino_hi,
                        size: logical,
                        blocks: alloc / 512,
                        mtime_ms: ns_to_ms(mtime_ns.unwrap_or(0)),
                        regular: true,
                    })
                } else {
                    None
                },
                error: None,
            }
        }
        _ => PathFacts {
            kind: "other".to_string(),
            accessible: false,
            size_known: false,
            error: Some("unsupported_kind".to_string()),
            ..Default::default()
        },
    }
}

impl IndexInventorySource {
    /// Open a consistent read transaction over `conn` and bind it to the
    /// listed published scopes. `scopes` must be the smallest representation
    /// of the requested roots (usually the coordinator's active scopes).
    pub fn new(conn: Connection, scope_fingerprints: &[String]) -> Result<Self, IndexError> {
        Self::new_with_revisions(conn, scope_fingerprints, 0, 0)
    }

    /// Open a consistent read transaction and bind the caller's current
    /// protection/configuration revisions to the returned inventory version
    /// (R9-095).
    pub fn new_with_revisions(
        conn: Connection,
        scope_fingerprints: &[String],
        protection_revision: u64,
        configuration_revision: u64,
    ) -> Result<Self, IndexError> {
        conn.execute_batch("BEGIN DEFERRED")?;
        let mut scopes = Vec::new();
        let mut versions = Vec::new();
        let mut partial_keys = HashSet::new();
        for fp in scope_fingerprints {
            let Some(info) = query::load_scope(&conn, fp)? else {
                let _ = conn.execute_batch("ROLLBACK");
                return Err(IndexError::Invalid("no_active_index".to_string()));
            };
            let data_scope = query::data_scope_key(&conn, fp)?;
            let storage_key = if info.storage_key.is_empty() {
                data_scope.clone()
            } else {
                info.storage_key.clone()
            };
            let partial = crate::sync::load_coverage(&conn, fp)
                .map(|c| c.coverage_state != "complete")
                .unwrap_or(true);
            if partial {
                partial_keys.insert(data_scope.clone());
            }
            versions.push(InventoryScopeVersion {
                scope_fingerprint: info.scope_fingerprint.clone(),
                root: info.root_path.to_string_lossy().into_owned(),
                volume_id: info.volume_id.clone(),
                storage_key,
                generation: info.active_generation.max(0) as u64,
                root_dir_id: info.root_dir_id,
                coverage_partial: partial,
            });
            scopes.push(info);
        }
        Ok(Self {
            conn: Mutex::new(conn),
            scopes,
            version: InventoryVersion {
                scopes: versions,
                protection_revision,
                configuration_revision,
            },
            dir_cache: Mutex::new(HashMap::new()),
            partial_keys,
        })
    }

    fn is_partial(&self, data_scope: &str) -> bool {
        self.partial_keys.contains(data_scope)
    }

    fn scope_for(&self, path: &Path) -> Option<&ScopeInfo> {
        self.scopes
            .iter()
            .filter(|s| path == s.root_path || path.starts_with(&s.root_path))
            .max_by_key(|s| s.root_path.components().count())
    }

    fn resolve_dir_with(
        &self,
        conn: &Connection,
        path: &Path,
    ) -> Option<ResolvedDir> {
        if let Ok(cache) = self.dir_cache.lock() {
            if let Some(hit) = cache.get(path) {
                return hit.clone();
            }
        }
        let out = self.resolve_dir_uncached(conn, path);
        if let Ok(mut cache) = self.dir_cache.lock() {
            if cache.len() > 4096 {
                cache.clear();
            }
            cache.insert(path.to_path_buf(), out.clone());
        }
        out
    }

    fn resolve_dir_uncached(&self, conn: &Connection, path: &Path) -> Option<ResolvedDir> {
        let scope = self.scope_for(path)?;
        let data_scope = query::data_scope_key(conn, &scope.scope_fingerprint).ok()?;
        let volume_id = scope.volume_id.clone();
        let dev = parse_dev(&volume_id);
        // Build ancestor chain from scope root down to the target path, reusing
        // cached prefixes so sibling lookups never re-resolve the root chain.
        let rel = path.strip_prefix(&scope.root_path).ok()?;
        let mut prefixes: Vec<(PathBuf, Option<std::ffi::OsString>)> = Vec::new();
        let mut cur = scope.root_path.clone();
        prefixes.push((cur.clone(), None));
        for comp in rel.components() {
            let name = comp.as_os_str().to_os_string();
            cur.push(&name);
            prefixes.push((cur.clone(), Some(name)));
        }
        let mut parent_dir_id = scope.root_dir_id;
        let mut data_scope_opt = Some(data_scope);
        for (idx, (prefix, name)) in prefixes.iter().enumerate() {
            if let Ok(cache) = self.dir_cache.lock() {
                if let Some(hit) = cache.get(prefix) {
                    if let Some(h) = hit {
                        parent_dir_id = h.dir_id;
                        continue;
                    }
                }
            }
            let dir_id = if idx == 0 {
                scope.root_dir_id
            } else {
                let key = data_scope_opt.as_deref()?;
                let raw = encode_name(name.as_ref()?);
                access::record_index_read(1, 1);
                conn.query_row(
                    "SELECT id FROM index_directories WHERE scope_fingerprint = ?1 AND parent_id = ?2 AND name = ?3",
                    params![key, parent_dir_id, raw],
                    |r| r.get::<_, i64>(0),
                )
                .optional()
                .ok()
                .flatten()?
            };
            parent_dir_id = dir_id;
            let resolved = ResolvedDir {
                data_scope: data_scope_opt.clone()?,
                path: prefix.clone(),
                dir_id,
                volume_id: volume_id.clone(),
                dev,
            };
            if let Ok(mut cache) = self.dir_cache.lock() {
                if cache.len() > 8192 {
                    cache.clear();
                }
                cache.insert(prefix.clone(), Some(resolved));
            }
            let _ = &mut data_scope_opt;
        }
        // Recompute the final resolved entry (guaranteed cached above).
        if let Ok(cache) = self.dir_cache.lock() {
            if let Some(hit) = cache.get(path) {
                return hit.clone();
            }
        }
        let dir_id = parent_dir_id;
        Some(ResolvedDir {
            data_scope: data_scope_opt?,
            path: path.to_path_buf(),
            dir_id,
            volume_id,
            dev,
        })
    }

    fn dir_facts(&self, conn: &Connection, rd: &ResolvedDir) -> PathFacts {
        let row: Option<(Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<i64>, i64, i64, i64)> = conn
            .query_row(
                "SELECT a.total_allocated, a.total_logical, a.file_count, a.newest_mtime_ns,
                        d.mtime_ns, d.identity_known, d.identity_hi, d.identity_lo
                 FROM index_directories d
                 LEFT JOIN index_directory_aggregates a
                   ON a.dir_id = d.id AND a.scope_fingerprint = d.scope_fingerprint
                 WHERE d.id = ?1 AND d.scope_fingerprint = ?2",
                params![rd.dir_id, rd.data_scope],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                },
            )
            .optional()
            .ok()
            .flatten();
        access::record_index_read(1, row.is_some() as u64);
        let Some((alloc, logical, files, newest, mtime, ik, hi, lo)) = row else {
            return PathFacts {
                accessible: false,
                error: Some("not_in_inventory".to_string()),
                ..Default::default()
            };
        };
        if alloc.is_none() {
            return PathFacts {
                kind: "dir".to_string(),
                accessible: false,
                size_known: false,
                mtime_ms: newest.or(mtime).map(ns_to_ms),
                error: Some("inventory_aggregate_missing".to_string()),
                ..Default::default()
            };
        }
        PathFacts {
            kind: "dir".to_string(),
            accessible: true,
            size_known: true,
            allocated_bytes: alloc.unwrap_or(0).max(0) as u64,
            logical_bytes: logical.unwrap_or(0).max(0) as u64,
            files: files.unwrap_or(0).max(0) as u64,
            mtime_ms: newest.or(mtime).map(ns_to_ms),
            identity: if ik != 0 {
                Some(ScanIdentity {
                    dev: rd.dev,
                    ino: lo as u64,
                    ino_hi: hi as u64,
                    size: 0,
                    blocks: 0,
                    mtime_ms: mtime.unwrap_or(0).div_euclid(1_000_000),
                    regular: false,
                })
            } else {
                None
            },
            error: None,
        }
    }

    fn file_facts_by_path(&self, conn: &Connection, path: &Path) -> Option<PathFacts> {
        let parent = path.parent()?;
        let name = path.file_name()?;
        let rd = self.resolve_dir_with(conn, parent)?;
        let raw = encode_name(name);
        let row: Option<(i64, i64, i64, Option<i64>, Option<i64>, Option<i64>, Option<i64>, Option<i64>)> = conn
            .query_row(
                "SELECT e.kind, COALESCE(f.logical_bytes,0), COALESCE(f.allocated_bytes,0),
                        f.allocated_known, f.mtime_ns, f.identity_known, f.identity_hi, f.identity_lo
                 FROM index_directory_entries e
                 LEFT JOIN index_file_objects f
                   ON f.id = e.file_object_id AND f.scope_fingerprint = e.scope_fingerprint
                 WHERE e.scope_fingerprint = ?1 AND e.dir_id = ?2 AND e.name = ?3",
                params![rd.data_scope, rd.dir_id, raw],
                |r| {
                    Ok((
                        r.get(0)?,
                        r.get(1)?,
                        r.get(2)?,
                        r.get(3)?,
                        r.get(4)?,
                        r.get(5)?,
                        r.get(6)?,
                        r.get(7)?,
                    ))
                },
            )
            .optional()
            .ok()
            .flatten();
        access::record_index_read(1, row.is_some() as u64);
        let (kind, logical, allocated, known, mtime, ik, hi, lo) = row?;
        if kind == 1 {
            return None;
        }
        Some(file_facts(
            kind,
            logical,
            allocated,
            known,
            mtime,
            ik,
            hi,
            lo,
            &rd.volume_id,
        ))
    }

    fn list_dir_with(&self, conn: &Connection, rd: &ResolvedDir) -> Result<Vec<SourceEntry>, String> {
        let mut stmt = conn
            .prepare_cached(
                "SELECT e.name, e.kind, e.child_dir_id,
                        COALESCE(f.logical_bytes,0), COALESCE(f.allocated_bytes,0),
                        f.allocated_known, f.mtime_ns, f.identity_known, f.identity_hi, f.identity_lo,
                        d.mtime_ns, a.total_allocated, a.total_logical, a.file_count, a.newest_mtime_ns
                 FROM index_directory_entries e
                 LEFT JOIN index_file_objects f
                   ON f.id = e.file_object_id AND f.scope_fingerprint = e.scope_fingerprint
                 LEFT JOIN index_directories d
                   ON d.id = e.child_dir_id AND d.scope_fingerprint = e.scope_fingerprint
                 LEFT JOIN index_directory_aggregates a
                   ON a.dir_id = e.child_dir_id AND a.scope_fingerprint = e.scope_fingerprint
                 WHERE e.scope_fingerprint = ?1 AND e.dir_id = ?2
                 ORDER BY e.name ASC",
            )
            .map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params![rd.data_scope, rd.dir_id], |r| {
                Ok((
                    r.get::<_, Vec<u8>>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Option<i64>>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, Option<i64>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                    r.get::<_, Option<i64>>(8)?,
                    r.get::<_, Option<i64>>(9)?,
                    r.get::<_, Option<i64>>(10)?,
                    r.get::<_, Option<i64>>(11)?,
                    r.get::<_, Option<i64>>(12)?,
                    r.get::<_, Option<i64>>(13)?,
                    r.get::<_, Option<i64>>(14)?,
                ))
            })
            .map_err(|e| e.to_string())?;
        let mut count = 0u64;
        let mut out = Vec::new();
        for row in rows.flatten() {
            count += 1;
            let (
                name_raw,
                kind,
                child_dir_id,
                logical,
                allocated,
                allocated_known,
                mtime_ns,
                identity_known,
                identity_hi,
                identity_lo,
                dir_mtime_ns,
                agg_alloc,
                agg_logical,
                agg_files,
                agg_newest,
            ) = row;
            let name_os = decode_name(&name_raw);
            let name = display_name(&name_raw);
            let _ = child_dir_id;
            let path = rd.path.join(&name_os);
            let source_kind = kind_from_kind(kind);
            let dir_entry_mtime = dir_mtime_ns.map(ns_to_ms);
            let mut facts = if kind == 1 {
                let mtime = agg_newest.or(dir_mtime_ns).map(ns_to_ms);
                let agg_known = agg_alloc.is_some();
                PathFacts {
                    kind: "dir".to_string(),
                    accessible: agg_known,
                    size_known: agg_known,
                    allocated_bytes: agg_alloc.unwrap_or(0).max(0) as u64,
                    logical_bytes: agg_logical.unwrap_or(0).max(0) as u64,
                    files: agg_files.unwrap_or(0).max(0) as u64,
                    mtime_ms: mtime,
                    error: if agg_known {
                        None
                    } else {
                        Some("inventory_aggregate_missing".to_string())
                    },
                    ..Default::default()
                }
            } else {
                file_facts(
                    kind,
                    logical,
                    allocated,
                    allocated_known,
                    mtime_ns,
                    identity_known,
                    identity_hi,
                    identity_lo,
                    &rd.volume_id,
                )
            };
            if facts.mtime_ms.is_none() {
                facts.mtime_ms = dir_mtime_ns.map(ns_to_ms);
            }
            if self.is_partial(&rd.data_scope) {
                facts.accessible = false;
                facts.size_known = false;
                facts.error = Some("inventory_partial".to_string());
            }
            out.push(SourceEntry {
                path,
                name,
                kind: source_kind,
                mtime_ms: if kind == 1 { dir_entry_mtime } else { facts.mtime_ms },
                facts,
            });
        }
        access::record_index_read(1, count);
        Ok(out)
    }

    fn find_markers_with(
        &self,
        conn: &Connection,
        root: &Path,
        names: &[&str],
    ) -> Result<Vec<MarkerHit>, String> {
        let Some(scope) = self.scope_for(root) else {
            return Ok(Vec::new());
        };
        let Some(root_rd) = self.resolve_dir_with(conn, root) else {
            return Ok(Vec::new());
        };
        let data_scope = root_rd.data_scope.clone();
        let encoded: Vec<Vec<u8>> = names
            .iter()
            .map(|n| encode_name(OsStr::new(n)))
            .collect();
        if encoded.is_empty() {
            return Ok(Vec::new());
        }
        let placeholders = vec!["?"; encoded.len()].join(",");
        // Never descend into dependency/build/VCS trees while discovering
        // projects; this mirrors the direct walker's prune list and avoids
        // reading every node_modules/target marker in multi-repo scopes.
        let prune_names: &[&str] = &[
            "node_modules",
            "target",
            ".build",
            ".venv",
            "venv",
            ".Trash",
            ".gradle",
            "__pycache__",
            ".next",
            ".nuxt",
            ".turbo",
            ".git",
        ];
        let prune_placeholders = vec!["?"; prune_names.len()].join(",");
        let sql = format!(
            "WITH RECURSIVE sub(id, parent_id, name, depth) AS (
                SELECT id, parent_id, name, 0 FROM index_directories
                 WHERE id = ? AND scope_fingerprint = ?
                UNION ALL
                SELECT d.id, d.parent_id, d.name, sub.depth + 1
                  FROM sub CROSS JOIN index_directories d
                 WHERE d.parent_id = sub.id AND d.scope_fingerprint = ?
                   AND (sub.depth = 0 OR sub.name NOT IN ({prune_placeholders}))
             )
             SELECT e.dir_id, e.name, e.kind, e.child_dir_id
             FROM sub CROSS JOIN index_directory_entries e
             WHERE e.dir_id = sub.id AND e.scope_fingerprint = ?
               AND e.kind IN (0, 1) AND e.name IN ({placeholders})"
        );
        let mut args: Vec<rusqlite::types::Value> = Vec::new();
        args.push(rusqlite::types::Value::Integer(root_rd.dir_id));
        args.push(rusqlite::types::Value::Text(data_scope.clone()));
        args.push(rusqlite::types::Value::Text(data_scope.clone()));
        for n in prune_names {
            args.push(rusqlite::types::Value::Blob(encode_name(OsStr::new(n))));
        }
        args.push(rusqlite::types::Value::Text(data_scope.clone()));
        for n in &encoded {
            args.push(rusqlite::types::Value::Blob(n.clone()));
        }
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let rows = stmt
            .query_map(params_from_iter(args.iter()), |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, Option<i64>>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        access::record_index_read(1, rows.len() as u64);
        // Batch-resolve parent directory paths for all marker hits.
        let mut parent_ids: Vec<i64> = rows.iter().map(|r| r.0).collect();
        parent_ids.sort_unstable();
        parent_ids.dedup();
        let mut dir_paths: HashMap<i64, PathBuf> = HashMap::new();
        if parent_ids.contains(&scope.root_dir_id) {
            dir_paths.insert(scope.root_dir_id, scope.root_path.clone());
        }
        for chunk in parent_ids.chunks(400) {
            let ph = vec!["?"; chunk.len()].join(",");
            let sql = format!(
                "WITH RECURSIVE ancestors(target, id, parent_id, name, lvl) AS (
                    SELECT id, id, parent_id, name, 0 FROM index_directories
                     WHERE scope_fingerprint = ? AND id IN ({ph})
                    UNION ALL
                    SELECT a.target, d.id, d.parent_id, d.name, a.lvl + 1
                      FROM ancestors a JOIN index_directories d
                        ON d.id = a.parent_id AND d.scope_fingerprint = ?
                     WHERE a.parent_id != 0
                 )
                 SELECT target, name, lvl FROM ancestors
                  WHERE parent_id != 0 ORDER BY target, lvl DESC"
            );
            let mut args: Vec<rusqlite::types::Value> = vec![rusqlite::types::Value::Text(data_scope.clone())];
            for id in chunk {
                args.push(rusqlite::types::Value::Integer(*id));
            }
            args.push(rusqlite::types::Value::Text(data_scope.clone()));
            let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
            let rows = stmt
                .query_map(params_from_iter(args.iter()), |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, i64>(2)?,
                    ))
                })
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            access::record_index_read(1, rows.len() as u64);
            for (target, raw, _lvl) in rows {
                let entry = dir_paths.entry(target).or_insert_with(|| scope.root_path.clone());
                entry.push(decode_name(&raw));
            }
        }
        let mut out = Vec::new();
        for (dir_id, name_raw, kind, child_id) in rows {
            let Some(parent) = dir_paths.get(&dir_id) else {
                continue;
            };
            let name = display_name(&name_raw);
            let path = if kind == 1 {
                if let Some(child) = child_id {
                    let mut p = parent.clone();
                    p.push(decode_name(&name_raw));
                    let _ = child;
                    p
                } else {
                    parent.join(&name)
                }
            } else {
                parent.join(decode_name(&name_raw))
            };
            if path != root && !path.starts_with(root) {
                continue;
            }
            out.push(MarkerHit {
                path,
                name,
                is_dir: kind == 1,
            });
        }
        out.sort_by(|a, b| a.path.cmp(&b.path));
        Ok(out)
    }

    fn size_projects_with(
        &self,
        conn: &Connection,
        requests: &[ProjectSizeRequest],
        policy: &ProtectionPolicy,
        cancel: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<ProjectSizeResult>, String> {
        let mut results = vec![ProjectSizeResult::default(); requests.len()];
        if requests.is_empty() {
            return Ok(results);
        }
        // Group requests by owning scope.
        let mut scope_groups: HashMap<String, Vec<usize>> = HashMap::new();
        let mut scope_info: HashMap<String, ScopeInfo> = HashMap::new();
        for (idx, req) in requests.iter().enumerate() {
            let Some(scope) = self.scope_for(&req.root) else {
                results[idx].errors.push((
                    "other".to_string(),
                    req.root.clone(),
                    "project root not in indexed scope".to_string(),
                ));
                continue;
            };
            scope_groups
                .entry(scope.scope_fingerprint.clone())
                .or_default()
                .push(idx);
            scope_info.insert(scope.scope_fingerprint.clone(), scope.clone());
        }
        for (public_scope, req_indices) in scope_groups {
            if cancel() {
                break;
            }
            let Some(scope) = scope_info.get(&public_scope) else {
                continue;
            };
            let data_scope = query::data_scope_key(conn, &public_scope).map_err(|e| e.to_string())?;
            // Resolve request root dir ids.
            let mut root_ids: HashMap<i64, usize> = HashMap::new();
            for &ri in &req_indices {
                let Some(dir_id) = query::resolve_dir_path(conn, &public_scope, &requests[ri].root)
                    .map_err(|e| e.to_string())?
                else {
                    results[ri].errors.push((
                        "other".to_string(),
                        requests[ri].root.clone(),
                        "project root not found in inventory".to_string(),
                    ));
                    continue;
                };
                root_ids.insert(dir_id, ri);
            }
            // Load directory tree in parent-before-child order.
            let mut stmt = conn
                .prepare(
                    "SELECT id, parent_id, name, mtime_ns FROM index_directories
                     WHERE scope_fingerprint = ?1 ORDER BY depth ASC, id ASC",
                )
                .map_err(|e| e.to_string())?;
            let dir_rows = stmt
                .query_map([&data_scope], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, i64>(1)?,
                        r.get::<_, Vec<u8>>(2)?,
                        r.get::<_, Option<i64>>(3)?,
                    ))
                })
                .map_err(|e| e.to_string())?
                .collect::<Result<Vec<_>, _>>()
                .map_err(|e| e.to_string())?;
            access::record_index_read(1, dir_rows.len() as u64);
            let mut dir_idx: HashMap<i64, usize> = HashMap::with_capacity(dir_rows.len());
            let mut dirs: Vec<(i64, i64, Option<usize>, String, Option<i64>)> =
                Vec::with_capacity(dir_rows.len());
            for (id, parent_id, name_raw, mtime_ns) in &dir_rows {
                let parent = dir_idx.get(parent_id).copied();
                let idx = dirs.len();
                dirs.push((
                    *id,
                    *parent_id,
                    parent,
                    display_name(name_raw),
                    *mtime_ns,
                ));
                dir_idx.insert(*id, idx);
            }
            // Owner (request index) and relative path per directory.
            let mut owners: Vec<Option<usize>> = vec![None; dirs.len()];
            let mut rel_paths: Vec<Option<PathBuf>> = vec![None; dirs.len()];
            let mut full_paths: Vec<Option<PathBuf>> = vec![None; dirs.len()];
            for (di, (id, _parent_id, parent, name, _)) in dirs.iter().enumerate() {
                let (owner, rel, full) = if let Some(&ri) = root_ids.get(id) {
                    (
                        Some(ri),
                        Some(PathBuf::new()),
                        Some(requests[ri].root.clone()),
                    )
                } else if let Some(pi) = parent {
                    let parent_owner = owners[*pi];
                    let parent_full = full_paths[*pi].clone();
                    let parent_rel = rel_paths[*pi].clone();
                    let full = parent_full.map(|p| p.join(name));
                    let rel = if let Some(pr) = parent_rel {
                        Some(if pr.as_os_str().is_empty() {
                            PathBuf::from(name)
                        } else {
                            pr.join(name)
                        })
                    } else {
                        None
                    };
                    (parent_owner, rel, full)
                } else {
                    (None, None, None)
                };
                owners[di] = owner;
                rel_paths[di] = rel;
                full_paths[di] = full;
            }
            // Hardlink identity dedup per request (matches legacy per-project
            // sizing semantics; cross-scope physical accounting is handled by
            // disk/accounting/snapshot derivation).
            let mut seen_links: Vec<HashSet<(u64, u64)>> =
                (0..requests.len()).map(|_| HashSet::new()).collect();
            let mut stmt = conn
                .prepare(
                    "SELECT e.dir_id, e.name, COALESCE(f.allocated_bytes,0),
                            COALESCE(f.logical_bytes,0), f.allocated_known, f.mtime_ns,
                            f.identity_known, f.identity_hi, f.identity_lo,
                            f.nlink, f.nlink_known
                     FROM index_directory_entries e
                     JOIN index_file_objects f
                       ON f.id = e.file_object_id AND f.scope_fingerprint = e.scope_fingerprint
                     WHERE e.scope_fingerprint = ?1 AND e.kind = 0",
                )
                .map_err(|e| e.to_string())?;
            let mut row_count = 0u64;
            let rows = stmt
                .query_map([&data_scope], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                        r.get::<_, Option<i64>>(5)?,
                        r.get::<_, Option<i64>>(6)?,
                        r.get::<_, Option<i64>>(7)?,
                        r.get::<_, Option<i64>>(8)?,
                        r.get::<_, Option<i64>>(9)?,
                        r.get::<_, Option<i64>>(10)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for row in rows {
                if cancel() {
                    break;
                }
                let (
                    dir_id,
                    name_raw,
                    allocated,
                    logical,
                    allocated_known,
                    mtime_ns,
                    identity_known,
                    identity_hi,
                    identity_lo,
                    nlink,
                    nlink_known,
                ) = row.map_err(|e| e.to_string())?;
                row_count += 1;
                let Some(&di) = dir_idx.get(&dir_id) else {
                    continue;
                };
                let Some(ri) = owners[di] else {
                    continue;
                };
                let Some(full_dir) = full_paths[di].as_ref() else {
                    continue;
                };
                let name = decode_name(&name_raw);
                let full_path = full_dir.join(&name);
                if policy.is_excluded(&full_path) {
                    continue;
                }
                if requests[ri].nested_exclude.iter().any(|p| full_path.starts_with(p)) {
                    continue;
                }
                let rel = rel_paths[di]
                    .as_ref()
                    .map(|r| r.join(&name))
                    .unwrap_or_else(|| PathBuf::from(&name));
                if requests[ri].nested_exclude.iter().any(|p| {
                    let _ = p;
                    false
                }) {
                    continue;
                }
                let alloc = if allocated_known.unwrap_or(0) != 0 {
                    allocated.max(0) as u64
                } else {
                    0
                };
                let logical = logical.max(0) as u64;
                let mtime_ms = mtime_ns.map(ns_to_ms);
                let cat = classify_project_rel_path(&rel, &requests[ri].kinds, &requests[ri].build_prefixes);
                let hardlinked = nlink_known.unwrap_or(0) != 0 && nlink.unwrap_or(1) > 1;
                let counted = if hardlinked && identity_known.unwrap_or(0) != 0 {
                    let key = (identity_hi.unwrap_or(0) as u64, identity_lo.unwrap_or(0) as u64);
                    seen_links[ri].insert(key)
                } else {
                    true
                };
                if counted {
                    let res = &mut results[ri];
                    match cat {
                        0 => res.build = res.build.saturating_add(alloc),
                        1 => res.deps = res.deps.saturating_add(alloc),
                        2 => res.other = res.other.saturating_add(alloc),
                        _ => {
                            res.source = res.source.saturating_add(alloc);
                            if let Some(ms) = mtime_ms {
                                res.activity_ms = Some(res.activity_ms.map_or(ms, |cur| cur.max(ms)));
                            }
                        }
                    }
                    let _ = (logical, scope.volume_id.is_empty());
                }
            }
            access::record_index_read(1, row_count);
            for &ri in &req_indices {
                results[ri] = results[ri].clone().finish();
            }
        }
        Ok(results)
    }
}

impl IndexInventorySource {
    fn asset_tree_with(
        &self,
        conn: &Connection,
        path: &Path,
        cancel: Option<&dyn Fn() -> bool>,
    ) -> Result<muxlayer_cleanup::tree::TreeSnapshot, String> {
        let rd = self
            .resolve_dir_with(conn, path)
            .ok_or_else(|| "not_in_inventory".to_string())?;
        if self.is_partial(&rd.data_scope) {
            return Err("inventory_partial".to_string());
        }
        let root_row: (Option<i64>, i64, i64, i64) = conn
            .query_row(
                "SELECT mtime_ns, identity_known, identity_hi, identity_lo
                 FROM index_directories WHERE id = ?1 AND scope_fingerprint = ?2",
                params![rd.dir_id, rd.data_scope],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()
            .map_err(|e| e.to_string())?
            .ok_or_else(|| "not_in_inventory".to_string())?;
        let mut stmt = conn
            .prepare(
                "WITH RECURSIVE sub(id, parent_id, name, depth, mtime_ns, identity_known, identity_hi, identity_lo) AS (
                    SELECT id, parent_id, name, 0, mtime_ns, identity_known, identity_hi, identity_lo
                      FROM index_directories WHERE id = ?1 AND scope_fingerprint = ?2
                    UNION ALL
                    SELECT d.id, d.parent_id, d.name, sub.depth + 1,
                           d.mtime_ns, d.identity_known, d.identity_hi, d.identity_lo
                      FROM sub CROSS JOIN index_directories d
                     WHERE d.parent_id = sub.id AND d.scope_fingerprint = ?2
                 )
                 SELECT id, parent_id, name, depth, mtime_ns, identity_known, identity_hi, identity_lo
                   FROM sub",
            )
            .map_err(|e| e.to_string())?;
        let dir_rows = stmt
            .query_map(params![rd.dir_id, rd.data_scope], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, Option<i64>>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        access::record_index_read(1, dir_rows.len() as u64);
        let mut dir_by_id: HashMap<i64, (i64, Vec<u8>)> = HashMap::new();
        for (id, parent, raw, _depth, _m, _ik, _hi, _lo) in &dir_rows {
            dir_by_id.insert(*id, (*parent, raw.clone()));
        }
        let dir_rel = |dir_id: i64| -> String {
            let mut parts: Vec<Vec<u8>> = Vec::new();
            let mut cur = dir_id;
            while cur != rd.dir_id {
                let Some((parent, raw)) = dir_by_id.get(&cur) else { break };
                parts.push(raw.clone());
                cur = *parent;
            }
            parts
                .into_iter()
                .rev()
                .map(|raw| decode_name(&raw).to_string_lossy().into_owned())
                .collect::<Vec<_>>()
                .join("/")
        };
        let mut entries: Vec<muxlayer_cleanup::tree::TreeEntry> = Vec::new();
        for (id, _parent, raw, _depth, mtime_ns, ik, hi, lo) in &dir_rows {
            if *id == rd.dir_id {
                continue;
            }
            let rel = dir_rel(*id);
            if rel.is_empty() {
                continue;
            }
            entries.push(muxlayer_cleanup::tree::TreeEntry {
                rel_path: rel,
                kind: "dir".to_string(),
                dev: rd.dev,
                ino: *lo as u64,
                size: 0,
                mtime_ns: mtime_ns.unwrap_or(0),
                nlink: if *ik != 0 { 1 } else { 0 },
                blocks: 0,
            });
            let _ = (raw, hi);
        }
        let mut stmt = conn
            .prepare(
                "WITH RECURSIVE sub(id) AS (
                    SELECT id FROM index_directories
                     WHERE id = ?1 AND scope_fingerprint = ?2
                    UNION ALL
                    SELECT d.id FROM sub CROSS JOIN index_directories d
                     WHERE d.parent_id = sub.id AND d.scope_fingerprint = ?2
                 )
                 SELECT e.dir_id, e.name, e.kind, COALESCE(f.logical_bytes,0),
                        COALESCE(f.allocated_bytes,0), f.mtime_ns, f.identity_known,
                        f.identity_hi, f.identity_lo, f.nlink
                 FROM sub CROSS JOIN index_directory_entries e
                 LEFT JOIN index_file_objects f
                   ON f.id = e.file_object_id AND f.scope_fingerprint = e.scope_fingerprint
                 WHERE e.dir_id = sub.id AND e.scope_fingerprint = ?2 AND e.kind IN (0, 2)",
            )
            .map_err(|e| e.to_string())?;
        let file_rows = stmt
            .query_map(params![rd.dir_id, rd.data_scope], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, Option<i64>>(5)?,
                    r.get::<_, Option<i64>>(6)?,
                    r.get::<_, Option<i64>>(7)?,
                    r.get::<_, Option<i64>>(8)?,
                    r.get::<_, Option<i64>>(9)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        access::record_index_read(1, file_rows.len() as u64);
        let scope_set: HashSet<i64> = dir_rows.iter().map(|r| r.0).collect();
        for (dir_id, name_raw, kind, logical, allocated, mtime_ns, _ik, _hi, lo, nlink) in file_rows {
            if cancel.map(|f| f()).unwrap_or(false) {
                return Err("cancelled".to_string());
            }
            if !scope_set.contains(&dir_id) {
                continue;
            }
            let parent_rel = dir_rel(dir_id);
            let name = decode_name(&name_raw).to_string_lossy().into_owned();
            let rel = if parent_rel.is_empty() {
                name
            } else {
                format!("{parent_rel}/{name}")
            };
            let kind_str = if kind == 2 { "symlink" } else { "file" };
            entries.push(muxlayer_cleanup::tree::TreeEntry {
                rel_path: rel,
                kind: kind_str.to_string(),
                dev: rd.dev,
                ino: lo.unwrap_or(0) as u64,
                size: logical.max(0) as u64,
                mtime_ns: mtime_ns.unwrap_or(0),
                nlink: nlink.unwrap_or(1).max(0) as u64,
                blocks: allocated.max(0) as u64 / 512,
            });
        }
        entries.sort_by(|a, b| a.rel_path.cmp(&b.rel_path));
        let mut allocated = 0u64;
        let mut reclaimable = 0u64;
        let mut shared = 0u64;
        let mut logical_total = 0u64;
        let mut files = 0u64;
        let mut symlinks = 0u64;
        let mut newest = 0i64;
        for e in &entries {
            let blocks = e.blocks.saturating_mul(512);
            if e.kind == "file" {
                files += 1;
                allocated = allocated.saturating_add(blocks);
                logical_total = logical_total.saturating_add(e.size);
                if e.nlink <= 1 {
                    reclaimable = reclaimable.saturating_add(blocks);
                } else {
                    shared = shared.saturating_add(blocks);
                }
                newest = newest.max(e.mtime_ns.div_euclid(1_000_000));
            } else if e.kind == "symlink" {
                symlinks += 1;
                allocated = allocated.saturating_add(blocks);
            }
        }
        Ok(muxlayer_cleanup::tree::TreeSnapshot {
            dev: rd.dev,
            ino: root_row.3 as u64,
            dir_mtime_ns: root_row.0.unwrap_or(0),
            entries,
            allocated_bytes: allocated,
            reclaimable_bytes: reclaimable,
            shared_hardlink_bytes: shared,
            logical_bytes: logical_total,
            files,
            symlinks,
            newest_mtime_ms: newest,
        })
    }
}

impl InventorySource for IndexInventorySource {
    fn inventory_version(&self) -> Option<InventoryVersion> {
        Some(self.version.clone())
    }

    fn list_dir(&self, path: &Path) -> Result<Vec<SourceEntry>, String> {
        let conn = self.conn.lock().map_err(|_| "inventory lock poisoned".to_string())?;
        let rd = self
            .resolve_dir_with(&conn, path)
            .ok_or_else(|| "not_in_inventory".to_string())?;
        self.list_dir_with(&conn, &rd)
    }

    fn summary(&self, path: &Path) -> PathFacts {
        let Ok(conn) = self.conn.lock() else {
            return PathFacts {
                accessible: false,
                error: Some("inventory_unavailable".to_string()),
                ..Default::default()
            };
        };
        if self.scope_for(path).is_none() {
            return PathFacts {
                accessible: false,
                error: Some("out_of_scope".to_string()),
                ..Default::default()
            };
        }
        if let Some(rd) = self.resolve_dir_with(&conn, path) {
            if self.is_partial(&rd.data_scope) {
                return PathFacts {
                    kind: "dir".to_string(),
                    accessible: false,
                    size_known: false,
                    mtime_ms: None,
                    error: Some("inventory_partial".to_string()),
                    ..Default::default()
                };
            }
            return self.dir_facts(&conn, &rd);
        }
        if let Some(mut facts) = self.file_facts_by_path(&conn, path) {
            if let Some(parent) = path.parent() {
                if let Some(rd) = self.resolve_dir_with(&conn, parent) {
                    if self.is_partial(&rd.data_scope) {
                        facts.accessible = false;
                        facts.size_known = false;
                        facts.error = Some("inventory_partial".to_string());
                    }
                }
            }
            return facts;
        }
        PathFacts {
            accessible: false,
            error: Some("not_found_in_inventory".to_string()),
            ..Default::default()
        }
    }

    fn files_below(&self, path: &Path, max_depth: u32, limit: usize) -> Result<Vec<SourceEntry>, String> {
        let conn = self.conn.lock().map_err(|_| "inventory lock poisoned".to_string())?;
        let rd = self
            .resolve_dir_with(&conn, path)
            .ok_or_else(|| "not_in_inventory".to_string())?;
        if max_depth == 0 || limit == 0 {
            return Ok(Vec::new());
        }
        // Rows: dir_id, parent_id, name, depth for the subtree within max_depth.
        let mut stmt = conn
            .prepare(
                "WITH RECURSIVE sub(id, parent_id, name, depth) AS (
                    SELECT id, parent_id, name, 0 FROM index_directories
                     WHERE id = ?1 AND scope_fingerprint = ?2
                    UNION ALL
                    SELECT d.id, d.parent_id, d.name, sub.depth + 1
                      FROM sub CROSS JOIN index_directories d
                     WHERE d.parent_id = sub.id AND d.scope_fingerprint = ?2
                       AND sub.depth + 1 < ?3
                 )
                 SELECT id, parent_id, name, depth FROM sub",
            )
            .map_err(|e| e.to_string())?;
        let dir_rows = stmt
            .query_map(params![rd.dir_id, rd.data_scope, max_depth as i64], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, Vec<u8>>(2)?,
                    r.get::<_, i64>(3)?,
                ))
            })
            .map_err(|e| e.to_string())?
            .collect::<Result<Vec<_>, _>>()
            .map_err(|e| e.to_string())?;
        access::record_index_read(1, dir_rows.len() as u64);
        let mut parent_of: HashMap<i64, i64> = HashMap::new();
        let mut name_of: HashMap<i64, Vec<u8>> = HashMap::new();
        for (id, parent, raw, _) in &dir_rows {
            parent_of.insert(*id, *parent);
            name_of.insert(*id, raw.clone());
        }
        let dir_path = |dir_id: i64| -> PathBuf {
            let mut parts: Vec<Vec<u8>> = Vec::new();
            let mut cur = dir_id;
            while cur != rd.dir_id {
                let Some(raw) = name_of.get(&cur) else { break };
                parts.push(raw.clone());
                let Some(parent) = parent_of.get(&cur) else { break };
                cur = *parent;
            }
            let mut p = path.to_path_buf();
            for raw in parts.into_iter().rev() {
                p.push(decode_name(&raw));
            }
            p
        };
        let mut out = Vec::new();
        let mut entries_stmt = conn
            .prepare(
                "SELECT e.dir_id, e.name, COALESCE(f.logical_bytes,0), COALESCE(f.allocated_bytes,0),
                        f.allocated_known, f.mtime_ns, f.identity_known, f.identity_hi, f.identity_lo
                 FROM index_directory_entries e
                 JOIN index_file_objects f
                   ON f.id = e.file_object_id AND f.scope_fingerprint = e.scope_fingerprint
                 WHERE e.scope_fingerprint = ?1 AND e.kind = 0 AND e.dir_id = ?2
                 ORDER BY e.name ASC",
            )
            .map_err(|e| e.to_string())?;
        let mut count = 0u64;
        for (id, _parent, _raw, _depth) in &dir_rows {
            let parent_path = dir_path(*id);
            let rows = entries_stmt
                .query_map(params![rd.data_scope, id], |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, Vec<u8>>(1)?,
                        r.get::<_, i64>(2)?,
                        r.get::<_, i64>(3)?,
                        r.get::<_, Option<i64>>(4)?,
                        r.get::<_, Option<i64>>(5)?,
                        r.get::<_, Option<i64>>(6)?,
                        r.get::<_, Option<i64>>(7)?,
                        r.get::<_, Option<i64>>(8)?,
                    ))
                })
                .map_err(|e| e.to_string())?;
            for row in rows.flatten() {
                count += 1;
                let (_, name_raw, logical, allocated, known, mtime, ik, hi, lo) = row;
                let name_os = decode_name(&name_raw);
                let name = display_name(&name_raw);
                let full_path = parent_path.join(&name_os);
                let mut facts = file_facts(0, logical, allocated, known, mtime, ik, hi, lo, &rd.volume_id);
                if self.is_partial(&rd.data_scope) {
                    facts.accessible = false;
                    facts.size_known = false;
                    facts.error = Some("inventory_partial".to_string());
                }
                out.push(SourceEntry {
                    path: full_path,
                    name,
                    kind: SourceKind::File,
                    mtime_ms: facts.mtime_ms,
                    facts,
                });
            }
        }
        access::record_index_read(1, count);
        out.sort_by(|a, b| a.path.cmp(&b.path));
        if out.len() > limit {
            out.truncate(limit);
        }
        Ok(out)
    }

    fn asset_tree(
        &self,
        path: &Path,
        cancel: Option<&dyn Fn() -> bool>,
    ) -> Result<muxlayer_cleanup::tree::TreeSnapshot, String> {
        let conn = self.conn.lock().map_err(|_| "inventory lock poisoned".to_string())?;
        self.asset_tree_with(&conn, path, cancel)
    }

    fn find_markers(&self, root: &Path, names: &[&str]) -> Result<Vec<MarkerHit>, String> {
        let conn = self.conn.lock().map_err(|_| "inventory lock poisoned".to_string())?;
        self.find_markers_with(&conn, root, names)
    }

    fn size_projects(
        &self,
        requests: &[ProjectSizeRequest],
        policy: &ProtectionPolicy,
        cancel: &(dyn Fn() -> bool + Sync),
    ) -> Result<Vec<ProjectSizeResult>, String> {
        let conn = self.conn.lock().map_err(|_| "inventory lock poisoned".to_string())?;
        self.size_projects_with(&conn, requests, policy, cancel)
    }
}

impl Drop for IndexInventorySource {
    fn drop(&mut self) {
        if let Ok(conn) = self.conn.lock() {
            let _ = conn.execute_batch("ROLLBACK");
        }
    }
}
