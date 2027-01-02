//! Full-scan index writer with transactional generation commit.

use std::collections::{HashMap, HashSet};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rusqlite::types::Value;
use rusqlite::{params, params_from_iter, Connection, ErrorCode, OptionalExtension};
use serde::{Deserialize, Serialize};

use muxlayer_cleanup::accounting::AccountingSummary;
use muxlayer_cleanup::inventory::{DirScanEntry, EntryKind};

use crate::db::IndexDb;
use crate::names::{encode_name, encode_path};
use crate::preview::{PreviewAccumulator, ProvisionalPreview};
use crate::{IndexError, Result};

pub const SCANNER_VERSION: i64 = 1;
pub const RULE_VERSION: i64 = 1;

pub fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScopeSpec {
    pub root: PathBuf,
    pub scope_fingerprint: String,
}

impl ScopeSpec {
    pub fn for_root(root: &Path) -> Self {
        let fp = crate::names::fnv1a_hex(&[encode_path(root).as_slice()]);
        Self {
            root: root.to_path_buf(),
            scope_fingerprint: fp,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildCounters {
    pub entries: u64,
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    pub other: u64,
    pub errors: u64,
    pub implicit_dirs: u64,
}

#[derive(Debug, Clone, Copy, Default)]
struct HardlinkHint {
    nlink: u64,
    nlink_known: bool,
    alloc: u64,
    allocated_known: bool,
    clone_known: bool,
    ext_flags: u64,
    clone_ref_count: u32,
    occurrences: u64,
}

/// In-memory accounting inputs gathered by the full-scan writer while it
/// already visits every entry. Lets `finish` classify hard links and count
/// entry kinds without a second 5M-row scan of the entry table.
#[derive(Debug, Default)]
struct AccountingHints {
    entries_files: u64,
    dirs: u64,
    symlinks: u64,
    hardlinks: HashMap<i64, HardlinkHint>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CursorUpdate {
    pub journal_kind: String,
    pub journal_id: String,
    pub cursor: i64,
    pub valid_from: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BuildReport {
    pub scope_fingerprint: String,
    pub volume_id: String,
    pub generation: i64,
    pub root_dir_id: i64,
    pub counters: BuildCounters,
    pub accounting: AccountingSummary,
    pub elapsed_ms: u64,
    pub db_bytes: u64,
    /// Native walk counters for this build (diagnostics/coverage).
    #[serde(default)]
    pub walk: WalkSummary,
}

/// Serialisable snapshot of the native inventory walk counters used by a full
/// index build. Lets callers report the base-enumeration multiplier and
/// error/fallback counts without re-walking the filesystem.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WalkSummary {
    pub dirs_enumerated: u64,
    pub entries: u64,
    pub files: u64,
    pub dirs: u64,
    pub symlinks: u64,
    pub other: u64,
    pub errors: u64,
    pub bulk_calls: u64,
    pub metadata_calls: u64,
    pub metadata_backfills: u64,
    pub bulk_fallback_dirs: u64,
    pub duplicate_dirs_skipped: u64,
    pub used_bulk: bool,
    pub clone_attrs: bool,
}

struct PendingFile {
    dir_id: i64,
    name: Vec<u8>,
    entry: DirScanEntry,
}

#[derive(Debug, Clone, Copy, Default)]
struct DirMeta {
    identity_known: bool,
    ino_hi: u64,
    ino_lo: u64,
    mtime_ns: Option<i64>,
    ctime_ns: Option<i64>,
    flags: u32,
}

/// Pack small per-file flags into the physically stored `meta` column;
/// `index_file_objects` exposes the original names as virtual generated
/// columns so queries keep the same schema surface without paying a byte per
/// boolean in every row.
pub(crate) fn file_object_meta(entry: &DirScanEntry) -> i64 {
    let kind = entry.kind.as_u8() as i64 & 3;
    ((entry.identity_known as i64) & 1)
        | (kind << 1)
        | (((entry.nlink_known as i64) & 1) << 3)
        | (((entry.allocated_known as i64) & 1) << 4)
        | (((entry.dataless as i64) & 1) << 5)
        | (((entry.clone_known as i64) & 1) << 6)
        | ((entry.clone_ref_count as i64 & 0xfffff) << 7)
        | (((entry.flags as i64) & 0xffff_ffff) << 27)
        | (if entry.ext_flags & 0x1 != 0 { 1i64 << 59 } else { 0 })
        | (if entry.ext_flags & 0x10 != 0 { 1i64 << 60 } else { 0 })
        | (if entry.ext_flags & 0x40 != 0 { 1i64 << 61 } else { 0 })
}

pub fn volume_id_for(path: &Path) -> String {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match std::fs::symlink_metadata(path) {
            Ok(m) => format!("dev:{}", m.dev()),
            Err(_) => "dev:0".to_string(),
        }
    }
    #[cfg(windows)]
    {
        match muxlayer_cleanup::inventory::windows::file_identity(path) {
            Some((serial, _, _)) => format!("winvol:{serial}"),
            None => "winvol:0".to_string(),
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = path;
        "vol:unknown".to_string()
    }
}

fn dir_meta(path: &Path) -> DirMeta {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return DirMeta::default();
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let mtime_ns = meta
            .mtime()
            .checked_mul(1_000_000_000)
            .and_then(|v| v.checked_add(meta.mtime_nsec()));
        let ctime_ns = meta
            .ctime()
            .checked_mul(1_000_000_000)
            .and_then(|v| v.checked_add(meta.ctime_nsec()));
        DirMeta {
            identity_known: meta.ino() != 0,
            ino_hi: 0,
            ino_lo: meta.ino(),
            mtime_ns,
            ctime_ns,
            flags: {
                #[cfg(target_os = "macos")]
                {
                    use std::os::macos::fs::MetadataExt as MacExt;
                    MacExt::st_flags(&meta)
                }
                #[cfg(not(target_os = "macos"))]
                {
                    0
                }
            },
        }
    }
    #[cfg(windows)]
    {
        let (serial, lo, hi) = muxlayer_cleanup::inventory::windows::file_identity(path)
            .unwrap_or((0, 0, 0));
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_nanos() as i64);
        let _ = serial;
        DirMeta {
            identity_known: lo != 0 || hi != 0,
            ino_hi: hi,
            ino_lo: lo,
            mtime_ns,
            ctime_ns: None,
            flags: 0,
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = meta;
        DirMeta::default()
    }
}

/// Objects that need a row in the sparse clone side table: anything with a
/// clone id, or clone metadata in the shared/may-be-shared categories that
/// accounting must classify without scanning every object's raw meta flags.
pub(crate) fn needs_clone_side_row(entry: &DirScanEntry) -> bool {
    entry.clone_id != 0
        || (entry.clone_known
            && ((entry.ext_flags & 0x1) != 0
                || ((entry.ext_flags & 0x40) != 0 && entry.clone_ref_count > 1)))
}

pub(crate) fn dir_identity_of(path: &Path) -> (bool, u64, u64) {
    let m = dir_meta(path);
    (m.identity_known, m.ino_hi, m.ino_lo)
}

pub struct FullScanWriter<'a> {
    conn: &'a Connection,
    /// Public scope fingerprint (what callers query with).
    public_scope: String,
    /// Storage key used on row tables. Equal to `public_scope` for a fresh
    /// build; a unique staging key for a rebuild so the previous generation
    /// stays readable until the atomic publish switch in `finish`.
    data_scope: String,
    data_scope_id: i64,
    volume_id: String,
    root_path: PathBuf,
    generation: i64,
    root_dir_id: i64,
    dir_cache: HashMap<PathBuf, i64>,
    last_parent: Option<(PathBuf, i64)>,
    started: Instant,
    direct: HashMap<i64, DirectAcc>,
    pub counters: BuildCounters,
    tx_open: bool,
    chunk_entries: u64,
    old_data_key: Option<String>,
    preview: PreviewAccumulator,
    preview_seq: u64,
    hardlink_hints: HashMap<i64, HardlinkHint>,
    pending_files: Vec<PendingFile>,
    pending_identities: HashSet<(u64, u64)>,
}

const CHUNK_ENTRIES: u64 = 250_000;
const PENDING_FLUSH_ROWS: usize = 2000;
const DELETE_CHUNK: usize = 20_000;
static BUILD_SEQ: AtomicU64 = AtomicU64::new(1);

fn staging_key(public_scope: &str) -> String {
    let seq = BUILD_SEQ.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    // PID + nanoseconds + per-process sequence keep staging keys unique even
    // if a second process ever opens the same index database.
    format!(
        "{public_scope}#stg-{}-{}-{nanos}-{seq}",
        std::process::id(),
        now_ms()
    )
}

fn delete_scope_rows_batch(conn: &Connection, table: &str, scope_id: i64) -> Result<usize> {
    let sql = match table {
        // WITHOUT ROWID tables: delete by primary key in bounded batches.
        "index_directory_entries" => format!(
            "DELETE FROM index_directory_entries WHERE (scope_id, dir_id, name) IN (SELECT scope_id, dir_id, name FROM index_directory_entries WHERE scope_id = ?1 LIMIT {DELETE_CHUNK})"
        ),
        "index_directory_aggregates" => format!(
            "DELETE FROM index_directory_aggregates WHERE (scope_id, dir_id) IN (SELECT scope_id, dir_id FROM index_directory_aggregates WHERE scope_id = ?1 LIMIT {DELETE_CHUNK})"
        ),
        _ => format!(
            "DELETE FROM {table} WHERE rowid IN (SELECT rowid FROM {table} WHERE scope_id = ?1 LIMIT {DELETE_CHUNK})"
        ),
    };
    let mut stmt = conn.prepare(&sql)?;
    Ok(stmt.execute([scope_id])?)
}

/// Delete every row belonging to a storage key in bounded autocommit chunks so
/// a crash or cancel never leaves a giant rollback journal.
pub(crate) fn delete_scope_rows_chunked(conn: &Connection, scope_key: &str) -> Result<()> {
    let Some(scope_id) = crate::schema::scope_id_for_key(conn, scope_key)? else {
        return Ok(());
    };
    delete_scope_rows_by_id(conn, scope_id)?;
    let mut stmt = conn.prepare(
        "DELETE FROM index_projects WHERE root_dir_id IN (SELECT id FROM index_directories WHERE scope_id = ?1)",
    )?;
    stmt.execute([scope_id])?;
    conn.execute(
        "DELETE FROM index_accounting WHERE scope_fingerprint = ?1",
        [scope_key],
    )?;
    Ok(())
}

fn delete_scope_rows_by_id(conn: &Connection, scope_id: i64) -> Result<()> {
    conn.execute(
        "DELETE FROM index_file_clone WHERE scope_id = ?1",
        [scope_id],
    )?;
    for table in [
        "index_directory_entries",
        "index_directory_aggregates",
        "index_file_objects",
        "index_directories",
    ] {
        loop {
            let n = delete_scope_rows_batch(conn, table, scope_id)?;
            if n < DELETE_CHUNK {
                break;
            }
        }
    }
    Ok(())
}

fn cleanup_staging_keys(
    conn: &Connection,
    public_scope: &str,
    keep_key: Option<&str>,
) -> Result<()> {
    let prefix = format!("{public_scope}#stg-");
    let upper = format!("{public_scope}#stg.");
    let mut keys: Vec<(i64, String)> = Vec::new();
    {
        let mut stmt = conn.prepare(
            "SELECT id, key FROM index_storage_keys WHERE key >= ?1 AND key < ?2",
        )?;
        let rows = stmt.query_map(params![&prefix, &upper], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?))
        })?;
        for row in rows {
            keys.push(row?);
        }
    }
    for (id, key) in keys {
        if keep_key == Some(key.as_str()) {
            continue;
        }
        delete_scope_rows_by_id(conn, id)?;
        let _ = conn.execute(
            "DELETE FROM index_accounting WHERE scope_fingerprint = ?1",
            [&key],
        );
        let _ = conn.execute("DELETE FROM index_storage_keys WHERE id = ?1", [id]);
    }
    conn.execute(
        "DELETE FROM index_generations WHERE scope_fingerprint = ?1 AND status = 'building'",
        [public_scope],
    )?;
    // If the active generation now lives under another storage key, rows left
    // under the public key (e.g. an interrupted reclaim after the very first
    // staging publish) are invisible orphans; reclaim them here as well.
    let active_key: Option<(i64, String)> = conn
        .query_row(
            "SELECT active_generation, COALESCE(storage_key, '') FROM index_scopes WHERE scope_fingerprint = ?1",
            [public_scope],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((active, key)) = active_key {
        if active > 0 && !key.is_empty() && key != public_scope {
            delete_scope_rows_chunked(conn, public_scope)?;
        }
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, Default)]
struct DirectAcc {
    files: u64,
    dirs: u64,
    alloc: u64,
    logical: u64,
    shared: u64,
    unknown: u64,
}

