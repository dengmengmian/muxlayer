use std::path::{Path, PathBuf};
use std::sync::Mutex;

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use uuid::Uuid;

use super::crypto::ClipboardCipher;
use super::types::{EntryKind, HistoryCard, HistoryPage, StorageStats};
use crate::errors::AppError;

const SCHEMA_VERSION: u32 = 1;
const MAX_TEXT_BYTES: usize = 512 * 1024;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

pub struct StoredPayload {
    pub kind: EntryKind,
    pub plain: Vec<u8>,
    pub source_app: Option<String>,
}

pub struct ClipboardStore {
    conn: Mutex<Connection>,
    cipher: ClipboardCipher,
    dir: PathBuf,
}

impl ClipboardStore {
    pub fn open(dir: &Path, cipher: ClipboardCipher) -> Result<Self, AppError> {
        std::fs::create_dir_all(dir)
            .map_err(|e| AppError::new("clipboard_store", format!("mkdir: {e}")))?;
        let db_path = dir.join("history.sqlite3");
        let conn = Connection::open(&db_path)
            .map_err(|e| AppError::new("clipboard_store", format!("open db: {e}")))?;
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(db_err)?;
        conn.pragma_update(None, "busy_timeout", 2000)
            .map_err(db_err)?;
        let store = Self {
            conn: Mutex::new(conn),
            cipher,
            dir: dir.to_path_buf(),
        };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(lock_err)?;
        conn.execute_batch(
            r#"
            CREATE TABLE IF NOT EXISTS meta (
              key TEXT PRIMARY KEY NOT NULL,
              value TEXT NOT NULL
            );
            CREATE TABLE IF NOT EXISTS entries (
              id TEXT PRIMARY KEY NOT NULL,
              revision INTEGER NOT NULL DEFAULT 1,
              kind TEXT NOT NULL,
              created_at TEXT NOT NULL,
              copied_at TEXT NOT NULL,
              used_at TEXT,
              sort_key INTEGER NOT NULL,
              favorite INTEGER NOT NULL DEFAULT 0,
              size_bytes INTEGER NOT NULL,
              fingerprint TEXT NOT NULL,
              source_app TEXT,
              preview BLOB NOT NULL,
              payload BLOB NOT NULL
            );
            CREATE INDEX IF NOT EXISTS idx_entries_sort ON entries(sort_key DESC, id DESC);
            CREATE INDEX IF NOT EXISTS idx_entries_fp ON entries(fingerprint, copied_at DESC);
            CREATE TABLE IF NOT EXISTS groups (
              id TEXT PRIMARY KEY NOT NULL,
              name TEXT NOT NULL,
              rank INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS group_members (
              group_id TEXT NOT NULL,
              entry_id TEXT NOT NULL,
              rank INTEGER NOT NULL,
              PRIMARY KEY (group_id, entry_id),
              FOREIGN KEY (group_id) REFERENCES groups(id) ON DELETE CASCADE,
              FOREIGN KEY (entry_id) REFERENCES entries(id) ON DELETE CASCADE
            );
            "#,
        )
        .map_err(db_err)?;
        let version: Option<String> = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'schema_version'",
                [],
                |r| r.get(0),
            )
            .optional()
            .map_err(db_err)?;
        if version.is_none() {
            conn.execute(
                "INSERT INTO meta(key,value) VALUES ('schema_version', ?1), ('history_revision', '1')",
                params![SCHEMA_VERSION.to_string()],
            )
            .map_err(db_err)?;
        }
        Ok(())
    }

    pub fn history_revision(&self) -> Result<String, AppError> {
        let conn = self.conn.lock().map_err(lock_err)?;
        conn.query_row(
            "SELECT value FROM meta WHERE key = 'history_revision'",
            [],
            |r| r.get(0),
        )
        .map_err(db_err)
    }

    fn bump_revision(conn: &Connection) -> Result<(), AppError> {
        conn.execute(
            "UPDATE meta SET value = CAST(CAST(value AS INTEGER) + 1 AS TEXT) WHERE key = 'history_revision'",
            [],
        )
        .map_err(db_err)?;
        Ok(())
    }

