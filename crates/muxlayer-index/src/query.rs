//! Read-side queries over the persistent index.

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use muxlayer_cleanup::accounting::AccountingSummary;

use crate::names::{decode_name, decode_path, encode_name, display_name};
use crate::writer::compute_accounting_for_scope;
use crate::Result;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeInfo {
    pub scope_fingerprint: String,
    pub root_path: PathBuf,
    pub volume_id: String,
    pub journal_kind: String,
    pub active_generation: i64,
    pub root_dir_id: i64,
    pub updated_ms: i64,
    /// Storage key used by data tables. Empty (or equal to the fingerprint)
    /// means rows live under the public fingerprint; a rebuild publishes by
    /// switching this key atomically.
    #[serde(default)]
    pub storage_key: String,
}

/// Resolve the live data key for a public scope fingerprint.
pub fn data_scope_key(conn: &Connection, scope: &str) -> Result<String> {
    let key: Option<String> = conn
        .query_row(
            "SELECT storage_key FROM index_scopes WHERE scope_fingerprint = ?1",
            [scope],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match key {
        Some(k) if !k.is_empty() => k,
        _ => scope.to_string(),
    })
}

/// Resolve the integer storage id for a public scope fingerprint.
pub fn data_scope_id(conn: &Connection, scope: &str) -> Result<i64> {
    let key = data_scope_key(conn, scope)?;
    crate::schema::scope_id_for_key(conn, &key)?
        .ok_or_else(|| crate::IndexError::Invalid("scope_storage_missing".to_string()))
}

pub fn load_scope(conn: &Connection, scope_fingerprint: &str) -> Result<Option<ScopeInfo>> {
    let row = conn
        .query_row(
            "SELECT scope_fingerprint, root_path, volume_id, journal_kind, active_generation, root_dir_id, updated_ms, storage_key
             FROM index_scopes WHERE scope_fingerprint = ?1 AND active_generation > 0",
            [scope_fingerprint],
            |r| {
                Ok((
                    r.get::<_, String>(0)?,
                    r.get::<_, Vec<u8>>(1)?,
                    r.get::<_, String>(2)?,
                    r.get::<_, String>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, String>(7)?,
                ))
            },
        )
        .optional()?;
    Ok(row.map(
        |(scope_fingerprint, root_path, volume_id, journal_kind, active_generation, root_dir_id, updated_ms, storage_key)| {
            ScopeInfo {
                scope_fingerprint,
                root_path: decode_path(&root_path),
                volume_id,
                journal_kind,
                active_generation,
                root_dir_id,
                updated_ms,
                storage_key,
            }
        },
    ))
}

pub fn list_scopes(conn: &Connection) -> Result<Vec<ScopeInfo>> {
    let mut stmt = conn.prepare_cached(
        "SELECT scope_fingerprint FROM index_scopes WHERE active_generation > 0 ORDER BY updated_ms DESC, scope_fingerprint ASC",
    )?;
    let fps: Vec<String> = stmt
        .query_map([], |r| r.get(0))?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut out = Vec::new();
    for fp in fps {
        if let Some(info) = load_scope(conn, &fp)? {
            out.push(info);
        }
    }
    Ok(out)
}

/// Collapse overlapping indexed scopes for global summaries (R9-042).
///
/// When one indexed root contains another (for example `/` and `/Users`), the
/// nested scope's files are already part of the outer scope, so only the
/// outermost root contributes. Disjoint roots are all kept. Path comparison is
/// component-wise (`Path::starts_with`), so `/Users` does not swallow
/// `/Users2`, and different volumes' paths never match.
pub fn canonical_scopes(scopes: Vec<ScopeInfo>) -> Vec<ScopeInfo> {
    let mut sorted = scopes;
    sorted.sort_by(|a, b| {
        let ca = a.root_path.components().count();
        let cb = b.root_path.components().count();
        ca.cmp(&cb)
            .then_with(|| a.root_path.cmp(&b.root_path))
            .then_with(|| b.updated_ms.cmp(&a.updated_ms))
            .then_with(|| b.scope_fingerprint.cmp(&a.scope_fingerprint))
    });
    let mut out: Vec<ScopeInfo> = Vec::new();
    for s in sorted {
        let covered = out
            .iter()
            .any(|keep| keep.root_path == s.root_path || s.root_path.starts_with(&keep.root_path));
        if !covered {
            out.push(s);
        }
    }
    out
}

