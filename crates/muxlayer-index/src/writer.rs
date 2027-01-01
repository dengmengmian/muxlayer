//! Full-scan index writer with transactional generation commit.

use std::collections::HashMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use muxlayer_cleanup::accounting::AccountingSummary;
use muxlayer_cleanup::inventory::{DirScanEntry, EntryKind};

use crate::db::IndexDb;
use crate::names::{encode_name, encode_path};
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

#[derive(Debug, Clone, Copy, Default)]
struct DirMeta {
    identity_known: bool,
    ino_hi: u64,
    ino_lo: u64,
    mtime_ns: Option<i64>,
    ctime_ns: Option<i64>,
    flags: u32,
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
}

const CHUNK_ENTRIES: u64 = 100_000;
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

fn delete_scope_rows_batch(conn: &Connection, table: &str, scope: &str) -> Result<usize> {
    let sql = format!(
        "DELETE FROM {table} WHERE rowid IN (SELECT rowid FROM {table} WHERE scope_fingerprint = ?1 LIMIT {DELETE_CHUNK})"
    );
    let mut stmt = conn.prepare(&sql)?;
    Ok(stmt.execute([scope])?)
}

/// Delete every row belonging to a storage key in bounded autocommit chunks so
/// a crash or cancel never leaves a giant rollback journal.
pub(crate) fn delete_scope_rows_chunked(conn: &Connection, scope: &str) -> Result<()> {
    let mut stmt = conn.prepare(
        "DELETE FROM index_projects WHERE root_dir_id IN (SELECT id FROM index_directories WHERE scope_fingerprint = ?1)",
    )?;
    stmt.execute([scope])?;
    for table in [
        "index_directory_entries",
        "index_directory_aggregates",
        "index_file_objects",
        "index_directories",
        "index_accounting",
    ] {
        loop {
            let n = delete_scope_rows_batch(conn, table, scope)?;
            if n < DELETE_CHUNK {
                break;
            }
        }
    }
    Ok(())
}