    pub fn insert_capture(
        &self,
        payload: StoredPayload,
        dedupe: bool,
        max_entries: u32,
    ) -> Result<Option<String>, AppError> {
        if payload.plain.len() > MAX_TEXT_BYTES {
            return Err(AppError::new("clipboard_limit", "text exceeds 512 KiB"));
        }
        if matches!(payload.kind, EntryKind::Image) && payload.plain.len() > MAX_IMAGE_BYTES {
            return Err(AppError::new("clipboard_limit", "image exceeds 8 MiB"));
        }

        let conn = self.conn.lock().map_err(lock_err)?;
        let fingerprint = self.cipher.fingerprint("capture", &payload.plain);
        let now = Utc::now().to_rfc3339();
        let preview_text = preview_for_kind(&payload.kind, &payload.plain);
        let preview_blob = self
            .cipher
            .encrypt(b"entries:preview", preview_text.as_bytes())?;
        let payload_blob = self.cipher.encrypt(b"entries:payload", &payload.plain)?;
        let size_bytes = (preview_blob.len() + payload_blob.len()) as i64;

        if dedupe {
            if let Some(existing) = conn
                .query_row(
                    "SELECT id FROM entries WHERE fingerprint = ?1 ORDER BY copied_at DESC LIMIT 1",
                    params![fingerprint],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(db_err)?
            {
                conn.execute(
                    "UPDATE entries SET copied_at = ?1, source_app = COALESCE(?2, source_app), revision = revision + 1 WHERE id = ?3",
                    params![now, payload.source_app, existing],
                )
                .map_err(db_err)?;
                Self::bump_revision(&conn)?;
                self.enforce_limits(&conn, max_entries)?;
                return Ok(Some(existing));
            }
        }

        let id = Uuid::new_v4().to_string();
        let sort_key = Utc::now().timestamp_millis();
        conn.execute(
            "INSERT INTO entries(id, kind, created_at, copied_at, sort_key, size_bytes, fingerprint, source_app, preview, payload)
             VALUES (?1, ?2, ?3, ?3, ?4, ?5, ?6, ?7, ?8, ?9)",
            params![
                id,
                kind_to_str(payload.kind),
                now,
                sort_key,
                size_bytes,
                fingerprint,
                payload.source_app,
                preview_blob,
                payload_blob,
            ],
        )
        .map_err(db_err)?;
        Self::bump_revision(&conn)?;
        self.enforce_limits(&conn, max_entries)?;
        Ok(Some(id))
    }

    fn enforce_limits(&self, conn: &Connection, max_entries: u32) -> Result<(), AppError> {
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM entries", [], |r| r.get(0))
            .map_err(db_err)?;
        if count <= max_entries as i64 {
            return Ok(());
        }
        let excess = count - max_entries as i64;
        conn.execute(
            "DELETE FROM entries WHERE id IN (
                SELECT id FROM entries WHERE favorite = 0 ORDER BY sort_key ASC LIMIT ?1
             )",
            params![excess],
        )
        .map_err(db_err)?;
        Ok(())
    }

    pub fn page(
        &self,
        search: &str,
        favorite_only: bool,
        limit: u32,
        _cursor: Option<&str>,
    ) -> Result<HistoryPage, AppError> {
        let conn = self.conn.lock().map_err(lock_err)?;
        let revision = conn
            .query_row(
                "SELECT value FROM meta WHERE key = 'history_revision'",
                [],
                |r| r.get::<_, String>(0),
            )
            .map_err(db_err)?;
        let favorite_clause = if favorite_only {
            " AND favorite = 1"
        } else {
            ""
        };
        let sql = format!(
            "SELECT id, revision, kind, created_at, copied_at, favorite, size_bytes, source_app, preview
             FROM entries WHERE 1=1{favorite_clause}
             ORDER BY sort_key DESC, id DESC LIMIT ?1"
        );
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let fetch_limit = limit.saturating_add(1);
        let rows = stmt
            .query_map(params![fetch_limit], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, i64>(1)?,
                    row.get::<_, String>(2)?,
                    row.get::<_, String>(3)?,
                    row.get::<_, String>(4)?,
                    row.get::<_, i64>(5)?,
                    row.get::<_, i64>(6)?,
                    row.get::<_, Option<String>>(7)?,
                    row.get::<_, Vec<u8>>(8)?,
                ))
            })
            .map_err(db_err)?;

        let mut items = Vec::new();
        for row in rows {
            let (
                id,
                revision_n,
                kind,
                created_at,
                copied_at,
                favorite,
                size_bytes,
                source_app,
                preview_blob,
            ) = row.map_err(db_err)?;
            let preview_bytes = self.cipher.decrypt(b"entries:preview", &preview_blob)?;
            let preview = String::from_utf8_lossy(&preview_bytes).into_owned();
            if !search.is_empty() && !preview.contains(search) {
                continue;
            }
            items.push(HistoryCard {
                id,
                revision: revision_n as u64,
                kind: str_to_kind(&kind),
                preview,
                source_app,
                favorite: favorite != 0,
                created_at,
                copied_at,
                size_bytes: size_bytes.max(0) as u64,
                thumb_ref: None,
                meta_line: String::new(),
            });
        }
        let next_cursor = if items.len() > limit as usize {
            let last = items.pop().expect("len > limit");
            Some(last.id.clone())
        } else {
            None
        };
        let total_estimate: i64 = conn
            .query_row("SELECT COUNT(*) FROM entries", [], |r| r.get(0))
            .map_err(db_err)?;
        Ok(HistoryPage {
            revision,
            items,
            next_cursor,
            total_estimate: total_estimate as u64,
        })
    }

    pub fn decrypt_payload(&self, id: &str) -> Result<Vec<u8>, AppError> {
        let conn = self.conn.lock().map_err(lock_err)?;
        let blob: Vec<u8> = conn
            .query_row(
                "SELECT payload FROM entries WHERE id = ?1",
                params![id],
                |r| r.get(0),
            )
            .map_err(db_err)?;
        self.cipher.decrypt(b"entries:payload", &blob)
    }

    pub fn stats(&self) -> Result<StorageStats, AppError> {
        let conn = self.conn.lock().map_err(lock_err)?;
        let entry_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM entries", [], |r| r.get(0))
            .map_err(db_err)?;
        let favorite_count: i64 = conn
            .query_row("SELECT COUNT(*) FROM entries WHERE favorite = 1", [], |r| {
                r.get(0)
            })
            .map_err(db_err)?;
        let billed_bytes: i64 = conn
            .query_row("SELECT COALESCE(SUM(size_bytes),0) FROM entries", [], |r| {
                r.get(0)
            })
            .map_err(db_err)?;
        let disk_bytes = std::fs::metadata(self.dir.join("history.sqlite3"))
            .map(|m| m.len())
            .unwrap_or(0);
        Ok(StorageStats {
            entry_count: entry_count as u64,
            favorite_count: favorite_count as u64,
            billed_bytes: billed_bytes as u64,
            disk_bytes,
        })
    }
}