pub fn find_scope_by_root(conn: &Connection, root: &Path) -> Result<Option<ScopeInfo>> {
    let raw = crate::names::encode_path(root);
    let found: Option<String> = conn
        .query_row(
            "SELECT scope_fingerprint FROM index_scopes WHERE root_path = ?1",
            [raw],
            |r| r.get(0),
        )
        .optional()?;
    match found {
        Some(fp) => load_scope(conn, &fp),
        None => Ok(None),
    }
}

pub fn summary(conn: &Connection, scope: &str) -> Result<Option<AccountingSummary>> {
    let data_scope = data_scope_key(conn, scope)?;
    let scope_id = data_scope_id(conn, scope)?;
    let active: Option<i64> = conn
        .query_row(
            "SELECT active_generation FROM index_scopes WHERE scope_fingerprint = ?1",
            [scope],
            |r| r.get(0),
        )
        .optional()?;
    let Some(gen) = active else {
        return Ok(None);
    };
    if gen <= 0 {
        return Ok(None);
    }
    let json: Option<String> = conn
        .query_row(
            "SELECT summary_json FROM index_accounting WHERE scope_fingerprint = ?1 AND generation = ?2 LIMIT 1",
            params![data_scope, gen],
            |r| r.get(0),
        )
        .optional()?;
    if let Some(json) = json {
        // Only trust cached accounting written under the current contract
        // version; old/missing-version/corrupt JSON is recomputed from the
        // index objects (rebuildable cache, never business data).
        if let Some(summary) = AccountingSummary::from_json_checked(&json) {
            return Ok(Some(summary));
        }
    }
    Ok(Some(compute_accounting_for_scope(conn, scope_id, 0)?))
}

pub fn path_for_dir(conn: &Connection, scope: &str, dir_id: i64) -> Result<PathBuf> {
    let data_scope = data_scope_key(conn, scope)?;
    let scope_id = crate::schema::scope_id_for_key(conn, &data_scope)?
        .ok_or_else(|| crate::IndexError::Invalid("scope_storage_missing".to_string()))?;
    let root_raw: Option<Vec<u8>> = match conn
        .query_row(
            "SELECT root_path FROM index_scopes WHERE scope_fingerprint = ?1",
            [scope],
            |r| r.get(0),
        )
        .optional()?
    {
        Some(raw) => Some(raw),
        // Caller may have passed an already-resolved storage key.
        None => conn
            .query_row(
                "SELECT root_path FROM index_scopes WHERE storage_key = ?1",
                [&data_scope],
                |r| r.get(0),
            )
            .optional()?,
    };
    let mut base = root_raw.map(|raw| decode_path(&raw)).unwrap_or_default();
    // Walk ancestors iteratively using the primary key. Each step is a single
    // point lookup with a cached statement; this avoids planning a recursive
    // CTE for every directory row (hot path for top-file/identity queries).
    let mut names: Vec<Vec<u8>> = Vec::new();
    let mut cur = dir_id;
    let mut guard = 0usize;
    loop {
        guard += 1;
        if guard > 4096 {
            return Err(crate::IndexError::Invalid("directory_ancestry_too_deep".into()));
        }
        let row: Option<(i64, Vec<u8>)> = conn
            .prepare_cached(
                "SELECT parent_id, name FROM index_directories WHERE id = ?1 AND scope_id = ?2",
            )?
            .query_row(params![cur, scope_id], |r| Ok((r.get(0)?, r.get(1)?)))
            .optional()?;
        let Some((parent_id, raw_name)) = row else {
            break;
        };
        if parent_id == 0 {
            break;
        }
        names.push(raw_name);
        cur = parent_id;
    }
    for raw in names.into_iter().rev() {
        base.push(decode_name(&raw));
    }
    Ok(base)
}