fn cleanup_staging_keys(conn: &Connection, public_scope: &str) -> Result<()> {
    let prefix = format!("{public_scope}#stg-");
    let upper = format!("{public_scope}#stg.");
    let mut keys: Vec<String> = Vec::new();
    for table in ["index_directories", "index_file_objects"] {
        let sql = format!(
            "SELECT DISTINCT scope_fingerprint FROM {table} WHERE scope_fingerprint >= ?1 AND scope_fingerprint < ?2"
        );
        let mut stmt = conn.prepare(&sql)?;
        let rows = stmt.query_map(params![&prefix, &upper], |r| r.get::<_, String>(0))?;
        for row in rows {
            let k = row?;
            if !keys.contains(&k) {
                keys.push(k);
            }
        }
    }
    for key in keys {
        delete_scope_rows_chunked(conn, &key)?;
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
        cleanup_staging_keys(conn, &public_scope)?;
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
            "INSERT INTO index_directories(scope_fingerprint, volume_id, parent_id, depth, name,
                identity_known, identity_hi, identity_lo, mtime_ns, ctime_ns, flags, generation)
             VALUES (?1, ?2, 0, 0, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                &data_scope,
                &volume_id,
                root_name,
                root_meta.identity_known as i64,
                root_meta.ino_hi as i64,
                root_meta.ino_lo as i64,
                root_meta.mtime_ns,
                root_meta.ctime_ns,
                root_meta.flags,
                generation
            ],
        )?;
        let root_dir_id = conn.last_insert_rowid();
        conn.execute(
            "INSERT INTO index_directory_aggregates(scope_fingerprint, dir_id, generation, depth)
             VALUES (?1, ?2, ?3, 0)",
            params![&data_scope, root_dir_id, generation],
        )?;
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
            self.conn.execute_batch("COMMIT;")?;
            self.tx_open = false;
            self.chunk_entries = 0;
        }
        Ok(())
    }

    fn rollback_open_tx(&mut self) {
        if self.tx_open {
            let _ = self.conn.execute_batch("ROLLBACK;");
            self.tx_open = false;
        }
    }

    fn query_dir_id(&self, parent_id: i64, name: &[u8]) -> Result<Option<i64>> {
        let mut stmt = self.conn.prepare_cached(
            "SELECT id FROM index_directories WHERE scope_fingerprint = ?1 AND parent_id = ?2 AND name = ?3",
        )?;
        Ok(stmt
            .query_row(params![self.data_scope, parent_id, name], |r| r.get(0))
            .optional()?)
    }

    fn find_dir_by_identity(&self, entry: &DirScanEntry) -> Result<Option<i64>> {
        if !entry.identity_known {
            return Ok(None);
        }
        let mut stmt = self.conn.prepare_cached(
            "SELECT id FROM index_directories WHERE scope_fingerprint = ?1 AND identity_hi = ?2 AND identity_lo = ?3 AND identity_known = 1",
        )?;
        Ok(stmt
            .query_row(
                params![self.data_scope, entry.ino_hi as i64, entry.ino as i64],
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
                    "SELECT id FROM index_directories WHERE scope_fingerprint = ?1 AND identity_known = 1 AND identity_hi = ?2 AND identity_lo = ?3",
                )?
                .query_row(
                    params![self.data_scope, meta.ino_hi as i64, meta.ino_lo as i64],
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
            "INSERT INTO index_directories(scope_fingerprint, volume_id, parent_id, depth, name,
                identity_known, identity_hi, identity_lo, mtime_ns, ctime_ns, flags, generation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                self.data_scope,
                self.volume_id,
                parent_id,
                depth + 1,
                name_bytes,
                meta.identity_known as i64,
                meta.ino_hi as i64,
                meta.ino_lo as i64,
                meta.mtime_ns,
                meta.ctime_ns,
                meta.flags,
                self.generation
            ],
        )?;
        let id = self.conn.last_insert_rowid();
        self.conn.execute(
            "INSERT OR IGNORE INTO index_directory_aggregates(scope_fingerprint, dir_id, generation, depth)
             VALUES (?1, ?2, ?3, ?4)",
            params![self.data_scope, id, self.generation, depth + 1],
        )?;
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

    fn upsert_file_object(&mut self, entry: &DirScanEntry) -> Result<i64> {
        let kind = entry.kind.as_u8() as i64;
        if entry.identity_known {
            let mut stmt = self.conn.prepare_cached(
                "INSERT INTO index_file_objects(scope_fingerprint, volume_id, identity_known,
                    identity_hi, identity_lo, kind, nlink, nlink_known, logical_bytes,
                    allocated_bytes, allocated_known, mtime_ns, ctime_ns, flags, dataless,
                    clone_id, clone_known, clone_ref_count, ext_flags, generation)
                 VALUES (?1, ?2, 1, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15, ?16, ?17, ?18, ?19)
                 ON CONFLICT(scope_fingerprint, identity_known, identity_hi, identity_lo) WHERE identity_known = 1
                 DO UPDATE SET
                    kind = excluded.kind,
                    nlink = excluded.nlink,
                    nlink_known = excluded.nlink_known,
                    logical_bytes = excluded.logical_bytes,
                    allocated_bytes = excluded.allocated_bytes,
                    allocated_known = excluded.allocated_known,
                    mtime_ns = excluded.mtime_ns,
                    ctime_ns = excluded.ctime_ns,
                    flags = excluded.flags,
                    dataless = excluded.dataless,
                    clone_id = excluded.clone_id,
                    clone_known = excluded.clone_known,
                    clone_ref_count = excluded.clone_ref_count,
                    ext_flags = excluded.ext_flags,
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
                    self.generation
                ],
                |r| r.get(0),
            )?;
            Ok(id)
        } else {
            let mut stmt = self.conn.prepare_cached(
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
                    self.generation
                ],
                |r| r.get(0),
            )?;
            Ok(id)
        }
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
            "INSERT INTO index_directory_entries(scope_fingerprint, dir_id, name, kind, file_object_id, child_dir_id, generation)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        )?;
        stmt.execute(params![
            self.data_scope,
            dir_id,
            name,
            kind.as_u8() as i64,
            file_object_id,
            child_dir_id,
            self.generation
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
                "INSERT INTO index_directories(scope_fingerprint, volume_id, parent_id, depth, name,
                    identity_known, identity_hi, identity_lo, mtime_ns, ctime_ns, flags, generation)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
                params![
                    self.data_scope,
                    self.volume_id,
                    parent_id,
                    depth + 1,
                    name_bytes,
                    entry.identity_known as i64,
                    entry.ino_hi as i64,
                    entry.ino as i64,
                    entry.mtime_ns,
                    entry.ctime_ns,
                    entry.flags as i64,
                    self.generation
                ],
            )?;
            let id = self.conn.last_insert_rowid();
            self.conn.execute(
                "INSERT OR IGNORE INTO index_directory_aggregates(scope_fingerprint, dir_id, generation, depth)
                 VALUES (?1, ?2, ?3, ?4)",
                params![self.data_scope, id, self.generation, depth + 1],
            )?;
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
                flags = ?7,
                generation = ?8
             WHERE id = ?1",
        )?;
        stmt.execute(params![
            id,
            entry.identity_known as i64,
            entry.ino_hi as i64,
            entry.ino as i64,
            entry.mtime_ns,
            entry.ctime_ns,
            entry.flags as i64,
            self.generation
        ])?;
        Ok(())
    }

    /// Ingest one directory entry under `parent_path` (called from the
    /// streaming inventory sink; safe in any worker order).
    pub fn ingest(&mut self, parent_path: &Path, entry: &DirScanEntry) -> Result<()> {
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
                let object_id = self.upsert_file_object(entry)?;
                self.upsert_entry(
                    parent_id,
                    &name_bytes,
                    EntryKind::File,
                    Some(object_id),
                    None,
                )?;
                self.counters.files += 1;
            }
            EntryKind::Symlink => {
                // Store symlink identity/mtime as a file object (kind=2) so
                // inventory-derived tree snapshots can be verified at deletion.
                let object_id = self.upsert_file_object(entry)?;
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
        if self.chunk_entries >= CHUNK_ENTRIES {
            self.commit_chunk()?;
        }
        Ok(())
    }

    pub fn ingest_batch(&mut self, parent_path: &Path, entries: &[DirScanEntry]) -> Result<()> {
        for entry in entries {
            self.ingest(parent_path, entry)?;
        }
        Ok(())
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
                "SELECT id, parent_id, depth FROM index_directories NOT INDEXED WHERE scope_fingerprint = ?1",
            )?;
            let rows = stmt.query_map([&self.data_scope], |r| {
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
            "INSERT INTO index_directory_aggregates(scope_fingerprint, dir_id, generation,
                total_allocated, total_logical, file_count, dir_count, direct_bytes, shared_bytes,
                unknown_bytes, newest_mtime_ns, depth)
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
        )?;
        for (id, agg) in &dirs {
            stmt.execute(params![
                self.data_scope,
                id,
                self.generation,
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

    pub fn compute_accounting(&self, errors: u64) -> Result<AccountingSummary> {
        compute_accounting_for_scope(self.conn, &self.data_scope, errors)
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
pub fn compute_accounting_for_scope(
    conn: &Connection,
    scope: &str,
    errors: u64,
) -> Result<AccountingSummary> {
    let mut summary = AccountingSummary::default();
    let mut estimated = false;
    let entries_files: i64 = conn.query_row(
        "SELECT COUNT(*) FROM index_directory_entries WHERE scope_fingerprint = ?1 AND kind = 0",
        [scope],
        |r| r.get(0),
    )?;
    let _ = entries_files;
    let mut object_count: u64 = 0;
    let mut naive_allocated: u64 = 0;
    let mut logical_total: u64 = 0;
    let mut simple_reclaimable: u64 = 0;
    let mut hardlinked_alloc: u64 = 0;
    let mut partial_shared_alloc: u64 = 0;
    let mut unknown_alloc_logical: u64 = 0;
    let mut allocated_unknown_count: u64 = 0;
    let mut dirs: u64 = 0;
    let mut symlinks: u64 = 0;
    let mut entries_files_count: u64 = 0;
    {
        let mut stmt = conn.prepare_cached(
            "SELECT
                CASE WHEN allocated_known = 1 THEN allocated_bytes ELSE 0 END,
                logical_bytes,
                allocated_known,
                identity_known,
                kind,
                clone_known,
                ext_flags,
                clone_ref_count,
                nlink_known,
                nlink
             FROM index_file_objects NOT INDEXED WHERE scope_fingerprint = ?1 AND kind = 0",
        )?;
        let rows = stmt.query_map([scope], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
                r.get::<_, i64>(3)?,
                r.get::<_, i64>(4)?,
                r.get::<_, i64>(5)?,
                r.get::<_, i64>(6)?,
                r.get::<_, i64>(7)?,
                r.get::<_, i64>(8)?,
                r.get::<_, i64>(9)?,
            ))
        })?;
        for row in rows {
            let (alloc, logical, alloc_known, _ident_known, _kind, clone_known, ext_flags, refcnt, nlink_known, nlink) = row?;
            object_count += 1;
            logical_total = logical_total.saturating_add(logical.max(0) as u64);
            let alloc = alloc.max(0) as u64;
            let clone_shared = clone_known != 0 && ext_flags as u64 & 0x40 != 0 && refcnt > 1;
            if alloc_known == 0 {
                unknown_alloc_logical = unknown_alloc_logical.saturating_add(logical.max(0) as u64);
                allocated_unknown_count += 1;
                estimated = true;
                continue;
            }
            naive_allocated = naive_allocated.saturating_add(alloc);
            if clone_shared {
                // Handled by clone groups below; do not count as simple.
                continue;
            }
            let maybe_shared = clone_known != 0
                && ext_flags as u64 & 0x1 != 0
                && !(ext_flags as u64 & 0x40 != 0 && refcnt > 1);
            if maybe_shared {
                partial_shared_alloc = partial_shared_alloc.saturating_add(alloc);
                estimated = true;
            } else if nlink_known == 0 {
                // Link count unavailable: allocation is known, but sharing and
                // reclaimability cannot be proven; keep out of shared/unknown
                // byte totals and out of reclaimable, mark estimated.
                estimated = true;
            } else if nlink > 1 {
                hardlinked_alloc = hardlinked_alloc.saturating_add(alloc);
            } else {
                simple_reclaimable = simple_reclaimable.saturating_add(alloc);
            }
        }
    }
    // Hardlink objects: reclaimable only when all links are inside this scope.
    // Driven by the small partial index of hardlinked objects; each object's
    // entry count uses the entry-object index (no scan of all entries).
    let mut hardlinked_reclaimable: u64 = 0;
    let mut hardlink_attributed_extra: u64 = 0;
    {
        let mut stmt = conn.prepare_cached(
            "SELECT f.nlink, f.allocated_bytes,
                    (SELECT COUNT(*) FROM index_directory_entries e
                      WHERE e.scope_fingerprint = ?1 AND e.file_object_id = f.id)
             FROM index_file_objects f
             WHERE f.scope_fingerprint = ?1 AND f.kind = 0
               AND f.allocated_known = 1 AND f.nlink_known = 1 AND f.nlink > 1
               AND NOT (f.clone_known = 1 AND (f.ext_flags & 64) != 0 AND f.clone_ref_count > 1)",
        )?;
        let rows = stmt.query_map([scope], |r| {
            Ok((
                r.get::<_, i64>(0)?,
                r.get::<_, i64>(1)?,
                r.get::<_, i64>(2)?,
            ))
        })?;
        for row in rows {
            let (nlink, alloc, occurrences) = row?;
            let alloc = alloc.max(0) as u64;
            let occ = occurrences.max(0) as u64;
            if occ > 1 {
                hardlink_attributed_extra = hardlink_attributed_extra
                    .saturating_add((occ - 1).saturating_mul(alloc));
            }
            if occ >= nlink.max(0) as u64 {
                hardlinked_reclaimable = hardlinked_reclaimable.saturating_add(alloc);
            }
        }
    }
    // APFS full clone groups: physical allocation once per clone_id.
    let mut clone_dedupe: u64 = 0;
    let mut clone_shared: u64 = 0;
    let mut clone_reclaimable: u64 = 0;
    let mut clone_aliases: u64 = 0;
    {
        let mut stmt = conn.prepare_cached(
            "SELECT COUNT(*), MIN(allocated_bytes), MAX(clone_ref_count)
             FROM index_file_objects
             WHERE scope_fingerprint = ?1 AND kind = 0 AND allocated_known = 1 AND clone_known = 1
               AND (ext_flags & 64) != 0 AND clone_ref_count > 1
             GROUP BY volume_id, clone_id",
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
                // Includes single in-scope member whose clone sibling lives
                // outside the scope: shared + uncertain, never reclaimable.
                estimated = true;
            }
        }
    }
    // Entry-level attributed bytes: unique file objects (naive_allocated) plus
    // duplicate directory entries of hardlinked objects.
    let attributed = naive_allocated.saturating_add(hardlink_attributed_extra) as i64;
    {
        let mut stmt = conn.prepare_cached(
            "SELECT kind, COUNT(*) FROM index_directory_entries WHERE scope_fingerprint = ?1 GROUP BY kind",
        )?;
        let rows = stmt.query_map([scope], |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?;
        for row in rows {
            let (kind, count) = row?;
            match kind {
                0 => entries_files_count = count.max(0) as u64,
                1 => dirs = count.max(0) as u64,
                2 => symlinks = count.max(0) as u64,
                _ => {}
            }
        }
    }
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
    summary.estimated_reclaimable_bytes = reclaimable;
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
    let data_key: String = conn
        .query_row(
            "SELECT storage_key FROM index_scopes WHERE scope_fingerprint = ?1",
            [scope],
            |r| r.get::<_, String>(0),
        )
        .optional()?
        .filter(|k| !k.is_empty())
        .unwrap_or_else(|| scope.to_string());
    let tx = conn.unchecked_transaction()?;
    if data_key != scope {
        for table in [
            "index_projects",
            "index_directory_entries",
            "index_directory_aggregates",
            "index_file_objects",
            "index_directories",
            "index_accounting",
        ] {
            if table == "index_projects" {
                tx.execute(
                    "DELETE FROM index_projects WHERE root_dir_id IN (SELECT id FROM index_directories WHERE scope_fingerprint = ?1)",
                    [&data_key],
                )?;
            } else {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE scope_fingerprint = ?1"),
                    [&data_key],
                )?;
            }
        }
    }
    tx.execute(
        "DELETE FROM index_projects WHERE root_dir_id IN (SELECT id FROM index_directories WHERE scope_fingerprint = ?1)",
        [scope],
    )?;
    tx.execute(
        "DELETE FROM index_directory_entries WHERE scope_fingerprint = ?1",
        [scope],
    )?;
    tx.execute(
        "DELETE FROM index_directory_aggregates WHERE scope_fingerprint = ?1",
        [scope],
    )?;
    tx.execute(
        "DELETE FROM index_file_objects WHERE scope_fingerprint = ?1",
        [scope],
    )?;
    tx.execute(
        "DELETE FROM index_directories WHERE scope_fingerprint = ?1",
        [scope],
    )?;
    tx.execute(
        "DELETE FROM index_dirty_directories WHERE root_key = ?1",
        [scope],
    )?;
    tx.execute(
        "DELETE FROM index_accounting WHERE scope_fingerprint = ?1",
        [scope],
    )?;
    tx.execute(
        "DELETE FROM index_change_cursors WHERE root_key = ?1",
        [scope],
    )?;
    tx.execute(
        "DELETE FROM index_scopes WHERE scope_fingerprint = ?1",
        [scope],
    )?;
    tx.execute(
        "DELETE FROM index_generations WHERE scope_fingerprint = ?1",
        [scope],
    )?;
    tx.commit()?;
    Ok(())
}