fn kind_to_str(kind: EntryKind) -> &'static str {
    match kind {
        EntryKind::PlainText => "plain_text",
        EntryKind::Code => "code",
        EntryKind::Url => "url",
        EntryKind::HexColor => "hex_color",
        EntryKind::RichText => "rich_text",
        EntryKind::Image => "image",
        EntryKind::FilePaths => "file_paths",
    }
}

fn str_to_kind(s: &str) -> EntryKind {
    match s {
        "code" => EntryKind::Code,
        "url" => EntryKind::Url,
        "hex_color" => EntryKind::HexColor,
        "rich_text" => EntryKind::RichText,
        "image" => EntryKind::Image,
        "file_paths" => EntryKind::FilePaths,
        _ => EntryKind::PlainText,
    }
}

fn preview_for_kind(kind: &EntryKind, plain: &[u8]) -> String {
    let text = String::from_utf8_lossy(plain);
    let max = 240usize;
    let slice = if text.chars().count() > max {
        text.chars().take(max).collect::<String>() + "…"
    } else {
        text.into_owned()
    };
    match kind {
        EntryKind::Image => format!("图片 · {} B", plain.len()),
        EntryKind::FilePaths => format!("路径 · {}", slice.lines().next().unwrap_or("")),
        _ => slice,
    }
}

fn db_err(e: rusqlite::Error) -> AppError {
    AppError::new("clipboard_db", e.to_string())
}

fn lock_err<T: std::fmt::Display>(_e: T) -> AppError {
    AppError::new("clipboard_db", "database lock poisoned")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::clipboard::crypto::ClipboardCipher;
    use tempfile::TempDir;

    #[test]
    fn insert_and_page_roundtrip() {
        let dir = TempDir::new().unwrap();
        let cipher = ClipboardCipher::from_key_bytes([9u8; 32]);
        let store = ClipboardStore::open(dir.path(), cipher).unwrap();
        let id = store
            .insert_capture(
                StoredPayload {
                    kind: EntryKind::PlainText,
                    plain: b"hello world".to_vec(),
                    source_app: Some("TestApp".into()),
                },
                true,
                300,
            )
            .unwrap()
            .expect("id");
        let page = store.page("", false, 10, None).unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, id);
        let payload = store.decrypt_payload(&id).unwrap();
        assert_eq!(payload, b"hello world");
    }

    #[test]
    fn dedupe_reuses_id_on_same_content() {
        let dir = TempDir::new().unwrap();
        let cipher = ClipboardCipher::from_key_bytes([3u8; 32]);
        let store = ClipboardStore::open(dir.path(), cipher).unwrap();
        let a = store
            .insert_capture(
                StoredPayload {
                    kind: EntryKind::PlainText,
                    plain: b"same".to_vec(),
                    source_app: None,
                },
                true,
                300,
            )
            .unwrap()
            .unwrap();
        let b = store
            .insert_capture(
                StoredPayload {
                    kind: EntryKind::PlainText,
                    plain: b"same".to_vec(),
                    source_app: None,
                },
                true,
                300,
            )
            .unwrap()
            .unwrap();
        assert_eq!(a, b);
        let page = store.page("", false, 10, None).unwrap();
        assert_eq!(page.items.len(), 1);
    }
}