pub fn resolve_dir_path(conn: &Connection, scope: &str, path: &Path) -> Result<Option<i64>> {
    let Some(info) = load_scope(conn, scope)? else {
        return Ok(None);
    };
    let rel = match path.strip_prefix(&info.root_path) {
        Ok(rel) => rel,
        Err(_) => {
            if path == info.root_path {
                return Ok(Some(info.root_dir_id));
            }
            return Ok(None);
        }
    };
    let data_scope = if info.storage_key.is_empty() {
        scope.to_string()
    } else {
        info.storage_key.clone()
    };
    let scope_id = crate::schema::scope_id_for_key(conn, &data_scope)?
        .ok_or_else(|| crate::IndexError::Invalid("scope_storage_missing".to_string()))?;
    let mut cur = info.root_dir_id;
    for comp in rel.components() {
        let name = comp.as_os_str();
        if name.is_empty() {
            continue;
        }
        let raw = encode_name(name);
        let next: Option<i64> = conn
            .query_row(
                "SELECT id FROM index_directories WHERE scope_id = ?1 AND parent_id = ?2 AND name = ?3",
                params![scope_id, cur, raw],
                |r| r.get(0),
            )
            .optional()?;
        match next {
            Some(id) => cur = id,
            None => return Ok(None),
        }
    }
    Ok(Some(cur))
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexedDirRow {
    pub dir_id: i64,
    pub path: String,
    pub total_allocated: u64,
    pub total_logical: u64,
    pub file_count: u64,
    pub dir_count: u64,
}

pub fn top_directories(conn: &Connection, scope: &str, limit: u32) -> Result<Vec<IndexedDirRow>> {
    let public_scope = scope.to_string();
    let scope = data_scope_id(conn, &public_scope)?;
    let mut stmt = conn.prepare_cached(
        "SELECT dir_id, total_allocated, total_logical, file_count, dir_count
         FROM index_directory_aggregates
         WHERE scope_id = ?1
         ORDER BY total_allocated DESC, dir_id ASC
         LIMIT ?2",
    )?;
    let rows = stmt.query_map(params![scope, limit as i64], |r| {
        Ok((
            r.get::<_, i64>(0)?,
            r.get::<_, i64>(1)?,
            r.get::<_, i64>(2)?,
            r.get::<_, i64>(3)?,
            r.get::<_, i64>(4)?,
        ))
    })?;
    let mut out = Vec::new();
    for row in rows {
        let (dir_id, alloc, logical, files, dirs) = row?;
        let path = path_for_dir(conn, &public_scope, dir_id)?;
        out.push(IndexedDirRow {
            dir_id,
            path: path.to_string_lossy().into_owned(),
            total_allocated: alloc.max(0) as u64,
            total_logical: logical.max(0) as u64,
            file_count: files.max(0) as u64,
            dir_count: dirs.max(0) as u64,
        });
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexedFileRow {
    pub file_id: i64,
    pub dir_id: i64,
    pub name: String,
    pub path: String,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub allocated_known: bool,
    pub nlink: u64,
    pub nlink_known: bool,
    pub clone_shared: bool,
    pub mtime_ns: Option<i64>,
    pub entry_count: u64,
}

fn object_row(
    conn: &Connection,
    scope: &str,
    file_id: i64,
    dir_id: i64,
    name: &[u8],
    alloc: i64,
    logical: i64,
    alloc_known: i64,
    nlink: i64,
    nlink_known: i64,
    clone_known: i64,
    ext_flags: i64,
    refcnt: i64,
    mtime_ns: Option<i64>,
    entry_count: i64,
) -> Result<IndexedFileRow> {
    let path = path_for_dir(conn, scope, dir_id)?;
    let path = path.join(decode_name(name));
    Ok(IndexedFileRow {
        file_id,
        dir_id,
        name: display_name(name),
        path: path.to_string_lossy().into_owned(),
        allocated_bytes: alloc.max(0) as u64,
        logical_bytes: logical.max(0) as u64,
        allocated_known: alloc_known != 0,
        nlink: nlink.max(0) as u64,
        nlink_known: nlink_known != 0,
        clone_shared: clone_known != 0 && (ext_flags as u64 & 0x40 != 0) && refcnt > 1,
        mtime_ns,
        entry_count: entry_count.max(0) as u64,
    })
}

fn representative_entry(
    conn: &Connection,
    scope_id: i64,
    object_id: i64,
) -> Result<(i64, Vec<u8>, i64)> {
    // Stored representative entry avoids a full scan of directory entries
    // (the index is keyed by directory+name, not file_object_id). For
    // hard-linked objects the full writer also stores the in-scope occurrence
    // count in the sparse clone side table, so the common read path is two
    // primary-key lookups instead of a million-row scan.
    let row: Option<(i64, Vec<u8>, i64, i64, Option<i64>)> = conn
        .query_row(
            "SELECT rep_dir_id, rep_name, nlink_known, nlink, c.link_entries
             FROM index_file_objects f
             LEFT JOIN index_file_clone c
               ON c.scope_id = f.scope_id AND c.file_object_id = f.id
             WHERE f.id = ?1 AND f.scope_id = ?2",
            params![object_id, scope_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
        )
        .optional()?;
    let Some((mut dir_id, mut name, nlink_known, nlink, link_entries)) = row else {
        return Err(crate::IndexError::Invalid(
            "file object without directory entry".into(),
        ));
    };
    let linked = nlink_known != 0 && nlink > 1;
    if dir_id == 0 {
        // Fallback for missing representative (legacy/incomplete rows).
        if let Some((d, n)) = conn
            .query_row(
                "SELECT dir_id, name FROM index_directory_entries
                 WHERE scope_id = ?1 AND file_object_id = ?2
                 ORDER BY dir_id, name LIMIT 1",
                params![scope_id, object_id],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?)),
            )
            .optional()?
        {
            dir_id = d;
            name = n;
        }
    }
    if dir_id == 0 {
        return Err(crate::IndexError::Invalid(
            "file object without directory entry".into(),
        ));
    }
    let count: i64 = if linked {
        match link_entries {
            Some(n) if n > 0 => n,
            _ => conn.query_row(
                "SELECT COUNT(*) FROM index_directory_entries WHERE scope_id = ?1 AND file_object_id = ?2",
                params![scope_id, object_id],
                |r| r.get(0),
            )?,
        }
    } else {
        1
    };
    Ok((dir_id, name, count))
}

pub fn top_files(conn: &Connection, scope: &str, limit: u32) -> Result<Vec<IndexedFileRow>> {
    let public_scope = scope.to_string();
    let scope_id = data_scope_id(conn, &public_scope)?;
    let mut stmt = conn.prepare_cached(
        "SELECT f.id, f.allocated_bytes, f.logical_bytes, f.allocated_known, f.nlink, f.nlink_known,
                f.clone_known, f.ext_flags, f.clone_ref_count, f.mtime_ns
         FROM index_file_objects f
         WHERE f.scope_id = ?1 AND f.kind = 0
         ORDER BY f.allocated_bytes DESC, f.id ASC
         LIMIT ?2",
    )?;
    let rows: Vec<(i64, i64, i64, i64, i64, i64, i64, i64, i64, Option<i64>)> = stmt
        .query_map(params![scope_id, limit as i64], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
                r.get(6)?,
                r.get(7)?,
                r.get(8)?,
                r.get(9)?,
            ))
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for (id, alloc, logical, alloc_known, nlink, nlink_known, clone_known, ext_flags, refcnt, mtime_ns) in rows {
        let (dir_id, name, count) = representative_entry(conn, scope_id, id)?;
        out.push(object_row(
            conn,
            &public_scope,
            id,
            dir_id,
            &name,
            alloc,
            logical,
            alloc_known,
            nlink,
            nlink_known,
            clone_known,
            ext_flags,
            refcnt,
            mtime_ns,
            count,
        )?);
    }
    Ok(out)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildRow {
    pub name: String,
    pub kind: u8,
    pub kind_label: String,
    pub file_object_id: Option<i64>,
    pub child_dir_id: Option<i64>,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub total_allocated: u64,
    pub file_count: u64,
    pub dir_count: u64,
    pub allocated_known: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ChildrenPage {
    pub dir_id: i64,
    pub path: String,
    pub total: u64,
    pub offset: u32,
    pub limit: u32,
    pub rows: Vec<ChildRow>,
}

fn kind_label(kind: i64) -> &'static str {
    match kind {
        0 => "file",
        1 => "directory",
        2 => "symlink",
        _ => "other",
    }
}

pub fn list_children(
    conn: &Connection,
    scope: &str,
    dir_id: i64,
    offset: u32,
    limit: u32,
    sort: &str,
) -> Result<ChildrenPage> {
    let public_scope = scope.to_string();
    let scope = data_scope_id(conn, &public_scope)?;
    let total: i64 = conn.query_row(
        "SELECT COUNT(*) FROM index_directory_entries WHERE scope_id = ?1 AND dir_id = ?2",
        params![scope, dir_id],
        |r| r.get(0),
    )?;
    let order = if sort == "name" {
        "e.name ASC"
    } else if sort == "logical" {
        "COALESCE(f.logical_bytes, 0) DESC, e.name ASC"
    } else if sort == "size" {
        "COALESCE(f.allocated_bytes, a.total_allocated, 0) DESC, e.name ASC"
    } else {
        "COALESCE(a.total_allocated, f.allocated_bytes, 0) DESC, e.name ASC"
    };
    let sql = format!(
        "SELECT e.name, e.kind, e.file_object_id, e.child_dir_id,
                COALESCE(f.allocated_bytes, 0), COALESCE(f.logical_bytes, 0),
                COALESCE(a.total_allocated, 0), COALESCE(a.file_count, 0), COALESCE(a.dir_count, 0),
                COALESCE(f.allocated_known, 1)
         FROM index_directory_entries e
         LEFT JOIN index_file_objects f
           ON f.id = e.file_object_id AND f.scope_id = e.scope_id
         LEFT JOIN index_directory_aggregates a
           ON a.dir_id = e.child_dir_id AND a.scope_id = e.scope_id
         WHERE e.scope_id = ?1 AND e.dir_id = ?2
         ORDER BY {order}
         LIMIT ?3 OFFSET ?4"
    );
    let mut stmt = conn.prepare(&sql)?;
    let rows = stmt.query_map(
        params![scope, dir_id, limit as i64, offset as i64],
        |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, Option<i64>>(2)?,
                r.get::<_, Option<i64>>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, i64>(9)?,
            ))
        },
    )?;
    let mut rows_out = Vec::new();
    for row in rows {
        let (name, kind, file_object_id, child_dir_id, alloc, logical, total_alloc, files, dirs, alloc_known) = row?;
        rows_out.push(ChildRow {
            name: display_name(&name),
            kind: kind as u8,
            kind_label: kind_label(kind).to_string(),
            file_object_id,
            child_dir_id,
            allocated_bytes: alloc.max(0) as u64,
            logical_bytes: logical.max(0) as u64,
            total_allocated: total_alloc.max(0) as u64,
            file_count: files.max(0) as u64,
            dir_count: dirs.max(0) as u64,
            allocated_known: alloc_known != 0,
        });
    }
    let path = path_for_dir(conn, &public_scope, dir_id)?;
    Ok(ChildrenPage {
        dir_id,
        path: path.to_string_lossy().into_owned(),
        total: total.max(0) as u64,
        offset,
        limit,
        rows: rows_out,
    })
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FilePage {
    pub offset: u32,
    pub limit: u32,
    pub total: u64,
    pub rows: Vec<IndexedFileRow>,
}

