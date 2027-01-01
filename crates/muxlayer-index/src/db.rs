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
    let text = err.to_string().to_ascii_lowercase();
    text.contains("malformed")
        || text.contains("not a database")
        || text.contains("corrupt")
        || text.contains("no such table")
        || text.contains("no such column")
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