impl<'a> FullScanWriter<'a> {
    pub fn begin(db: &'a mut IndexDb, spec: &ScopeSpec) -> Result<Self> {
        let started = Instant::now();
        let meta = std::fs::symlink_metadata(&spec.root)?;
        if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
            return Err(IndexError::Invalid(format!(
                "扫描根不是普通目录：{}",
                spec.root.display()
            )));
        }
        let volume_id = volume_id_for(&spec.root);
        let conn: &'a Connection = &db.conn;
        let public_scope = spec.scope_fingerprint.clone();
        // A scope with an active generation is rebuilt under a staging key so
        // readers keep seeing the previous committed snapshot until publish.
        let existing: Option<(i64, String)> = conn
            .query_row(
                "SELECT active_generation, COALESCE(storage_key, '') FROM index_scopes WHERE scope_fingerprint = ?1",
                [&public_scope],
                |r| Ok((r.get::<_, i64>(0)?, r.get::<_, String>(1)?)),
            )
            .optional()?;
        let staging = existing
            .as_ref()
            .map(|(active, _)| *active > 0)
            .unwrap_or(false);
        let old_data_key = existing.as_ref().map(|(_, sk)| {
            if sk.is_empty() {
                public_scope.clone()
            } else {
                sk.clone()
            }
        });
        cleanup_staging_keys(conn, &public_scope, old_data_key.as_deref())?;
        if !staging {
            // No valid generation exists: remove rows left by a failed fresh
            // build of this scope (or a retired storage key), then start clean.
            if let Some(old) = old_data_key.as_ref() {
                delete_scope_rows_chunked(conn, old)?;
            }
            delete_scope_rows_chunked(conn, &public_scope)?;
        }
        let data_scope = if staging {
            staging_key(&public_scope)
        } else {
            public_scope.clone()
        };
        conn.execute_batch("BEGIN IMMEDIATE;")?;
        let data_scope_id = crate::schema::intern_scope_id(conn, &data_scope)?;
        // Only drop non-unique secondary indexes when the whole database has
        // no other active scope either; otherwise rebuilding one scope must
        // not degrade queries for unrelated live scopes.
        let active_scopes: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM index_scopes WHERE active_generation > 0",
                [],
                |r| r.get(0),
            )
            .unwrap_or(1);
        let deferred_dropped = !staging && active_scopes == 0;
        if deferred_dropped {
            // Fresh bulk build: drop non-unique secondary indexes inside the
            // transaction and recreate them once after all rows are ingested.
            crate::schema::drop_deferred_indexes(conn)?;
        }
        let started_ms = now_ms();
        conn.execute(
            "INSERT INTO index_generations(scope_fingerprint, scanner_version, rule_version, started_ms, status)
             VALUES (?1, ?2, ?3, ?4, 'building')",
            params![&public_scope, SCANNER_VERSION, RULE_VERSION, started_ms],
        )?;
        let generation = conn.last_insert_rowid();
        let root_name = spec
            .root
            .file_name()
            .map(encode_name)
            .unwrap_or_else(|| encode_path(&spec.root));
        let root_meta = dir_meta(&spec.root);
        conn.execute(
            "INSERT INTO index_directories(scope_id, parent_id, depth, name,
                identity_known, identity_hi, identity_lo, mtime_ns, ctime_ns, flags)
             VALUES (?1, 0, 0, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                data_scope_id,
                root_name,
                root_meta.identity_known as i64,
                root_meta.ino_hi as i64,
                root_meta.ino_lo as i64,
                root_meta.mtime_ns,
                root_meta.ctime_ns,
                root_meta.flags
            ],
        )?;
        let root_dir_id = conn.last_insert_rowid();
        if !staging {
            conn.execute(
                "INSERT INTO index_scopes(scope_fingerprint, root_path, volume_id, journal_kind, updated_ms, active_generation, root_dir_id, storage_key)
                 VALUES (?1, ?2, ?3, 'none', ?4, 0, ?5, ?6)
                 ON CONFLICT(scope_fingerprint) DO UPDATE SET
                   root_path = excluded.root_path,
                   volume_id = excluded.volume_id,
                   updated_ms = excluded.updated_ms,
                   root_dir_id = excluded.root_dir_id,
                   storage_key = excluded.storage_key",
                params![
                    &public_scope,
                    encode_path(&spec.root),
                    &volume_id,
                    started_ms,
                    root_dir_id,
                    &data_scope
                ],
            )?;
        }
        let mut dir_cache = HashMap::new();
        dir_cache.insert(spec.root.clone(), root_dir_id);
        Ok(Self {
            conn,
            public_scope,
            data_scope,
            data_scope_id,
            volume_id,
            root_path: spec.root.clone(),
            generation,
            root_dir_id,
            dir_cache,
            last_parent: None,
            started,
            direct: HashMap::new(),
            counters: BuildCounters::default(),
            tx_open: true,
            chunk_entries: 0,
            old_data_key,
            preview: PreviewAccumulator::new(&spec.root),
            preview_seq: 0,
            hardlink_hints: HashMap::new(),
            pending_files: Vec::new(),
            pending_identities: HashSet::new(),
        })
    }

    fn ensure_tx(&mut self) -> Result<()> {
        if !self.tx_open {
            self.conn.execute_batch("BEGIN IMMEDIATE;")?;
            self.tx_open = true;
        }
        Ok(())
    }

    fn commit_chunk(&mut self) -> Result<()> {
        if self.tx_open {
            self.flush_pending_files()?;
            self.conn.execute_batch("COMMIT;")?;
            self.tx_open = false;
            self.chunk_entries = 0;
        }
        Ok(())
    }

    fn rollback_open_tx(&mut self) {
        self.pending_files.clear();
        self.pending_identities.clear();
        if self.tx_open {
            let _ = self.conn.execute_batch("ROLLBACK;");
            self.tx_open = false;
        }
    }

    fn query_dir_id(&self, parent_id: i64, name: &[u8]) -> Result<Option<i64>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id FROM index_directories WHERE scope_id = ?1 AND parent_id = ?2 AND name = ?3",
        )?;
        Ok(stmt
            .query_row(params![self.data_scope_id, parent_id, name], |r| r.get(0))
            .optional()?)
    }

    fn find_dir_by_identity(&self, entry: &DirScanEntry) -> Result<Option<i64>> {
        if !entry.identity_known {
            return Ok(None);
        }
        let mut stmt = self.conn.prepare_cached(
            "SELECT id FROM index_directories WHERE scope_id = ?1 AND identity_hi = ?2 AND identity_lo = ?3 AND identity_known = 1",
        )?;
        Ok(stmt
            .query_row(
                params![self.data_scope_id, entry.ino_hi as i64, entry.ino as i64],
                |r| r.get(0),
            )
            .optional()?)
    }

    fn insert_implicit_dir(&mut self, parent_id: i64, name: &OsStr, path: &Path) -> Result<i64> {
        let meta = dir_meta(path);
        if meta.identity_known {
            let existing: Option<i64> = self
                .conn
                .prepare_cached(
                    "SELECT id FROM index_directories WHERE scope_id = ?1 AND identity_known = 1 AND identity_hi = ?2 AND identity_lo = ?3",
                )?
                .query_row(
                    params![self.data_scope_id, meta.ino_hi as i64, meta.ino_lo as i64],
                    |r| r.get(0),
                )
                .optional()?;
            if let Some(id) = existing {
                return Ok(id);
            }
        }
        let depth: i64 = self
            .conn
            .prepare_cached("SELECT depth FROM index_directories WHERE id = ?1")?
            .query_row([parent_id], |r| r.get(0))?;
        let name_bytes = encode_name(name);
        self.conn.execute(
            "INSERT INTO index_directories(scope_id, parent_id, depth, name,
                identity_known, identity_hi, identity_lo, mtime_ns, ctime_ns, flags)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                self.data_scope_id,
                parent_id,
                depth + 1,
                name_bytes,
                meta.identity_known as i64,
                meta.ino_hi as i64,
                meta.ino_lo as i64,
                meta.mtime_ns,
                meta.ctime_ns,
                meta.flags
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.counters.implicit_dirs += 1;
        Ok(id)
    }

    fn resolve_dir_path(&mut self, path: &Path) -> Result<i64> {
        // Streaming walkers emit consecutive batches for the same directory;
        // reuse the last resolution before touching the path cache.
        if let Some((last_path, last_id)) = &self.last_parent {
            if last_path.as_path() == path {
                return Ok(*last_id);
            }
        }
        if let Some(id) = self.dir_cache.get(path) {
            let id = *id;
            self.last_parent = Some((path.to_path_buf(), id));
            return Ok(id);
        }
        let rel = path.strip_prefix(&self.root_path).map_err(|_| {
            IndexError::Invalid(format!("路径不在索引根内：{}", path.display()))
        })?;
        let mut cur = self.root_dir_id;
        let mut cur_path = self.root_path.clone();
        for comp in rel.components() {
            let name = comp.as_os_str();
            if name.is_empty() {
                continue;
            }
            cur_path.push(name);
            if let Some(id) = self.dir_cache.get(&cur_path) {
                cur = *id;
                continue;
            }
            let name_bytes = encode_name(name);
            let id = match self.query_dir_id(cur, &name_bytes)? {
                Some(id) => id,
                None => self.insert_implicit_dir(cur, name, &cur_path)?,
            };
            self.cache_dir(cur_path.clone(), id);
            cur = id;
        }
        self.last_parent = Some((path.to_path_buf(), cur));
        Ok(cur)
    }

    fn cache_dir(&mut self, path: PathBuf, id: i64) {
        // Bounded path cache: evict one arbitrary entry instead of clearing
        // the whole map so frequently revisited ancestor paths survive.
        const MAX_DIR_CACHE: usize = 65_536;
        if self.dir_cache.len() >= MAX_DIR_CACHE {
            if let Some(key) = self.dir_cache.keys().next().cloned() {
                self.dir_cache.remove(&key);
            }
        }
        self.dir_cache.insert(path, id);
    }

    /// Flush buffered plain (single-link, non-clone) file objects and their
    /// directory entries as multi-row INSERT statements. SQLite opens a
    /// statement journal for every individual INSERT into a table with a
    /// unique index; batching amortizes that page copy across the whole chunk
    /// instead of paying it once per file.
    fn flush_pending_files(&mut self) -> Result<()> {
        if self.pending_files.is_empty() {
            return Ok(());
        }
        let pending = std::mem::take(&mut self.pending_files);
        self.pending_identities.clear();
        for chunk in pending.chunks(PENDING_FLUSH_ROWS) {
            let base_id: i64 = self.conn.query_row(
                "SELECT COALESCE(MAX(id), 0) FROM index_file_objects",
                [],
                |r| r.get(0),
            )?;
            let mut ids: Vec<i64> = Vec::with_capacity(chunk.len());
            let mut sql = String::with_capacity(
                "INSERT INTO index_file_objects(scope_id, id, meta, identity_hi, identity_lo, nlink, logical_bytes, allocated_bytes, mtime_ns, ctime_ns, rep_dir_id, rep_name) VALUES ".len()
                    + chunk.len() * 32,
            );
            sql.push_str(
                "INSERT INTO index_file_objects(scope_id, id, meta, identity_hi, identity_lo, nlink, logical_bytes, allocated_bytes, mtime_ns, ctime_ns, rep_dir_id, rep_name) VALUES ",
            );
            let mut vals: Vec<Value> = Vec::with_capacity(chunk.len() * 12);
            for (i, pf) in chunk.iter().enumerate() {
                let id = base_id + 1 + i as i64;
                ids.push(id);
                if i > 0 {
                    sql.push(',');
                }
                sql.push_str("(?,?,?,?,?,?,?,?,?,?,?,?)");
                vals.push(Value::Integer(self.data_scope_id));
                vals.push(Value::Integer(id));
                vals.push(Value::Integer(file_object_meta(&pf.entry)));
                vals.push(Value::Integer(pf.entry.ino_hi as i64));
                vals.push(Value::Integer(pf.entry.ino as i64));
                vals.push(Value::Integer(pf.entry.nlink as i64));
                vals.push(Value::Integer(pf.entry.logical_bytes as i64));
                vals.push(Value::Integer(pf.entry.allocated_bytes as i64));
                vals.push(match pf.entry.mtime_ns { Some(v) => Value::Integer(v), None => Value::Null });
                vals.push(match pf.entry.ctime_ns { Some(v) => Value::Integer(v), None => Value::Null });
                vals.push(Value::Integer(pf.dir_id));
                vals.push(Value::Blob(pf.name.clone()));
            }
            match self.conn.execute(&sql, params_from_iter(vals.iter())) {
                Ok(_) => {}
                Err(rusqlite::Error::SqliteFailure(err, _))
                    if err.code == ErrorCode::ConstraintViolation =>
                {
                    // A surprising identity collision (e.g. a filesystem whose
                    // nlink is inaccurate) rolled the multi-row statement back;
                    // fall back to the per-row upsert path, which detects and
                    // merges duplicate identities.
                    for pf in chunk {
                        let id = self.upsert_file_object(&pf.entry, pf.dir_id, &pf.name)?;
                        self.upsert_entry(pf.dir_id, &pf.name, EntryKind::File, Some(id), None)?;
                    }
                    continue;
                }
                Err(e) => return Err(e.into()),
            }
            let mut esql = String::with_capacity(
                "INSERT INTO index_directory_entries(scope_id, dir_id, name, kind, file_object_id, child_dir_id) VALUES ".len()
                    + chunk.len() * 22,
            );
            esql.push_str(
                "INSERT INTO index_directory_entries(scope_id, dir_id, name, kind, file_object_id, child_dir_id) VALUES ",
            );
            let mut evals: Vec<Value> = Vec::with_capacity(chunk.len() * 6);
            for (i, pf) in chunk.iter().enumerate() {
                if i > 0 { esql.push(','); }
                esql.push_str("(?,?,?,?,?,NULL)");
                evals.push(Value::Integer(self.data_scope_id));
                evals.push(Value::Integer(pf.dir_id));
                evals.push(Value::Blob(pf.name.clone()));
                evals.push(Value::Integer(0));
                evals.push(Value::Integer(ids[i]));
            }
            match self.conn.execute(&esql, params_from_iter(evals.iter())) {
                Ok(_) => {}
                Err(rusqlite::Error::SqliteFailure(err, _))
                    if err.code == ErrorCode::ConstraintViolation =>
                {
                    for (i, pf) in chunk.iter().enumerate() {
                        self.upsert_entry(pf.dir_id, &pf.name, EntryKind::File, Some(ids[i]), None)?;
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        Ok(())
    }

    fn upsert_file_object(&mut self, entry: &DirScanEntry, dir_id: i64, name: &[u8]) -> Result<i64> {
        if entry.identity_known {
            let mut stmt = self.conn.prepare_cached(
                "INSERT INTO index_file_objects(scope_id, meta,
                    identity_hi, identity_lo, nlink, logical_bytes,
                    allocated_bytes, mtime_ns, ctime_ns,
                    rep_dir_id, rep_name)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)
                 ON CONFLICT(scope_id, identity_hi, identity_lo) WHERE identity_known = 1
                 DO UPDATE SET
                    meta = excluded.meta,
                    nlink = excluded.nlink,
                    logical_bytes = excluded.logical_bytes,
                    allocated_bytes = excluded.allocated_bytes,
                    mtime_ns = excluded.mtime_ns,
                    ctime_ns = excluded.ctime_ns,
                    rep_dir_id = CASE WHEN index_file_objects.rep_dir_id = 0
                        OR excluded.rep_dir_id < index_file_objects.rep_dir_id
                        OR (excluded.rep_dir_id = index_file_objects.rep_dir_id AND excluded.rep_name < index_file_objects.rep_name)
                        THEN excluded.rep_dir_id ELSE index_file_objects.rep_dir_id END,
                    rep_name = CASE WHEN index_file_objects.rep_dir_id = 0
                        OR excluded.rep_dir_id < index_file_objects.rep_dir_id
                        OR (excluded.rep_dir_id = index_file_objects.rep_dir_id AND excluded.rep_name < index_file_objects.rep_name)
                        THEN excluded.rep_name ELSE index_file_objects.rep_name END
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
            let mut stmt = self.conn.prepare_cached(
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

    fn upsert_file_clone(&mut self, object_id: i64, entry: &DirScanEntry) -> Result<()> {
        // Full builds write into a newly interned scope id, so there is never
        // a pre-existing clone row to clear. Only rows that actually carry
        // clone/extended attributes touch the sparse side table; this keeps
        // the hot per-file path free of extra SQL statements.
        if needs_clone_side_row(entry) {
            self.conn.execute(
                "INSERT INTO index_file_clone(scope_id, file_object_id, clone_id)
                 VALUES (?1, ?2, ?3)
                 ON CONFLICT(scope_id, file_object_id) DO UPDATE SET
                    clone_id = excluded.clone_id",
                params![self.data_scope_id, object_id, entry.clone_id as i64],
            )?;
        }
        Ok(())
    }

    fn upsert_entry(
        &mut self,
        dir_id: i64,
        name: &[u8],
        kind: EntryKind,
        file_object_id: Option<i64>,
        child_dir_id: Option<i64>,
    ) -> Result<()> {
        // Full builds start from an empty scope, so a plain INSERT is enough
        // (the unique index still enforces correctness); avoid per-row
        // conflict-resolution work.
        let mut stmt = self.conn.prepare_cached(
            "INSERT INTO index_directory_entries(scope_id, dir_id, name, kind, file_object_id, child_dir_id)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?;
        stmt.execute(params![
            self.data_scope_id,
            dir_id,
            name,
            kind.as_u8() as i64,
            file_object_id,
            child_dir_id
        ])?;
        Ok(())
    }

    fn ensure_child_dir(
        &mut self,
        parent_id: i64,
        parent_path: &Path,
        entry: &DirScanEntry,
    ) -> Result<i64> {
        let child_path = parent_path.join(&entry.name);
        if let Some(id) = self.dir_cache.get(&child_path) {
            self.update_dir_meta(*id, entry)?;
            return Ok(*id);
        }
        let name_bytes = encode_name(&entry.name);
        let existing = self.query_dir_id(parent_id, &name_bytes)?;
        let id = if let Some(id) = existing {
            self.update_dir_meta(id, entry)?;
            id
        } else if let Some(id) = self.find_dir_by_identity(entry)? {
            self.update_dir_meta(id, entry)?;
            id
        } else {
            let depth: i64 = self
                .conn
                .prepare_cached("SELECT depth FROM index_directories WHERE id = ?1")?
                .query_row([parent_id], |r| r.get(0))?;
            self.conn.execute(
                "INSERT INTO index_directories(scope_id, parent_id, depth, name,
                    identity_known, identity_hi, identity_lo, mtime_ns, ctime_ns, flags)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
                params![
                    self.data_scope_id,
                    parent_id,
                    depth + 1,
                    name_bytes,
                    entry.identity_known as i64,
                    entry.ino_hi as i64,
                    entry.ino as i64,
                    entry.mtime_ns,
                    entry.ctime_ns,
                    entry.flags as i64
                ],
            )?;
            let id = self.conn.last_insert_rowid();
            id
        };
        self.cache_dir(child_path, id);
        Ok(id)
    }

    fn update_dir_meta(&self, id: i64, entry: &DirScanEntry) -> Result<()> {
        let mut stmt = self.conn.prepare_cached(
            "UPDATE index_directories SET
                identity_known = CASE WHEN ?2 THEN 1 ELSE identity_known END,
                identity_hi = CASE WHEN ?2 THEN ?3 ELSE identity_hi END,
                identity_lo = CASE WHEN ?2 THEN ?4 ELSE identity_lo END,
                mtime_ns = COALESCE(?5, mtime_ns),
                ctime_ns = COALESCE(?6, ctime_ns),
                flags = ?7
             WHERE id = ?1",
        )?;
        stmt.execute(params![
            id,
            entry.identity_known as i64,
            entry.ino_hi as i64,
            entry.ino as i64,
            entry.mtime_ns,
            entry.ctime_ns,
            entry.flags as i64
        ])?;
        Ok(())
    }

    /// Ingest one directory entry under `parent_path` (called from the
    /// streaming inventory sink; safe in any worker order).
    pub fn ingest(&mut self, parent_path: &Path, entry: &DirScanEntry) -> Result<()> {
        self.ingest_entry(parent_path, entry, true)
    }

    fn ingest_entry(
        &mut self,
        parent_path: &Path,
        entry: &DirScanEntry,
        observe_preview: bool,
    ) -> Result<()> {
        self.ensure_tx()?;
        let parent_id = self.resolve_dir_path(parent_path)?;
        let name_bytes = encode_name(&entry.name);
        let acc = self.direct.entry(parent_id).or_default();
        match entry.kind {
            EntryKind::Dir => {
                acc.dirs = acc.dirs.saturating_add(1);
                let child_id = self.ensure_child_dir(parent_id, parent_path, entry)?;
                self.upsert_entry(
                    parent_id,
                    &name_bytes,
                    EntryKind::Dir,
                    None,
                    Some(child_id),
                )?;
                self.counters.dirs += 1;
            }
            EntryKind::File => {
                acc.files = acc.files.saturating_add(1);
                let logical = entry.logical_bytes;
                if entry.allocated_known {
                    acc.alloc = acc.alloc.saturating_add(entry.allocated_bytes);
                    if entry.nlink_known && entry.nlink > 1 {
                        acc.shared = acc.shared.saturating_add(entry.allocated_bytes);
                    }
                } else {
                    acc.unknown = acc.unknown.saturating_add(logical);
                }
                if !entry.nlink_known && entry.nlink == 0 {
                    acc.unknown = acc.unknown.saturating_add(logical);
                }
                acc.logical = acc.logical.saturating_add(logical);
                let can_buffer = entry.identity_known
                    && entry.nlink_known
                    && entry.nlink <= 1
                    && !needs_clone_side_row(entry);
                if can_buffer {
                    self.pending_identities.insert((entry.ino_hi, entry.ino));
                    self.pending_files.push(PendingFile {
                        dir_id: parent_id,
                        name: name_bytes,
                        entry: entry.clone(),
                    });
                } else {
                    // A later hard link (or inconsistent nlink) can reference
                    // an identity still sitting in the pending buffer. Flush
                    // first so the conflict is resolved against the real row.
                    if entry.identity_known
                        && self.pending_identities.contains(&(entry.ino_hi, entry.ino))
                    {
                        self.flush_pending_files()?;
                    }
                    let object_id = self.upsert_file_object(entry, parent_id, &name_bytes)?;
                    if entry.nlink > 1 || self.hardlink_hints.contains_key(&object_id) {
                        let hint = self.hardlink_hints.entry(object_id).or_default();
                        if entry.nlink > 1 {
                            // Latest metadata wins, matching the object row's
                            // ON CONFLICT DO UPDATE meta assignment.
                            *hint = HardlinkHint {
                                nlink: entry.nlink.max(0),
                                nlink_known: entry.nlink_known,
                                alloc: entry.allocated_bytes.max(0),
                                allocated_known: entry.allocated_known,
                                clone_known: entry.clone_known,
                                ext_flags: entry.ext_flags,
                                clone_ref_count: entry.clone_ref_count.max(0),
                                occurrences: hint.occurrences,
                            };
                        }
                        hint.occurrences = hint.occurrences.saturating_add(1);
                    }
                    self.upsert_entry(
                        parent_id,
                        &name_bytes,
                        EntryKind::File,
                        Some(object_id),
                        None,
                    )?;
                }
                self.counters.files += 1;
            }
            EntryKind::Symlink => {
                // Store symlink identity/mtime as a file object (kind=2) so
                // inventory-derived tree snapshots can be verified at deletion.
                let object_id = self.upsert_file_object(entry, parent_id, &name_bytes)?;
                self.upsert_entry(
                    parent_id,
                    &name_bytes,
                    EntryKind::Symlink,
                    Some(object_id),
                    None,
                )?;
                self.counters.symlinks += 1;
            }
            EntryKind::Other => {
                self.upsert_entry(parent_id, &name_bytes, EntryKind::Other, None, None)?;
                self.counters.other += 1;
            }
        }
        self.counters.entries += 1;
        self.chunk_entries += 1;
        if observe_preview {
            self.preview.observe_batch(parent_path, std::slice::from_ref(entry));
        }
        if self.pending_files.len() >= PENDING_FLUSH_ROWS {
            self.flush_pending_files()?;
        }
        if self.chunk_entries >= CHUNK_ENTRIES {
            self.commit_chunk()?;
        }
        Ok(())
    }

    pub fn ingest_batch(&mut self, parent_path: &Path, entries: &[DirScanEntry]) -> Result<()> {
        for entry in entries {
            self.ingest_entry(parent_path, entry, false)?;
        }
        // Preview is accumulated per directory batch so the root/top-level
        // and cache-ancestor lookups happen once for the whole batch.
        self.preview.observe_batch(parent_path, entries);
        Ok(())
    }

    /// Bounded provisional snapshot of what has been ingested so far. The
    /// result is read-only and cannot authorize cleanup.
    pub fn preview_snapshot(&mut self, permission_denied: u64) -> ProvisionalPreview {
        self.preview_seq = self.preview_seq.saturating_add(1);
        let scope = self.root_path.to_string_lossy().into_owned();
        self.preview.snapshot(
            &scope,
            self.preview_seq,
            self.started.elapsed().as_millis() as u64,
            permission_denied,
        )
    }

    fn compute_aggregates(&self) -> Result<()> {
        #[derive(Default, Clone)]
        struct Agg {
            parent: i64,
            depth: i64,
            total_alloc: u64,
            total_logical: u64,
            file_count: u64,
            dir_count: u64,
            direct_bytes: u64,
            shared: u64,
            unknown: u64,
        }
        let mut dirs: Vec<(i64, Agg)> = Vec::new();
        {
            let mut stmt = self.conn.prepare_cached(
                "SELECT id, parent_id, depth FROM index_directories NOT INDEXED WHERE scope_id = ?1",
            )?;
            let rows = stmt.query_map([self.data_scope_id], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows {
                let (id, parent, depth) = row?;
                dirs.push((
                    id,
                    Agg {
                        parent,
                        depth,
                        ..Default::default()
                    },
                ));
            }
        }
        let index_by_id: HashMap<i64, usize> = dirs
            .iter()
            .enumerate()
            .map(|(i, (id, _))| (*id, i))
            .collect();
        for (dir_id, acc) in &self.direct {
            if let Some(&idx) = index_by_id.get(dir_id) {
                let agg = &mut dirs[idx].1;
                agg.file_count = acc.files;
                agg.direct_bytes = acc.alloc;
                agg.total_alloc = acc.alloc;
                agg.total_logical = acc.logical;
                agg.dir_count = acc.dirs;
                agg.unknown = acc.unknown;
                agg.shared = acc.shared;
            }
        }
        let mut order: Vec<usize> = (0..dirs.len()).collect();
        order.sort_by_key(|&i| std::cmp::Reverse(dirs[i].1.depth));
        for &i in &order {
            let parent = dirs[i].1.parent;
            if parent == 0 {
                continue;
            }
            if let Some(&pidx) = index_by_id.get(&parent) {
                let child_total = dirs[i].1.total_alloc;
                let child_logical = dirs[i].1.total_logical;
                let child_files = dirs[i].1.file_count;
                let child_dirs = dirs[i].1.dir_count;
                let child_shared = dirs[i].1.shared;
                let child_unknown = dirs[i].1.unknown;
                let child_depth = dirs[i].1.depth;
                let p = &mut dirs[pidx].1;
                p.total_alloc = p.total_alloc.saturating_add(child_total);
                p.total_logical = p.total_logical.saturating_add(child_logical);
                p.file_count = p.file_count.saturating_add(child_files);
                p.dir_count = p.dir_count.saturating_add(child_dirs);
                p.shared = p.shared.saturating_add(child_shared);
                p.unknown = p.unknown.saturating_add(child_unknown);
                let _ = child_depth;
            }
        }
        let mut stmt = self.conn.prepare_cached(
            "INSERT INTO index_directory_aggregates(scope_id, dir_id,
                total_allocated, total_logical, file_count, dir_count, direct_bytes, shared_bytes,
                unknown_bytes, newest_mtime_ns, depth)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, NULL, ?10)",
        )?;
        for (id, agg) in &dirs {
            stmt.execute(params![
                self.data_scope_id,
                id,
                agg.total_alloc as i64,
                agg.total_logical as i64,
                agg.file_count as i64,
                agg.dir_count as i64,
                agg.direct_bytes as i64,
                agg.shared as i64,
                agg.unknown as i64,
                agg.depth
            ])?;
        }
        Ok(())
    }

    fn store_link_entries(&self) -> Result<()> {
        if self.hardlink_hints.is_empty() {
            return Ok(());
        }
        let mut stmt = self.conn.prepare_cached(
            "INSERT INTO index_file_clone(scope_id, file_object_id, clone_id, link_entries)
             VALUES (?1, ?2, 0, ?3)
             ON CONFLICT(scope_id, file_object_id) DO UPDATE SET
                link_entries = excluded.link_entries",
        )?;
        for (id, hint) in &self.hardlink_hints {
            if hint.nlink_known && hint.nlink > 1 {
                stmt.execute(params![
                    self.data_scope_id,
                    *id,
                    hint.occurrences.max(1) as i64
                ])?;
            }
        }
        Ok(())
    }

    pub fn compute_accounting(&self, errors: u64) -> Result<AccountingSummary> {
        let hints = AccountingHints {
            entries_files: self.counters.files,
            dirs: self.counters.dirs,
            symlinks: self.counters.symlinks,
            hardlinks: self.hardlink_hints.clone(),
        };
        compute_accounting_for_scope_inner(self.conn, self.data_scope_id, errors, Some(&hints))
    }

    /// Compute aggregates + accounting, mark generation completed, publish it
    /// atomically as the scope's active generation and update the volume and
    /// optional change cursor. Everything happens in one final transaction;
    /// rows written under a staging key become visible by switching the
    /// scope's `storage_key`.
    pub fn finish(
        mut self,
        coverage_json: &str,
        cursor: Option<CursorUpdate>,
    ) -> Result<BuildReport> {
        self.ensure_tx()?;
        self.flush_pending_files()?;
        let profile = std::env::var_os("MUXLAYER_INDEX_PROFILE").is_some();
        let t_agg = Instant::now();
        self.compute_aggregates()?;
        let agg_ms = t_agg.elapsed().as_millis();
        let t_idx = Instant::now();
        // Recreate any deferred secondary index (idempotent when present, and
        // also heals indexes left missing by an interrupted fresh build).
        crate::schema::create_deferred_indexes(self.conn)?;
        let idx_ms = t_idx.elapsed().as_millis();
        let t_acct = Instant::now();
        self.store_link_entries()?;
        let accounting = self.compute_accounting(self.counters.errors)?;
        let acct_ms = t_acct.elapsed().as_millis();
        if profile {
            eprintln!(
                "[index-profile] aggregates_ms={agg_ms} deferred_indexes_ms={idx_ms} accounting_ms={acct_ms} entries={}",
                self.counters.entries
            );
        }
        // The caller builds coverage before the unique-object count exists;
        // fill it in from the committed accounting summary.
        let coverage_json = patch_coverage_unique_objects(coverage_json, accounting.files);
        let coverage_json = coverage_json.as_str();
        let completed = now_ms();
        self.conn.execute(
            "UPDATE index_generations SET completed_ms = ?2, status = 'completed', stats_json = ?3, coverage_json = ?4 WHERE id = ?1",
            params![
                self.generation,
                completed,
                serde_json::to_string(&self.counters).unwrap_or_else(|_| "{}".to_string()),
                coverage_json
            ],
        )?;
        let (mount_point, fs_type) = volume_details(&self.root_path);
        self.conn.execute(
            "INSERT INTO index_volumes(volume_id, mount_point, fs_type, capabilities, updated_ms, last_generation)
             VALUES (?1, ?2, ?3, '', ?4, ?5)
             ON CONFLICT(volume_id) DO UPDATE SET
                mount_point = excluded.mount_point,
                fs_type = excluded.fs_type,
                updated_ms = excluded.updated_ms,
                last_generation = excluded.last_generation",
            params![&self.volume_id, mount_point, fs_type, completed, self.generation],
        )?;
        self.conn.execute(
            "INSERT INTO index_scopes(scope_fingerprint, root_path, volume_id, journal_kind, updated_ms, active_generation, root_dir_id, storage_key)
             VALUES (?1, ?2, ?3, 'none', ?4, ?5, ?6, ?7)
             ON CONFLICT(scope_fingerprint) DO UPDATE SET
                root_path = excluded.root_path,
                volume_id = excluded.volume_id,
                updated_ms = excluded.updated_ms,
                active_generation = excluded.active_generation,
                root_dir_id = excluded.root_dir_id,
                storage_key = excluded.storage_key",
            params![
                &self.public_scope,
                encode_path(&self.root_path),
                &self.volume_id,
                completed,
                self.generation,
                self.root_dir_id,
                &self.data_scope
            ],
        )?;
        self.conn.execute(
            "INSERT INTO index_accounting(volume_id, scope_fingerprint, generation, summary_json)
             VALUES (?1, ?2, ?3, ?4)
             ON CONFLICT(volume_id, scope_fingerprint, generation) DO UPDATE SET summary_json = excluded.summary_json",
            params![
                &self.volume_id,
                &self.data_scope,
                self.generation,
                serde_json::to_string(&accounting).unwrap_or_else(|_| "{}".to_string())
            ],
        )?;
        if let Some(c) = cursor {
            self.conn.execute(
                "INSERT INTO index_change_cursors(volume_id, root_key, journal_kind, journal_id, cursor, cursor_valid_from, updated_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)
                 ON CONFLICT(volume_id, root_key) DO UPDATE SET
                    journal_kind = excluded.journal_kind,
                    journal_id = excluded.journal_id,
                    cursor = excluded.cursor,
                    cursor_valid_from = excluded.cursor_valid_from,
                    updated_ms = excluded.updated_ms",
                params![
                    &self.volume_id,
                    &self.public_scope,
                    c.journal_kind,
                    c.journal_id,
                    c.cursor,
                    c.valid_from,
                    completed
                ],
            )?;
        }
        let report = BuildReport {
            scope_fingerprint: self.public_scope.clone(),
            volume_id: self.volume_id.clone(),
            generation: self.generation,
            root_dir_id: self.root_dir_id,
            counters: self.counters.clone(),
            accounting,
            elapsed_ms: self.started.elapsed().as_millis() as u64,
            db_bytes: 0,
            walk: WalkSummary::default(),
        };
        self.conn.execute_batch("COMMIT;")?;
        self.tx_open = false;
        // The new generation is now visible. Reclaim the previous storage
        // key in bounded chunks; a crash mid-reclaim only leaves invisible
        // orphan rows that the next build cleans up.
        if let Some(old_key) = self.old_data_key.clone() {
            if old_key != self.data_scope {
                if let Err(e) = delete_scope_rows_chunked(self.conn, &old_key) {
                    eprintln!("[index] retired scope reclaim failed: {e}");
                }
            }
        }
        Ok(report)
    }

    pub fn rollback(mut self) {
        self.rollback_open_tx();
    }
}

impl Drop for FullScanWriter<'_> {
    fn drop(&mut self) {
        self.rollback_open_tx();
    }
}

fn patch_coverage_unique_objects(coverage_json: &str, unique_file_objects: u64) -> String {
    if coverage_json.trim().is_empty() || coverage_json.trim() == "{}" {
        return coverage_json.to_string();
    }
    let Ok(mut value) = serde_json::from_str::<serde_json::Value>(coverage_json) else {
        return coverage_json.to_string();
    };
    if let Some(obj) = value.as_object_mut() {
        if obj.contains_key("uniqueFileObjects") || obj.contains_key("coverageState") {
            obj.insert(
                "uniqueFileObjects".to_string(),
                serde_json::Value::from(unique_file_objects),
            );
            return value.to_string();
        }
    }
    coverage_json.to_string()
}

pub fn volume_details(root: &Path) -> (String, String) {
    match muxlayer_cleanup::disk::volume_info(root) {
        Some(v) => (v.mount_point, v.fs_type),
        None => (root.to_string_lossy().into_owned(), "unknown".to_string()),
    }
}

/// Shared accounting computation over the indexed file objects in a scope.

/// Fast accounting path for a full build. Raw per-object sums come from one
/// minimal SQLite scan (no per-row CASE trees or virtual-column re-evaluation);
/// clone/may-be-shared classification comes from the sparse clone side table,
/// and hard-link + entry-kind facts come from the writer's in-memory hints.
fn compute_hinted_accounting(
    conn: &Connection,
    scope: i64,
    errors: u64,
    hints: &AccountingHints,
) -> Result<AccountingSummary> {
    let mut estimated = false;
    // Allocation-known bit is meta bit 4; nlink-known bit is meta bit 3;
    // file kind 0 is meta bits 1..2 == 0. Computing with raw meta avoids the
    // virtual generated-column expression being re-evaluated per CASE arm.
    let (object_count, logical_total, unknown_alloc_logical, alloc_known_count, naive_allocated, unknown_nlink_alloc_all, unknown_nlink_count_all): (i64, i64, i64, i64, i64, i64, i64) = conn.query_row(
        "SELECT
            COUNT(*),
            COALESCE(SUM(logical_bytes), 0),
            COALESCE(SUM(logical_bytes * (1 - ((meta >> 4) & 1))), 0),
            COALESCE(SUM((meta >> 4) & 1), 0),
            COALESCE(SUM(allocated_bytes * ((meta >> 4) & 1)), 0),
            COALESCE(SUM(allocated_bytes * ((meta >> 4) & 1) * (1 - ((meta >> 3) & 1))), 0),
            COALESCE(SUM(((meta >> 4) & 1) * (1 - ((meta >> 3) & 1))), 0)
         FROM index_file_objects NOT INDEXED
         WHERE scope_id = ?1 AND ((meta >> 1) & 3) = 0",
        [scope],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?)),
    )?;
    let object_count = object_count.max(0) as u64;
    let logical_total = logical_total.max(0) as u64;
    let unknown_alloc_logical = unknown_alloc_logical.max(0) as u64;
    let alloc_known_count = alloc_known_count.max(0) as u64;
    let naive_allocated = naive_allocated.max(0) as u64;
    let unknown_nlink_alloc_all = unknown_nlink_alloc_all.max(0) as u64;
    let unknown_nlink_count_all = unknown_nlink_count_all.max(0) as u64;
    let allocated_unknown_count = object_count.saturating_sub(alloc_known_count);

    // Sparse side-table rows cover exactly clone/may-be-shared objects (plus
    // hard-link-only rows whose clone flags are all false). Classify those in
    // Rust instead of adding more per-row SQL expressions.
    let mut cs_alloc: u64 = 0;
    let mut ms_alloc: u64 = 0;
    let mut ms_count: u64 = 0;
    let mut overlap_unknown_alloc: u64 = 0;
    let mut overlap_unknown_count: u64 = 0;
    {
        let mut stmt = conn.prepare_cached(
            "SELECT f.meta, f.allocated_bytes
             FROM index_file_clone c
             CROSS JOIN index_file_objects f
               ON f.scope_id = c.scope_id AND f.id = c.file_object_id
             WHERE c.scope_id = ?1 AND ((f.meta >> 1) & 3) = 0",
        )?;
        let rows = stmt.query_map([scope], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (meta, alloc) = row?;
            let alloc = alloc.max(0) as u64;
            let ak = (meta >> 4) & 1;
            let nk = (meta >> 3) & 1;
            let clone_known = (meta >> 6) & 1;
            let refcnt = (meta >> 7) & 0xfffff;
            let ext_may = (meta >> 59) & 1;
            let ext_shared = (meta >> 61) & 1;
            let cs = clone_known == 1 && ext_shared == 1 && refcnt > 1;
            let ms = !cs && clone_known == 1 && ext_may == 1;
            if ak == 1 {
                if cs {
                    cs_alloc = cs_alloc.saturating_add(alloc);
                } else if ms {
                    ms_alloc = ms_alloc.saturating_add(alloc);
                }
            }
            if cs || ms {
                if ms {
                    ms_count = ms_count.saturating_add(1);
                }
                if ak == 1 && nk == 0 {
                    overlap_unknown_alloc = overlap_unknown_alloc.saturating_add(alloc);
                    overlap_unknown_count = overlap_unknown_count.saturating_add(1);
                }
            }
        }
    }
    let unknown_nlink_alloc = unknown_nlink_alloc_all.saturating_sub(overlap_unknown_alloc);
    let unknown_nlink_count = unknown_nlink_count_all.saturating_sub(overlap_unknown_count);
    if allocated_unknown_count > 0 || ms_count > 0 || unknown_nlink_count > 0 {
        estimated = true;
    }

    // Hard links come from the writer's in-memory hints (latest object meta
    // wins, matching the object row upsert), so no second table scan is needed.
    let mut hardlinked_alloc: u64 = 0;
    let mut hardlinked_reclaimable: u64 = 0;
    let mut hardlink_attributed_extra: u64 = 0;
    for hint in hints.hardlinks.values() {
        if !hint.allocated_known || !hint.nlink_known || hint.nlink <= 1 {
            continue;
        }
        let cs = hint.clone_known
            && (hint.ext_flags & 0x40) != 0
            && hint.clone_ref_count > 1;
        if cs {
            continue;
        }
        let ms = hint.clone_known && (hint.ext_flags & 0x1) != 0;
        if ms {
            continue;
        }
        hardlinked_alloc = hardlinked_alloc.saturating_add(hint.alloc);
        let occ = hint.occurrences;
        if occ > 1 {
            hardlink_attributed_extra = hardlink_attributed_extra
                .saturating_add((occ - 1).saturating_mul(hint.alloc));
        }
        if occ >= hint.nlink {
            hardlinked_reclaimable = hardlinked_reclaimable.saturating_add(hint.alloc);
        }
    }
    let _ = unknown_nlink_alloc;
    let simple_reclaimable = naive_allocated
        .saturating_sub(cs_alloc)
        .saturating_sub(ms_alloc)
        .saturating_sub(unknown_nlink_alloc)
        .saturating_sub(hardlinked_alloc);

    // APFS full clone groups: one physical allocation per clone_id.
    let mut clone_dedupe: u64 = 0;
    let mut clone_shared: u64 = 0;
    let mut clone_reclaimable: u64 = 0;
    let mut clone_aliases: u64 = 0;
    {
        let mut stmt = conn.prepare_cached(
            "SELECT COUNT(*), MIN(f.allocated_bytes), MAX(f.clone_ref_count)
             FROM index_file_clone c
             CROSS JOIN index_file_objects f
               ON f.scope_id = c.scope_id AND f.id = c.file_object_id
             WHERE c.scope_id = ?1 AND (f.ext_flags & 64) != 0
               AND f.kind = 0 AND f.allocated_known = 1
               AND f.clone_known = 1 AND f.clone_ref_count > 1
             GROUP BY c.clone_id",
        )?;
        let rows = stmt.query_map([scope], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?, r.get::<_, i64>(2)?))
        })?;
        for row in rows {
            let (n, alloc, refcnt) = row?;
            let n = n.max(0) as u64;
            let alloc = alloc.max(0) as u64;
            if n == 0 {
                continue;
            }
            if n > 1 {
                clone_dedupe = clone_dedupe.saturating_add((n - 1).saturating_mul(alloc));
                clone_aliases = clone_aliases.saturating_add(n - 1);
            }
            clone_shared = clone_shared.saturating_add(alloc);
            if n >= refcnt.max(0) as u64 {
                clone_reclaimable = clone_reclaimable.saturating_add(alloc);
            } else {
                estimated = true;
            }
        }
    }
    let entries_files_count = hints.entries_files;
    let attributed = naive_allocated.saturating_add(hardlink_attributed_extra) as i64;
    let allocated = naive_allocated.saturating_sub(clone_dedupe);
    let unknown = unknown_alloc_logical.saturating_add(ms_alloc);
    let shared = hardlinked_alloc
        .saturating_add(clone_shared)
        .saturating_add(ms_alloc);
    let mut reclaimable = simple_reclaimable
        .saturating_add(hardlinked_reclaimable)
        .saturating_add(clone_reclaimable);
    reclaimable = reclaimable.saturating_sub(unknown.min(reclaimable));
    if errors > 0 {
        estimated = true;
    }
    let confidence = if object_count == 0 && errors > 0 {
        "unknown"
    } else if estimated || allocated_unknown_count > 0 {
        "estimated"
    } else {
        "observed"
    };
    let mut summary = AccountingSummary::default();
    summary.logical_bytes = logical_total;
    summary.attributed_bytes = attributed.max(0) as u64;
    summary.allocated_bytes = allocated;
    summary.shared_bytes = shared;
    summary.unknown_bytes = unknown;
    summary.estimated_physical_releasable_bytes = reclaimable;
    summary.confidence = confidence.to_string();
    summary.files = object_count;
    summary.dirs = hints.dirs;
    summary.symlinks = hints.symlinks;
    summary.clone_aliases = clone_aliases;
    summary.hardlinks_deduped = entries_files_count.saturating_sub(object_count);
    Ok(summary)
}