/// Paged listing of unique file objects ordered by allocated size.
pub fn page_files(
    conn: &Connection,
    scope: &str,
    offset: u32,
    limit: u32,
    min_bytes: u64,
) -> Result<FilePage> {
    let public_scope = scope.to_string();
    let scope = data_scope_id(conn, &public_scope)?;
    let total: i64 = if min_bytes == 0 {
        // Use the generation-cached unique file count instead of a full
        // index scan for unfiltered pagination.
        summary(conn, &public_scope)?
            .map(|s| s.files as i64)
            .unwrap_or_else(|| {
                conn.query_row(
                    "SELECT COUNT(*) FROM index_file_objects WHERE scope_id = ?1 AND kind = 0",
                    [scope],
                    |r| r.get(0),
                )
                .unwrap_or(0)
            })
    } else {
        conn.query_row(
            "SELECT COUNT(*) FROM index_file_objects
             WHERE scope_id = ?1 AND kind = 0 AND allocated_bytes >= ?2",
            params![scope, min_bytes as i64],
            |r| r.get(0),
        )?
    };
    let mut stmt = conn.prepare_cached(
        "SELECT f.id, f.allocated_bytes, f.logical_bytes, f.allocated_known, f.nlink, f.nlink_known,
                f.clone_known, f.ext_flags, f.clone_ref_count, f.mtime_ns
         FROM index_file_objects f
         WHERE f.scope_id = ?1 AND f.kind = 0 AND f.allocated_bytes >= ?2
         ORDER BY f.allocated_bytes DESC, f.id ASC
         LIMIT ?3 OFFSET ?4",
    )?;
    let rows: Vec<(i64, i64, i64, i64, i64, i64, i64, i64, i64, Option<i64>)> = stmt
        .query_map(
            params![scope, min_bytes as i64, limit as i64, offset as i64],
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
                    r.get(8)?,
                    r.get(9)?,
                ))
            },
        )?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let mut out = Vec::with_capacity(rows.len());
    for (id, alloc, logical, alloc_known, nlink, nlink_known, clone_known, ext_flags, refcnt, mtime_ns) in rows {
        let (dir_id, name, count) = representative_entry(conn, scope, id)?;
        out.push(object_row(
            conn,
            &public_scope,
            id,
            dir_id,
            &name,
            alloc,
            logical,
            alloc_known,
            nlink,
            nlink_known,
            clone_known,
            ext_flags,
            refcnt,
            mtime_ns,
            count,
        )?);
    }
    Ok(FilePage {
        offset,
        limit,
        total: total.max(0) as u64,
        rows: out,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EntryDump {
    pub path: String,
    pub kind: String,
    pub allocated_bytes: u64,
    pub logical_bytes: u64,
    pub allocated_known: bool,
    pub nlink: u64,
    pub nlink_known: bool,
    pub identity: Option<(u64, u64)>,
    pub clone_group: Option<(u64, u32)>,
    pub dataless: bool,
    pub mtime_ns: Option<i64>,
    pub ctime_ns: Option<i64>,
}

/// Deterministic full listing of indexed entries for parity verification.
pub fn dump_entries(conn: &Connection, scope: &str) -> Result<Vec<EntryDump>> {
    let public_scope = scope.to_string();
    let scope = data_scope_id(conn, &public_scope)?;
    let mut stmt = conn.prepare(
        "SELECT e.dir_id, e.name, e.kind,
                f.allocated_bytes, f.logical_bytes, f.allocated_known, f.nlink, f.nlink_known,
                f.identity_known, f.identity_hi, f.identity_lo,
                f.clone_known, COALESCE(c.clone_id, 0), f.ext_flags, f.clone_ref_count, f.dataless,
                d.identity_known, d.identity_hi, d.identity_lo, f.mtime_ns, f.ctime_ns
         FROM index_directory_entries e
         LEFT JOIN index_file_objects f ON f.id = e.file_object_id
         LEFT JOIN index_file_clone c ON c.scope_id = f.scope_id AND c.file_object_id = f.id
         LEFT JOIN index_directories d ON d.id = e.child_dir_id
         WHERE e.scope_id = ?1",
    )?;
    let mut dir_paths: HashMap<i64, PathBuf> = HashMap::new();
    let mut out = Vec::new();
    let rows = stmt.query_map([scope], |r| {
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
            r.get::<_, Option<i64>>(14)?,
            r.get::<_, Option<i64>>(15)?,
            r.get::<_, Option<i64>>(16)?,
            r.get::<_, Option<i64>>(17)?,
            r.get::<_, Option<i64>>(18)?,
            r.get::<_, Option<i64>>(19)?,
            r.get::<_, Option<i64>>(20)?,
        ))
    })?;
    for row in rows {
        let (
            dir_id,
            name,
            kind,
            alloc,
            logical,
            alloc_known,
            nlink,
            nlink_known,
            ident_known,
            ident_hi,
            ident_lo,
            clone_known,
            clone_id,
            _ext_flags,
            refcnt,
            dataless,
            dir_ident_known,
            dir_ident_hi,
            dir_ident_lo,
            mtime_ns,
            ctime_ns,
        ) = row?;
        let dir_path = match dir_paths.get(&dir_id) {
            Some(p) => p.clone(),
            None => {
                let p = path_for_dir(conn, &public_scope, dir_id)?;
                dir_paths.insert(dir_id, p.clone());
                p
            }
        };
        let path = dir_path.join(decode_name(&name));
        let kind_name = match kind {
            0 => "file",
            1 => "dir",
            2 => "symlink",
            _ => "other",
        };
        let identity = if kind_name == "dir" {
            if dir_ident_known.unwrap_or(0) != 0 {
                Some((dir_ident_hi.unwrap_or(0) as u64, dir_ident_lo.unwrap_or(0) as u64))
            } else {
                None
            }
        } else if ident_known.unwrap_or(0) != 0 {
            Some((ident_hi.unwrap_or(0) as u64, ident_lo.unwrap_or(0) as u64))
        } else {
            None
        };
        let clone_group = if clone_known.unwrap_or(0) != 0 && clone_id.unwrap_or(0) != 0 {
            Some((clone_id.unwrap_or(0) as u64, refcnt.unwrap_or(0) as u32))
        } else {
            None
        };
        out.push(EntryDump {
            path: path.to_string_lossy().into_owned(),
            kind: kind_name.to_string(),
            allocated_bytes: alloc.unwrap_or(0).max(0) as u64,
            logical_bytes: logical.unwrap_or(0).max(0) as u64,
            allocated_known: alloc_known.unwrap_or(0) != 0,
            nlink: nlink.unwrap_or(0).max(0) as u64,
            nlink_known: nlink_known.unwrap_or(0) != 0,
            identity,
            clone_group,
            dataless: dataless.unwrap_or(0) != 0,
            mtime_ns,
            ctime_ns,
        });
    }
    out.sort();
    Ok(out)
}


