//! Index database handle with WAL configuration, migration and recovery.

use std::path::{Path, PathBuf};

use rusqlite::{Connection, OpenFlags};

use crate::schema::{self, IndexStats};
use crate::{IndexError, Result};

pub struct IndexDb {
    path: Option<PathBuf>,
    pub conn: Connection,
}

impl IndexDb {
    /// Open (creating if needed) the index database at `path`, configure WAL
    /// and run forward-only migrations.
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        let conn = Connection::open(path)?;
        schema::configure(&conn)?;
        schema::migrate(&conn)?;
        Ok(Self {
            path: Some(path.to_path_buf()),
            conn,
        })
    }

    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        schema::configure(&conn)?;
        schema::migrate(&conn)?;
        Ok(Self { path: None, conn })
    }

    /// Open a read-only connection suitable for UI queries while a scan is
    /// writing (WAL readers see the previous committed snapshot).
    pub fn open_reader(path: &Path) -> Result<Connection> {
        let conn = Connection::open_with_flags(
            path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )?;
        conn.busy_timeout(std::time::Duration::from_millis(5000))?;
        Ok(conn)
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn schema_version(&self) -> Result<i64> {
        schema::schema_version(&self.conn)
    }

    pub fn integrity_ok(&self) -> Result<bool> {
        schema::integrity_ok(&self.conn)
    }

    /// Startup validation. Large rebuildable indexes are checked structurally
    /// (header, schema, meta probes) so reopening after a crash does not pay a
    /// full multi-second page scan; deep corruption is surfaced lazily by the
    /// SQLite query that touches the damaged page, and `verify_healthy_deep`
    /// runs the exhaustive `PRAGMA quick_check` on demand.
    pub fn verify_healthy(&self) -> Result<bool> {
        match schema::integrity_ok(&self.conn) {
            Ok(true) => Ok(true),
            Ok(false) => Ok(false),
            Err(IndexError::Sql(e)) if is_corruption(&e) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Exhaustive integrity check (`PRAGMA quick_check` over every page).
    /// Expensive on multi-million row indexes; used by maintenance/tests.
    pub fn verify_healthy_deep(&self) -> Result<bool> {
        match schema::integrity_ok_deep(&self.conn) {
            Ok(true) => Ok(true),
            Ok(false) => Ok(false),
            Err(IndexError::Sql(e)) if is_corruption(&e) => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Clear only index tables (rebuildable cache) and re-migrate. Never
    /// touches app-owned tables such as settings, protections or history.
    pub fn reset(&mut self) -> Result<()> {
        schema::reset_index_tables(&self.conn)
    }

    pub fn stats(&self) -> Result<IndexStats> {
        schema::table_stats(&self.conn)
    }

    pub fn size_on_disk(&self) -> u64 {
        self.path
            .as_deref()
            .map(schema::database_size_on_disk)
            .unwrap_or(0)
    }
}

fn is_corruption(err: &rusqlite::Error) -> bool {
    is_corruption_text(&err.to_string())
}

/// Classify SQLite errors that mean the persisted index is structurally
/// unreadable (not busy/locked, permission denied or disk full).
pub fn is_corruption_text(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("malformed")
        || lower.contains("not a database")
        || lower.contains("corrupt")
        || lower.contains("file is encrypted")
        || lower.contains("database disk image is malformed")
}

/// Move a corrupt rebuildable index database (and WAL/SHM siblings) aside
/// for diagnostics. Returns the quarantine path prefix when files existed.
pub fn quarantine_database_files(path: &Path, label: &str) -> Result<Option<PathBuf>> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0);
    let target = PathBuf::from(format!("{}.{}-{}", path.display(), label, stamp));
    let mut moved = false;
    for suffix in ["", "-wal", "-shm"] {
        let from = PathBuf::from(format!("{}{}", path.display(), suffix));
        if from.exists() {
            let to = PathBuf::from(format!("{}{}", target.display(), suffix));
            std::fs::rename(&from, &to)
                .map_err(|e| IndexError::Io(e))?;
            moved = true;
        }
    }
    if moved {
        // Bound diagnostic copies: keep at most 3 quarantined generations.
        if let Some(parent) = path.parent() {
            let prefix = format!(
                "{}.{}-",
                path.file_name().unwrap_or_default().to_string_lossy(),
                label
            );
            let mut copies: Vec<(std::time::SystemTime, PathBuf)> = Vec::new();
            if let Ok(rd) = std::fs::read_dir(parent) {
                for entry in rd.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    if name.starts_with(&prefix) && !name.ends_with("-wal") && !name.ends_with("-shm") {
                        if let Ok(meta) = entry.metadata() {
                            copies.push((meta.modified().unwrap_or(std::time::SystemTime::UNIX_EPOCH), entry.path()));
                        }
                    }
                }
            }
            copies.sort_by_key(|(t, _)| *t);
            while copies.len() > 3 {
                let (_, old) = copies.remove(0);
                let _ = std::fs::remove_file(&old);
                let _ = std::fs::remove_file(format!("{}-wal", old.display()));
                let _ = std::fs::remove_file(format!("{}-shm", old.display()));
            }
        }
        Ok(Some(target))
    } else {
        Ok(None)
    }
}

/// Attempt to open an index, falling back to moving aside a corrupt database
/// file and creating a fresh one (contents are a rebuildable cache).
pub fn open_or_recover(path: &Path) -> Result<(IndexDb, bool)> {
    match IndexDb::open(path) {
        Ok(db) => match db.verify_healthy() {
            Ok(true) => Ok((db, false)),
            Ok(false) => {
                drop(db);
                move_aside_corrupt(path)?;
                Ok((IndexDb::open(path)?, true))
            }
            Err(_) => {
                move_aside_corrupt(path)?;
                Ok((IndexDb::open(path)?, true))
            }
        },
        Err(e) => {
            if let IndexError::Sql(ref sql) = e {
                if is_corruption(sql) {
                    move_aside_corrupt(path)?;
                    return Ok((IndexDb::open(path)?, true));
                }
            }
            Err(e)
        }
    }
}

fn move_aside_corrupt(path: &Path) -> Result<()> {
    for suffix in ["", "-wal", "-shm"] {
        let from = PathBuf::from(format!("{}{}", path.display(), suffix));
        if from.exists() {
            let to = PathBuf::from(format!("{}.corrupt{}", path.display(), suffix));
            let _ = std::fs::rename(&from, &to);
        }
    }
    Ok(())
}


#[cfg(test)]
mod corruption_classifier_tests {
    use super::is_corruption_text;

    #[test]
    fn schema_migration_errors_are_not_destructive_corruption() {
        assert!(!is_corruption_text("no such column: storage_key"));
        assert!(!is_corruption_text("no such table: index_scopes"));
        assert!(is_corruption_text("database disk image is malformed"));
        assert!(is_corruption_text("file is not a database"));
    }
}