pub fn compute_accounting_for_scope(
    conn: &Connection,
    scope: i64,
    errors: u64,
) -> Result<AccountingSummary> {
    compute_accounting_for_scope_inner(conn, scope, errors, None)
}

fn compute_accounting_for_scope_inner(
    conn: &Connection,
    scope: i64,
    errors: u64,
    hints: Option<&AccountingHints>,
) -> Result<AccountingSummary> {
    if let Some(h) = hints {
        return compute_hinted_accounting(conn, scope, errors, h);
    }
    let mut summary = AccountingSummary::default();
    let mut estimated = false;
    // Aggregate the per-object categories in one C-level pass. SQLite scans
    // the scope's objects sequentially; doing the classification in SQL avoids
    // materializing millions of rows through the Rust driver.
    let clone_shared_sql = "f.clone_known = 1 AND (f.ext_flags & 64) != 0 AND f.clone_ref_count > 1";
    let maybe_shared_sql = format!(
        "NOT ({clone_shared_sql}) AND f.clone_known = 1 AND (f.ext_flags & 1) != 0"
    );
    let sql = format!(
        "SELECT
            COUNT(*),
            COALESCE(SUM(f.logical_bytes), 0),
            COALESCE(SUM(CASE WHEN f.allocated_known = 0 THEN f.logical_bytes ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN f.allocated_known = 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN f.allocated_known = 1 THEN f.allocated_bytes ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN f.allocated_known = 1 AND {maybe} THEN f.allocated_bytes ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN f.allocated_known = 1 AND {maybe} THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN f.allocated_known = 1 AND NOT ({clone_shared}) AND NOT ({maybe})
                              AND f.nlink_known = 0 THEN f.allocated_bytes ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN f.allocated_known = 1 AND NOT ({clone_shared}) AND NOT ({maybe})
                              AND f.nlink_known = 0 THEN 1 ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN f.allocated_known = 1 AND NOT ({clone_shared}) AND NOT ({maybe})
                              AND f.nlink_known = 1 AND f.nlink <= 1 THEN f.allocated_bytes ELSE 0 END), 0),
            COALESCE(SUM(CASE WHEN f.allocated_known = 1 AND NOT ({clone_shared}) AND NOT ({maybe})
                              AND f.nlink_known = 1 AND f.nlink > 1 THEN f.allocated_bytes ELSE 0 END), 0)
         FROM index_file_objects f NOT INDEXED
         WHERE f.scope_id = ?1 AND f.kind = 0",
        clone_shared = clone_shared_sql,
        maybe = maybe_shared_sql
    );
    let (
        object_count,
        logical_total,
        unknown_alloc_logical,
        allocated_unknown_count,
        naive_allocated,
        partial_shared_alloc,
        maybe_shared_count,
        unknown_nlink_alloc,
        unknown_nlink_count,
        simple_reclaimable,
        hardlinked_alloc,
    ): (i64, i64, i64, i64, i64, i64, i64, i64, i64, i64, i64) = conn.query_row(
        &sql,
        [scope],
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
                r.get(10)?,
            ))
        },
    )?;
    let object_count = object_count.max(0) as u64;
    let logical_total = logical_total.max(0) as u64;
    let unknown_alloc_logical = unknown_alloc_logical.max(0) as u64;
    let allocated_unknown_count = allocated_unknown_count.max(0) as u64;
    let naive_allocated = naive_allocated.max(0) as u64;
    let partial_shared_alloc = partial_shared_alloc.max(0) as u64;
    let unknown_nlink_count = unknown_nlink_count.max(0) as u64;
    let _ = unknown_nlink_alloc;
    let simple_reclaimable = simple_reclaimable.max(0) as u64;
    let hardlinked_alloc = hardlinked_alloc.max(0) as u64;
    if allocated_unknown_count > 0 || maybe_shared_count > 0 || unknown_nlink_count > 0 {
        estimated = true;
    }

    // Hardlink objects: reclaimable only when all links are inside this scope.
    let mut hardlinked_reclaimable: u64 = 0;
    let mut hardlink_attributed_extra: u64 = 0;
    let mut dirs: u64;
    let mut symlinks: u64;
    let mut entries_files_count: u64;
    if let Some(h) = hints {
        dirs = h.dirs;
        symlinks = h.symlinks;
        entries_files_count = h.entries_files;
        for hint in h.hardlinks.values() {
            if !hint.allocated_known || !hint.nlink_known || hint.nlink <= 1 {
                continue;
            }
            let clone_shared = hint.clone_known
                && (hint.ext_flags & 0x40) != 0
                && hint.clone_ref_count > 1;
            if clone_shared {
                continue;
            }
            let maybe_shared = hint.clone_known && (hint.ext_flags & 0x1) != 0;
            if maybe_shared {
                continue;
            }
            let occ = hint.occurrences;
            if occ > 1 {
                hardlink_attributed_extra = hardlink_attributed_extra
                    .saturating_add((occ - 1).saturating_mul(hint.alloc));
            }
            if occ >= hint.nlink {
                hardlinked_reclaimable = hardlinked_reclaimable.saturating_add(hint.alloc);
            }
        }
    } else {
        let hardlink_filter = format!(
            "f.scope_id = ?1 AND f.kind = 0 AND f.allocated_known = 1
             AND NOT ({clone_shared}) AND NOT ({maybe})
             AND f.nlink_known = 1 AND f.nlink > 1",
            clone_shared = clone_shared_sql,
            maybe = maybe_shared_sql
        );
        let mut hardlinked_objects: HashMap<i64, (u64, u64)> = HashMap::new();
        {
            let q = format!(
                "SELECT f.id, f.nlink, f.allocated_bytes FROM index_file_objects f NOT INDEXED WHERE {hardlink_filter}"
            );
            let mut stmt = conn.prepare_cached(&q)?;
            let rows = stmt.query_map([scope], |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, i64>(1)?,
                    r.get::<_, i64>(2)?,
                ))
            })?;
            for row in rows {
                let (id, nlink, alloc) = row?;
                hardlinked_objects.insert(id, (nlink.max(0) as u64, alloc.max(0) as u64));
            }
        }

        // One sequential pass over directory entries counts entry kinds and
        // in-scope occurrences for the (typically few) hard-linked objects.
        dirs = 0;
        symlinks = 0;
        entries_files_count = 0;
        let mut occurrences: HashMap<i64, u64> = HashMap::new();
        let mut stmt = conn.prepare_cached(
            "SELECT kind, file_object_id FROM index_directory_entries WHERE scope_id = ?1",
        )?;
        let rows = stmt.query_map([scope], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, Option<i64>>(1)?))
        })?;
        for row in rows {
            let (kind, object_id) = row?;
            match kind {
                0 => entries_files_count = entries_files_count.saturating_add(1),
                1 => dirs = dirs.saturating_add(1),
                2 => symlinks = symlinks.saturating_add(1),
                _ => {}
            }
            if let Some(id) = object_id {
                if !hardlinked_objects.is_empty() && hardlinked_objects.contains_key(&id) {
                    *occurrences.entry(id).or_insert(0) += 1;
                }
            }
        }
        for (id, (nlink, alloc)) in &hardlinked_objects {
            let occ = occurrences.get(id).copied().unwrap_or(0);
            if occ > 1 {
                hardlink_attributed_extra = hardlink_attributed_extra
                    .saturating_add((occ - 1).saturating_mul(*alloc));
            }
            if occ >= *nlink {
                hardlinked_reclaimable = hardlinked_reclaimable.saturating_add(*alloc);
            }
        }
    }
    // APFS full clone groups: physical allocation once per clone_id. The
    // sparse clone side table is the outer loop so non-clone objects are never
    // scanned; CROSS JOIN pins that join order (SQLite otherwise prefers the
    // larger file_objects table as the outer loop for a multi-second regression).
    let mut clone_dedupe: u64 = 0;
    let mut clone_shared: u64 = 0;
    let mut clone_reclaimable: u64 = 0;
    let mut clone_aliases: u64 = 0;
    {
        let mut stmt = conn.prepare_cached(
            "SELECT COUNT(*), MIN(f.allocated_bytes), MAX(f.clone_ref_count)
             FROM index_file_clone c
             CROSS JOIN index_file_objects f
               ON f.scope_id = c.scope_id AND f.id = c.file_object_id
             WHERE c.scope_id = ?1 AND (f.ext_flags & 64) != 0
               AND f.kind = 0 AND f.allocated_known = 1
               AND f.clone_known = 1 AND f.clone_ref_count > 1
             GROUP BY c.clone_id",
        )?;
        let rows = stmt.query_map([scope], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        for row in rows {
            let (n, alloc, refcnt) = row?;
            let n = n.max(0) as u64;
            let alloc = alloc.max(0) as u64;
            if n == 0 {
                continue;
            }
            if n > 1 {
                clone_dedupe = clone_dedupe.saturating_add((n - 1).saturating_mul(alloc));
                clone_aliases = clone_aliases.saturating_add(n - 1);
            }
            clone_shared = clone_shared.saturating_add(alloc);
            if n >= refcnt.max(0) as u64 {
                clone_reclaimable = clone_reclaimable.saturating_add(alloc);
            } else {
                estimated = true;
            }
        }
    }
    // Entry-level attributed bytes: unique file objects (naive_allocated) plus
    // duplicate directory entries of hardlinked objects.
    let attributed = naive_allocated.saturating_add(hardlink_attributed_extra) as i64;
    let allocated = naive_allocated.saturating_sub(clone_dedupe);
    let unknown = unknown_alloc_logical.saturating_add(partial_shared_alloc);
    let shared = hardlinked_alloc
        .saturating_add(clone_shared)
        .saturating_add(partial_shared_alloc);
    let mut reclaimable = simple_reclaimable
        .saturating_add(hardlinked_reclaimable)
        .saturating_add(clone_reclaimable);
    reclaimable = reclaimable.saturating_sub(unknown.min(reclaimable));
    if errors > 0 {
        estimated = true;
    }
    let confidence = if object_count == 0 && errors > 0 {
        "unknown"
    } else if estimated || allocated_unknown_count > 0 {
        "estimated"
    } else {
        "observed"
    };
    summary.logical_bytes = logical_total;
    summary.attributed_bytes = attributed.max(0) as u64;
    summary.allocated_bytes = allocated;
    summary.shared_bytes = shared;
    summary.unknown_bytes = unknown;
    summary.estimated_physical_releasable_bytes = reclaimable;
    summary.confidence = confidence.to_string();
    summary.files = object_count;
    summary.dirs = dirs;
    summary.symlinks = symlinks;
    summary.hardlinks_deduped = 0;
    summary.clone_aliases = clone_aliases;
    // Hard link dedupe count: file entries beyond unique file objects.
    summary.hardlinks_deduped = entries_files_count.saturating_sub(object_count);
    Ok(summary)
}