#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IdentityLookup {
    pub object_id: i64,
    pub kind: u8,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    pub allocated_known: bool,
    pub nlink: u64,
    pub nlink_known: bool,
    pub paths: Vec<String>,
}

/// Look up a file object and all of its directory-entry paths by stable
/// `(identity_hi, identity_lo)` (uses the partial identity unique index).
pub fn lookup_identity(
    conn: &Connection,
    scope: &str,
    identity_hi: u64,
    identity_lo: u64,
) -> Result<Option<IdentityLookup>> {
    let public_scope = scope.to_string();
    let scope = data_scope_id(conn, &public_scope)?;
    let row = conn
        .query_row(
            "SELECT id, kind, logical_bytes, allocated_bytes, allocated_known, nlink, nlink_known,
                    rep_dir_id, rep_name
             FROM index_file_objects
             WHERE scope_id = ?1 AND identity_known = 1 AND identity_hi = ?2 AND identity_lo = ?3",
            params![scope, identity_hi as i64, identity_lo as i64],
            |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                    r.get::<_, i64>(3)?,
                    r.get::<_, i64>(4)?,
                    r.get::<_, i64>(5)?,
                    r.get::<_, i64>(6)?,
                    r.get::<_, i64>(7)?,
                    r.get::<_, Vec<u8>>(8)?,
                ))
            },
        )
        .optional()?;
    let Some((object_id, kind, logical, allocated, alloc_known, nlink, nlink_known, rep_dir, rep_name)) = row else {
        return Ok(None);
    };
    let mut path_pairs: Vec<(i64, Vec<u8>)> = Vec::new();
    if rep_dir != 0 {
        path_pairs.push((rep_dir, rep_name));
    }
    let linked = nlink_known != 0 && nlink > 1;
    if linked || rep_dir == 0 {
        let mut stmt = conn.prepare_cached(
            "SELECT dir_id, name FROM index_directory_entries WHERE scope_id = ?1 AND file_object_id = ?2",
        )?;
        let rows = stmt.query_map(params![scope, object_id], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Vec<u8>>(1)?))
        })?;
        for row in rows {
            let pair = row?;
            if !path_pairs.contains(&pair) {
                path_pairs.push(pair);
            }
        }
    }
    let mut paths = Vec::new();
    let mut dir_cache: HashMap<i64, PathBuf> = HashMap::new();
    for (dir_id, name) in path_pairs {
        let dir_path = match dir_cache.get(&dir_id) {
            Some(p) => p.clone(),
            None => {
                let p = path_for_dir(conn, &public_scope, dir_id)?;
                dir_cache.insert(dir_id, p.clone());
                p
            }
        };
        paths.push(dir_path.join(decode_name(&name)).to_string_lossy().into_owned());
    }
    paths.sort();
    Ok(Some(IdentityLookup {
        object_id,
        kind: kind as u8,
        logical_bytes: logical.max(0) as u64,
        allocated_bytes: allocated.max(0) as u64,
        allocated_known: alloc_known != 0,
        nlink: nlink.max(0) as u64,
        nlink_known: nlink_known != 0,
        paths,
    }))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct IndexedLargeObject {
    pub path: String,
    pub name: String,
    pub logical_bytes: u64,
    pub allocated_bytes: u64,
    pub allocated_known: bool,
    pub mtime_ms: i64,
    pub dev: u64,
    pub ino: u64,
    pub ino_hi: u64,
    pub nlink: u64,
    pub nlink_known: bool,
    pub dataless: bool,
    pub in_repo: bool,
    /// Snapshot-compatible directory flags for the file's parent directory.
    pub dir_flags: u32,
    pub root: String,
}

