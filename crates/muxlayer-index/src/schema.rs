//! SQLite schema, forward-only migrations, PRAGMAs and integrity helpers.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OptionalExtension};

use crate::IndexError;

/// Current index schema version. Only forward migrations are supported;
/// opening a database created by a newer version is rejected instead of
/// silently mutating it.
pub const SCHEMA_VERSION: i64 = 3;

pub const TABLES: &[&str] = &[
    "index_meta",
    "index_volumes",
    "index_generations",
    "index_scopes",
    "index_directories",
    "index_file_objects",
    "index_directory_entries",
    "index_directory_aggregates",
    "index_change_cursors",
    "index_dirty_directories",
    "index_projects",
    "index_accounting",
];

const SCHEMA_V1: &str = r#"
CREATE TABLE IF NOT EXISTS index_meta (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
CREATE TABLE IF NOT EXISTS index_volumes (
    volume_id TEXT PRIMARY KEY,
    mount_point TEXT NOT NULL DEFAULT '',
    fs_type TEXT NOT NULL DEFAULT 'unknown',
    capabilities TEXT NOT NULL DEFAULT '',
    updated_ms INTEGER NOT NULL,
    last_generation INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS index_generations (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    scope_fingerprint TEXT NOT NULL,
    scanner_version INTEGER NOT NULL,
    rule_version INTEGER NOT NULL DEFAULT 0,
    started_ms INTEGER NOT NULL,
    completed_ms INTEGER,
    status TEXT NOT NULL,
    stats_json TEXT NOT NULL DEFAULT '{}',
    coverage_json TEXT NOT NULL DEFAULT '{}'
);
CREATE TABLE IF NOT EXISTS index_scopes (
    scope_fingerprint TEXT PRIMARY KEY,
    root_path BLOB NOT NULL,
    volume_id TEXT NOT NULL,
    journal_kind TEXT NOT NULL DEFAULT 'none',
    updated_ms INTEGER NOT NULL,
    active_generation INTEGER NOT NULL DEFAULT 0,
    root_dir_id INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE IF NOT EXISTS index_directories (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    scope_fingerprint TEXT NOT NULL,
    volume_id TEXT NOT NULL,
    parent_id INTEGER NOT NULL DEFAULT 0,
    depth INTEGER NOT NULL DEFAULT 0,
    name BLOB NOT NULL,
    identity_known INTEGER NOT NULL DEFAULT 0,
    identity_hi INTEGER NOT NULL DEFAULT 0,
    identity_lo INTEGER NOT NULL DEFAULT 0,
    mtime_ns INTEGER,
    ctime_ns INTEGER,
    flags INTEGER NOT NULL DEFAULT 0,
    generation INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_index_dir_parent_name
    ON index_directories(scope_fingerprint, parent_id, name);
CREATE UNIQUE INDEX IF NOT EXISTS idx_index_dir_identity
    ON index_directories(scope_fingerprint, identity_known, identity_hi, identity_lo)
    WHERE identity_known = 1;
CREATE INDEX IF NOT EXISTS idx_index_dir_scope ON index_directories(scope_fingerprint);
CREATE INDEX IF NOT EXISTS idx_index_dir_generation ON index_directories(generation);
CREATE INDEX IF NOT EXISTS idx_index_dir_depth ON index_directories(depth);
CREATE TABLE IF NOT EXISTS index_file_objects (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    scope_fingerprint TEXT NOT NULL,
    volume_id TEXT NOT NULL,
    identity_known INTEGER NOT NULL,
    identity_hi INTEGER NOT NULL DEFAULT 0,
    identity_lo INTEGER NOT NULL DEFAULT 0,
    kind INTEGER NOT NULL,
    nlink INTEGER NOT NULL DEFAULT 0,
    nlink_known INTEGER NOT NULL DEFAULT 0,
    logical_bytes INTEGER NOT NULL DEFAULT 0,
    allocated_bytes INTEGER NOT NULL DEFAULT 0,
    allocated_known INTEGER NOT NULL DEFAULT 0,
    mtime_ns INTEGER,
    ctime_ns INTEGER,
    flags INTEGER NOT NULL DEFAULT 0,
    dataless INTEGER NOT NULL DEFAULT 0,
    clone_id INTEGER NOT NULL DEFAULT 0,
    clone_known INTEGER NOT NULL DEFAULT 0,
    clone_ref_count INTEGER NOT NULL DEFAULT 0,
    ext_flags INTEGER NOT NULL DEFAULT 0,
    generation INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_index_file_identity
    ON index_file_objects(scope_fingerprint, identity_known, identity_hi, identity_lo)
    WHERE identity_known = 1;
CREATE INDEX IF NOT EXISTS idx_index_file_scope ON index_file_objects(scope_fingerprint);
CREATE INDEX IF NOT EXISTS idx_index_file_scope_allocated
    ON index_file_objects(scope_fingerprint, allocated_bytes DESC, id);
CREATE INDEX IF NOT EXISTS idx_index_file_scope_hardlinked
    ON index_file_objects(scope_fingerprint)
    WHERE nlink_known = 1 AND nlink > 1;
CREATE INDEX IF NOT EXISTS idx_index_file_scope_clone
    ON index_file_objects(scope_fingerprint, clone_id)
    WHERE clone_known = 1 AND (ext_flags & 64) != 0 AND clone_ref_count > 1;
CREATE INDEX IF NOT EXISTS idx_index_file_allocated
    ON index_file_objects(allocated_bytes DESC, id);
CREATE INDEX IF NOT EXISTS idx_index_file_logical
    ON index_file_objects(logical_bytes DESC, id);
CREATE INDEX IF NOT EXISTS idx_index_file_generation ON index_file_objects(generation);
CREATE TABLE IF NOT EXISTS index_directory_entries (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    scope_fingerprint TEXT NOT NULL,
    dir_id INTEGER NOT NULL,
    name BLOB NOT NULL,
    kind INTEGER NOT NULL,
    file_object_id INTEGER,
    child_dir_id INTEGER,
    generation INTEGER NOT NULL
);
CREATE UNIQUE INDEX IF NOT EXISTS idx_index_entry_dir_name
    ON index_directory_entries(dir_id, name);
CREATE INDEX IF NOT EXISTS idx_index_entry_object
    ON index_directory_entries(file_object_id);
CREATE INDEX IF NOT EXISTS idx_index_entry_child
    ON index_directory_entries(child_dir_id);
CREATE INDEX IF NOT EXISTS idx_index_entry_kind ON index_directory_entries(kind);
CREATE INDEX IF NOT EXISTS idx_index_entry_scope_kind
    ON index_directory_entries(scope_fingerprint, kind);
CREATE TABLE IF NOT EXISTS index_directory_aggregates (
    scope_fingerprint TEXT NOT NULL,
    dir_id INTEGER NOT NULL,
    generation INTEGER NOT NULL,
    total_allocated INTEGER NOT NULL DEFAULT 0,
    total_logical INTEGER NOT NULL DEFAULT 0,
    file_count INTEGER NOT NULL DEFAULT 0,
    dir_count INTEGER NOT NULL DEFAULT 0,
    direct_bytes INTEGER NOT NULL DEFAULT 0,
    shared_bytes INTEGER NOT NULL DEFAULT 0,
    unknown_bytes INTEGER NOT NULL DEFAULT 0,
    newest_mtime_ns INTEGER,
    depth INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (scope_fingerprint, dir_id)
);
CREATE INDEX IF NOT EXISTS idx_index_agg_total
    ON index_directory_aggregates(total_allocated DESC, dir_id);
CREATE INDEX IF NOT EXISTS idx_index_agg_scope_total
    ON index_directory_aggregates(scope_fingerprint, total_allocated DESC, dir_id);
CREATE TABLE IF NOT EXISTS index_change_cursors (
    volume_id TEXT NOT NULL,
    root_key TEXT NOT NULL,
    journal_kind TEXT NOT NULL DEFAULT 'none',
    journal_id TEXT NOT NULL DEFAULT '',
    cursor INTEGER NOT NULL,
    cursor_valid_from INTEGER NOT NULL DEFAULT 0,
    updated_ms INTEGER NOT NULL,
    PRIMARY KEY (volume_id, root_key)
);
CREATE TABLE IF NOT EXISTS index_dirty_directories (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    volume_id TEXT NOT NULL,
    root_key TEXT NOT NULL,
    path BLOB NOT NULL,
    reason TEXT NOT NULL,
    generation_first_seen INTEGER NOT NULL,
    UNIQUE (volume_id, root_key, path)
);
CREATE TABLE IF NOT EXISTS index_projects (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    root_dir_id INTEGER NOT NULL DEFAULT 0,
    path BLOB NOT NULL,
    kind TEXT NOT NULL DEFAULT '',
    metadata_json TEXT NOT NULL DEFAULT '{}',
    generation INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_index_projects_root ON index_projects(root_dir_id);
CREATE TABLE IF NOT EXISTS index_accounting (
    volume_id TEXT NOT NULL,
    scope_fingerprint TEXT NOT NULL,
    generation INTEGER NOT NULL,
    summary_json TEXT NOT NULL,
    PRIMARY KEY (volume_id, scope_fingerprint, generation)
);
"#;

/// Non-unique secondary indexes that are not needed while a full build is
/// streaming rows (the builder looks up only by the unique keys). They are
/// dropped inside the build transaction and recreated once, in bulk, before
/// the generation is committed. Unique indexes stay in place because they
/// back the upsert/conflict targets.
///
/// Schema v2 also retired nine unused/redundant secondary indexes (covered by
/// a leftmost scope prefix or never referenced by a query) to cut index size
/// and write amplification.
pub const DEFERRED_INDEXES: &[(&str, &str)] = &[
    (
        "idx_index_file_scope_allocated",
        "CREATE INDEX IF NOT EXISTS idx_index_file_scope_allocated ON index_file_objects(scope_fingerprint, allocated_bytes DESC, id)",
    ),
    (
        "idx_index_file_scope_hardlinked",
        "CREATE INDEX IF NOT EXISTS idx_index_file_scope_hardlinked ON index_file_objects(scope_fingerprint) WHERE nlink_known = 1 AND nlink > 1",
    ),
    (
        "idx_index_file_scope_clone",
        "CREATE INDEX IF NOT EXISTS idx_index_file_scope_clone ON index_file_objects(scope_fingerprint, clone_id) WHERE clone_known = 1 AND (ext_flags & 64) != 0 AND clone_ref_count > 1",
    ),
    (
        "idx_index_entry_object",
        "CREATE INDEX IF NOT EXISTS idx_index_entry_object ON index_directory_entries(file_object_id)",
    ),
    (
        "idx_index_entry_child",
        "CREATE INDEX IF NOT EXISTS idx_index_entry_child ON index_directory_entries(child_dir_id)",
    ),
    (
        "idx_index_agg_scope_total",
        "CREATE INDEX IF NOT EXISTS idx_index_agg_scope_total ON index_directory_aggregates(scope_fingerprint, total_allocated DESC, dir_id)",
    ),
];

/// Schema v2: drop redundant/unused secondary indexes from v1 databases.
/// `idx_index_file_scope` and `idx_index_dir_scope` are covered by the
/// leftmost scope prefix of the scope_allocated / (scope,parent,name) indexes;
/// the remaining ones had no query referencing them.
const SCHEMA_V2_MIGRATION: &str = r#"
DROP INDEX IF EXISTS idx_index_dir_scope;
DROP INDEX IF EXISTS idx_index_dir_generation;
DROP INDEX IF EXISTS idx_index_dir_depth;
DROP INDEX IF EXISTS idx_index_file_scope;
DROP INDEX IF EXISTS idx_index_file_logical;
DROP INDEX IF EXISTS idx_index_file_allocated;
DROP INDEX IF EXISTS idx_index_file_generation;
DROP INDEX IF EXISTS idx_index_entry_kind;
DROP INDEX IF EXISTS idx_index_agg_total;
DROP INDEX IF EXISTS idx_index_entry_scope_kind;
"#;

pub const RETIRED_INDEXES: &[&str] = &[
    "idx_index_dir_scope",
    "idx_index_dir_generation",
    "idx_index_dir_depth",
    "idx_index_file_scope",
    "idx_index_file_logical",
    "idx_index_file_allocated",
    "idx_index_file_generation",
    "idx_index_entry_kind",
    "idx_index_agg_total",
    "idx_index_entry_scope_kind",
];

pub fn drop_deferred_indexes(conn: &Connection) -> Result<(), IndexError> {
    for (name, _) in DEFERRED_INDEXES {
        conn.execute_batch(&format!("DROP INDEX IF EXISTS {name};"))?;
    }
    Ok(())
}

pub fn create_deferred_indexes(conn: &Connection) -> Result<(), IndexError> {
    for (_, sql) in DEFERRED_INDEXES {
        conn.execute_batch(sql)?;
    }
    Ok(())
}

/// Create any deferred index missing from the catalog. Called on open so a
/// crash during a bulk build (which drops them inside its transaction/setup)
/// can never leave the database without its query indexes.
pub fn ensure_deferred_indexes(conn: &Connection) -> Result<(), IndexError> {
    let mut missing: Vec<&str> = Vec::new();
    for (name, sql) in DEFERRED_INDEXES {
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='index' AND name = ?1",
                [name],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            missing.push(sql);
        }
    }
    for sql in missing {
        conn.execute_batch(sql)?;
    }
    Ok(())
}

pub fn configure(conn: &Connection) -> Result<(), IndexError> {
    conn.busy_timeout(Duration::from_millis(5000))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "synchronous", "NORMAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    conn.pragma_update(None, "temp_store", "MEMORY")?;
    // Modest page cache for bulk builds/queries (keeps RSS bounded).
    conn.pragma_update(None, "cache_size", -8192i64)?;
    Ok(())
}

pub fn schema_version(conn: &Connection) -> Result<i64, IndexError> {
    let v: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    Ok(v)
}

/// Apply forward-only migrations. Existing unrelated tables (settings,
/// protection rules, history, quarantine owned by the app database) are never
/// touched.
pub fn migrate(conn: &Connection) -> Result<i64, IndexError> {
    let mut version = schema_version(conn)?;
    if version > SCHEMA_VERSION {
        return Err(IndexError::Invalid(format!(
            "索引数据库版本 {version} 高于当前支持版本 {SCHEMA_VERSION}"
        )));
    }
    if version < 0 {
        return Err(IndexError::Invalid(format!("无效索引版本 {version}")));
    }
    if version < 1 {
        conn.execute_batch(SCHEMA_V1)?;
        version = 1;
    }
    if version < 2 {
        conn.execute_batch(SCHEMA_V2_MIGRATION)?;
        version = 2;
    }
    if version < 3 {
        // Schema v3: storage_key decouples the live row key from the public
        // scope fingerprint so a full rebuild can stream rows under a staging
        // key and publish by a single-row switch.
        let has_col: bool = {
            let mut stmt = conn.prepare("PRAGMA table_info(index_scopes)")?;
            let cols = stmt.query_map([], |r| r.get::<_, String>(1))?;
            let mut found = false;
            for c in cols {
                if c? == "storage_key" {
                    found = true;
                }
            }
            found
        };
        if !has_col {
            conn.execute_batch(
                "ALTER TABLE index_scopes ADD COLUMN storage_key TEXT NOT NULL DEFAULT '';",
            )?;
        }
        version = 3;
    }
    conn.pragma_update(None, "user_version", version)?;
    if version >= 3 {
        ensure_deferred_indexes(conn)?;
    }
    conn.execute(
        "INSERT INTO index_meta(key, value) VALUES('schema_version', ?1)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        [version.to_string()],
    )?;
    Ok(version)
}

/// Startup structural check: header/schema readable and core metadata tables
/// queryable. Constant time with respect to row count so crash recovery is not
/// dominated by scanning a multi-GB cache database.
pub fn integrity_ok(conn: &Connection) -> Result<bool, IndexError> {
    let version = schema_version(conn)?;
    if version <= 0 {
        return Ok(true);
    }
    if version > SCHEMA_VERSION {
        return Ok(false);
    }
    // Every required index table must exist.
    for table in TABLES {
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name = ?1",
                [table],
                |r| r.get(0),
            )
            .optional()?;
        if exists.is_none() {
            return Ok(false);
        }
    }
    // Probe the columns the query/write paths depend on (cheap, O(1)).
    let probes = [
        "SELECT scope_fingerprint, storage_key, active_generation, root_dir_id, root_path FROM index_scopes LIMIT 1",
        "SELECT id, scope_fingerprint, status, stats_json, coverage_json FROM index_generations LIMIT 1",
        "SELECT id, scope_fingerprint, parent_id, name, identity_known, identity_hi, identity_lo FROM index_directories LIMIT 1",
        "SELECT id, scope_fingerprint, identity_known, identity_hi, identity_lo, allocated_known, nlink_known, clone_known FROM index_file_objects LIMIT 1",
        "SELECT id, scope_fingerprint, dir_id, name, kind, file_object_id, child_dir_id FROM index_directory_entries LIMIT 1",
        "SELECT scope_fingerprint, dir_id, total_allocated, file_count FROM index_directory_aggregates LIMIT 1",
        "SELECT scope_fingerprint, generation, summary_json FROM index_accounting LIMIT 1",
    ];
    for sql in probes {
        match conn.query_row(sql, [], |_| Ok(())) {
            Ok(()) | Err(rusqlite::Error::QueryReturnedNoRows) => {}
            Err(rusqlite::Error::InvalidColumnType(..))
            | Err(rusqlite::Error::InvalidColumnName(_)) => return Ok(false),
            Err(e) => {
                let text = e.to_string().to_ascii_lowercase();
                if text.contains("no such")
                    || text.contains("malformed")
                    || text.contains("corrupt")
                    || text.contains("not a database")
                {
                    return Ok(false);
                }
                return Err(e.into());
            }
        }
    }
    Ok(true)
}

/// Exhaustive `PRAGMA quick_check` over every page.
pub fn integrity_ok_deep(conn: &Connection) -> Result<bool, IndexError> {
    let result: String = conn.query_row("PRAGMA quick_check", [], |r| r.get(0))?;
    Ok(result.eq_ignore_ascii_case("ok"))
}

/// Drop and recreate only the index tables. Never touches other app tables.
/// Used for explicit "rebuild index" and corruption recovery.
pub fn reset_index_tables(conn: &Connection) -> Result<(), IndexError> {
    conn.execute_batch("PRAGMA foreign_keys = OFF;")?;
    for table in TABLES.iter().rev() {
        conn.execute_batch(&format!("DROP TABLE IF EXISTS {table};"))?;
    }
    conn.execute_batch("PRAGMA user_version = 0;")?;
    migrate(conn)?;
    Ok(())
}

/// Check whether an existing app database contains index tables and report
/// the stored schema version without migrating.
pub fn peek_version(conn: &Connection) -> Result<Option<i64>, IndexError> {
    let has_meta: Option<String> = conn
        .query_row(
            "SELECT name FROM sqlite_master WHERE type='table' AND name='index_meta'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    if has_meta.is_none() {
        return Ok(None);
    }
    let v: Option<String> = conn
        .query_row(
            "SELECT value FROM index_meta WHERE key='schema_version'",
            [],
            |r| r.get(0),
        )
        .optional()?;
    Ok(v.and_then(|s| s.parse::<i64>().ok()))
}

/// Storage statistics for the index tables (used in status/UI and tests).
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct IndexStats {
    pub directories: u64,
    pub files: u64,
    pub directory_entries: u64,
    pub generations: u64,
    pub pending_dirty_dirs: u64,
}

pub fn table_stats(conn: &Connection) -> Result<IndexStats, IndexError> {
    let count = |table: &str| -> Result<u64, IndexError> {
        let c: i64 = conn.query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))?;
        Ok(c.max(0) as u64)
    };
    Ok(IndexStats {
        directories: count("index_directories")?,
        files: count("index_file_objects")?,
        directory_entries: count("index_directory_entries")?,
        generations: count("index_generations")?,
        pending_dirty_dirs: count("index_dirty_directories")?,
    })
}

/// File size in bytes for `path` (including WAL/SHM sidecars when present).
pub fn database_size_on_disk(path: &Path) -> u64 {
    let base = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    let wal = std::fs::metadata(format!("{}-wal", path.display()))
        .map(|m| m.len())
        .unwrap_or(0);
    let shm = std::fs::metadata(format!("{}-shm", path.display()))
        .map(|m| m.len())
        .unwrap_or(0);
    base.saturating_add(wal).saturating_add(shm)
}