/// Remove all rows belonging to a retired scope fingerprint. Used when the
/// scope settings change (new fingerprint for the same root).
pub fn delete_scope_data(conn: &Connection, scope: &str) -> Result<()> {
    let storage_key: Option<String> = conn
        .query_row(
            "SELECT storage_key FROM index_scopes WHERE scope_fingerprint = ?1",
            [scope],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .filter(|k| !k.is_empty());
    let tx = conn.unchecked_transaction()?;
    let mut keys: Vec<String> = vec![scope.to_string()];
    if let Some(k) = storage_key {
        if k != scope {
            keys.push(k);
        }
    }
    for key in &keys {
        if let Some(id) = crate::schema::scope_id_for_key(&tx, key)? {
            delete_scope_rows_by_id(&tx, id)?;
            tx.execute(
                "DELETE FROM index_projects WHERE root_dir_id IN (SELECT id FROM index_directories WHERE scope_id = ?1)",
                [id],
            )?;
        }
        tx.execute(
            "DELETE FROM index_accounting WHERE scope_fingerprint = ?1",
            [key],
        )?;
    }
    tx.execute(
        "DELETE FROM index_scopes WHERE scope_fingerprint = ?1",
        [scope],
    )?;
    tx.execute(
        "DELETE FROM index_generations WHERE scope_fingerprint = ?1",
        [scope],
    )?;
    tx.execute(
        "DELETE FROM index_change_cursors WHERE root_key = ?1",
        [scope],
    )?;
    tx.execute(
        "DELETE FROM index_dirty_directories WHERE root_key = ?1",
        [scope],
    )?;
    tx.commit()?;
    Ok(())
}