fn parse_volume_dev(volume_id: &str) -> u64 {
    volume_id
        .strip_prefix("dev:")
        .or_else(|| volume_id.strip_prefix("winvol:"))
        .and_then(|v| v.parse().ok())
        .unwrap_or(0)
}

/// Look up one regular file at `path` from the persisted index, computing the
/// same derived directory flags as `derive_views` (no filesystem access).
pub fn lookup_large_object(
    conn: &Connection,
    root: &Path,
    path: &Path,
    home: Option<&Path>,
) -> Result<Option<IndexedLargeObject>> {
    use muxlayer_cleanup::snapshot::{child_dir_flags, DIR_HAS_GIT, DIR_HIDDEN};
    let Some(scope_info) = find_scope_by_root(conn, root)? else {
        return Ok(None);
    };
    let scope_fp = scope_info.scope_fingerprint.clone();
    let data_scope = data_scope_id(conn, &scope_fp)?;
    let Some(parent) = path.parent() else {
        return Ok(None);
    };
    let Some(parent_dir_id) = resolve_dir_path(conn, &scope_fp, parent)? else {
        return Ok(None);
    };
    let root_path = scope_info.root_path.clone();
    let rel_parent = parent
        .strip_prefix(&root_path)
        .map_err(|_| crate::IndexError::Invalid("path outside scope root".into()))?;
    // Is `.git` present as a directory child of `dir_id`?
    let git_marker = encode_name(std::ffi::OsStr::new(".git"));
    let has_git_child = |dir_id: i64| -> Result<bool> {
        let found: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM index_directory_entries
                 WHERE scope_id = ?1 AND dir_id = ?2 AND name = ?3 AND kind = 1",
                params![data_scope, dir_id, git_marker.as_slice()],
                |r| r.get(0),
            )
            .optional()?;
        Ok(found.is_some())
    };
    let root_name = root_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let mut flags: u32 = if root_name.starts_with('.') { DIR_HIDDEN } else { 0 };
    if has_git_child(scope_info.root_dir_id)? {
        flags |= DIR_HAS_GIT;
    }
    let mut cur_path = root_path.clone();
    let mut cur_dir_id = scope_info.root_dir_id;
    if muxlayer_cleanup::scope::is_system_metadata_dir(&root_name) {
        return Ok(None);
    }
    for comp in rel_parent.components() {
        let Some(name) = comp.as_os_str().to_str() else {
            return Ok(None);
        };
        if name.is_empty() || name == "/" {
            continue;
        }
        if muxlayer_cleanup::scope::is_system_metadata_dir(name) {
            return Ok(None);
        }
        cur_path = cur_path.join(name);
        let raw = encode_name(std::ffi::OsStr::new(name));
        let Some(next_id) = conn
            .query_row(
                "SELECT id FROM index_directories WHERE scope_id = ?1 AND parent_id = ?2 AND name = ?3",
                params![data_scope, cur_dir_id, raw],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
        else {
            return Ok(None);
        };
        cur_dir_id = next_id;
        flags = child_dir_flags(name, flags, &cur_path, home);
        if has_git_child(cur_dir_id)? {
            flags |= DIR_HAS_GIT;
        }
    }
    if cur_dir_id != parent_dir_id {
        return Ok(None);
    }
    let Some(file_name) = path.file_name() else {
        return Ok(None);
    };
    let raw_name = encode_name(file_name);
    let entry: Option<(i64, Option<i64>)> = conn
        .query_row(
            "SELECT kind, file_object_id FROM index_directory_entries
             WHERE scope_id = ?1 AND dir_id = ?2 AND name = ?3",
            params![data_scope, parent_dir_id, raw_name],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((kind, Some(file_id))) = entry else {
        return Ok(None);
    };
    if kind != 0 {
        return Ok(None); // symlinks/directories/other are not large-file candidates
    }
    struct ObjectRow {
        logical: i64,
        allocated: i64,
        allocated_known: i64,
        mtime_ns: Option<i64>,
        dataless: i64,
        nlink: i64,
        nlink_known: i64,
        hi: i64,
        lo: i64,
    }
    let row: Option<ObjectRow> = conn
        .query_row(
            "SELECT logical_bytes, allocated_bytes, allocated_known, mtime_ns,
                    dataless, nlink, nlink_known, identity_hi, identity_lo
             FROM index_file_objects WHERE id = ?1 AND scope_id = ?2",
            params![file_id, data_scope],
            |r| {
                Ok(ObjectRow {
                    logical: r.get(0)?,
                    allocated: r.get(1)?,
                    allocated_known: r.get(2)?,
                    mtime_ns: r.get(3)?,
                    dataless: r.get(4)?,
                    nlink: r.get(5)?,
                    nlink_known: r.get(6)?,
                    hi: r.get(7)?,
                    lo: r.get(8)?,
                })
            },
        )
        .optional()?;
    let Some(ObjectRow {
        logical,
        allocated,
        allocated_known,
        mtime_ns,
        dataless,
        nlink,
        nlink_known,
        hi,
        lo,
    }) = row
    else {
        return Ok(None);
    };
    Ok(Some(IndexedLargeObject {
        path: path.to_string_lossy().into_owned(),
        name: display_name(&raw_name),
        logical_bytes: logical.max(0) as u64,
        allocated_bytes: if allocated_known != 0 {
            allocated.max(0) as u64
        } else {
            0
        },
        allocated_known: allocated_known != 0,
        mtime_ms: mtime_ns.unwrap_or(0).div_euclid(1_000_000),
        dev: parse_volume_dev(&scope_info.volume_id),
        ino: lo as u64,
        ino_hi: hi as u64,
        nlink: nlink.max(1) as u64,
        nlink_known: nlink_known != 0,
        dataless: dataless != 0,
        in_repo: flags & DIR_HAS_GIT != 0,
        dir_flags: flags,
        root: root.to_string_lossy().into_owned(),
    }))
}
