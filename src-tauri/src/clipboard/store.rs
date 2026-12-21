use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::Utc;
use rusqlite::{params, Connection, OptionalExtension};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::types::{
    CleanupPreview, CleanupScope, ClipboardGroupView, EntryKind, HistoryCard, HistoryPage,
    HistoryPreview, MutateOp, MutateResult, StorageStats,
};
use crate::errors::AppError;

// 与旧版独立，避免两种存储格式混写。
pub(super) const HISTORY_DB: &str = "history-v2.sqlite3";
const SCHEMA_VERSION: u32 = 2;
const MAX_TEXT_BYTES: usize = 512 * 1024;
const MAX_IMAGE_BYTES: usize = 8 * 1024 * 1024;

pub struct StoredPayload {
    pub kind: EntryKind,
    pub plain: Vec<u8>,
    pub source_app: Option<String>,
}

pub struct PreparedCapture {
    payload: StoredPayload,
    fingerprint: String,
    preview_blob: Vec<u8>,
}

struct UndoBatch {
    expires: Instant,
    rows: Vec<UndoRow>,
}

struct UndoRow {
    memberships: Vec<(String, i64)>,
    id: String,
    kind: String,
    created_at: String,
    copied_at: String,
    sort_key: i64,
    favorite: i64,
    size_bytes: i64,
    fingerprint: String,
    source_app: Option<String>,
    preview: Vec<u8>,
    payload: Vec<u8>,
}

// Only the most recent search is retained. Never cache card contents or thumbnails.
struct SearchMatches {
    revision: String,
    group: String,
    filter: String,
    term: String,
    rowids: Vec<i64>,
    skipped: u32,
}

struct PendingCleanup {
    token: String,
    revision: String,
    ids: Vec<String>,
}

pub struct ClipboardStore {
    search: Mutex<Option<SearchMatches>>,
    conn: Mutex<Connection>,
    dir: PathBuf,
    undo: Mutex<Option<UndoBatch>>,
    // One pending preview per allowed window (panel and settings).
    pending_cleanup: Mutex<HashMap<String, PendingCleanup>>,
}

impl ClipboardStore {
    pub fn open(dir: &Path) -> Result<Self, AppError> {
        std::fs::create_dir_all(dir)
            .map_err(|e| AppError::new("clipboard_store", format!("mkdir: {e}")))?;
        let db_path = dir.join(HISTORY_DB);
        let conn = Connection::open(&db_path)
            .map_err(|e| AppError::new("clipboard_store", format!("open db: {e}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&db_path, std::fs::Permissions::from_mode(0o600))
                .map_err(|e| AppError::new("clipboard_store", format!("chmod db: {e}")))?;
        }
        conn.pragma_update(None, "foreign_keys", "ON")
            .map_err(db_err)?;
        conn.pragma_update(None, "busy_timeout", 2000)
            .map_err(db_err)?;
        let store = Self {
            conn: Mutex::new(conn),
            search: Mutex::new(None),
            dir: dir.to_path_buf(),
            undo: Mutex::new(None),
            pending_cleanup: Mutex::new(HashMap::new()),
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
              rank INTEGER NOT NULL,
              color INTEGER
            );
            CREATE TABLE IF NOT EXISTS group_members (
              group_id TEXT NOT NULL,
              entry_id TEXT NOT NULL,
              rank INTEGER NOT NULL,
              PRIMARY KEY (group_id, entry_id),
              FOREIGN KEY (group_id) REFERENCES groups(id) ON DELETE CASCADE,
              FOREIGN KEY (entry_id) REFERENCES entries(id) ON DELETE CASCADE
            );
            CREATE INDEX IF NOT EXISTS idx_group_members_entry ON group_members(entry_id);
            "#,
        )
        .map_err(db_err)?;
        let has_color: bool = conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM pragma_table_info('groups') WHERE name='color')",
                [],
                |row| row.get(0),
            )
            .map_err(db_err)?;
        if !has_color {
            conn.execute("ALTER TABLE groups ADD COLUMN color INTEGER", [])
                .map_err(db_err)?;
        }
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

    #[cfg(test)]
    pub fn insert_capture(
        &self,
        payload: StoredPayload,
        dedupe: bool,
        max_entries: u32,
    ) -> Result<Option<String>, AppError> {
        let settings = super::ClipboardSettings {
            max_entries,
            dedupe_enabled: dedupe,
            ..Default::default()
        };
        self.capture(payload, &settings)
    }

    pub fn capture(
        &self,
        payload: StoredPayload,
        settings: &super::ClipboardSettings,
    ) -> Result<Option<String>, AppError> {
        self.commit_capture(self.prepare_capture(payload)?, settings)
    }

    pub fn prepare_capture(&self, payload: StoredPayload) -> Result<PreparedCapture, AppError> {
        if payload.kind != EntryKind::Image && payload.plain.len() > MAX_TEXT_BYTES {
            return Err(AppError::new("clipboard_limit", "text exceeds 512 KiB"));
        }
        if matches!(payload.kind, EntryKind::Image) && payload.plain.len() > MAX_IMAGE_BYTES {
            return Err(AppError::new("clipboard_limit", "image exceeds 8 MiB"));
        }

        let fingerprint = hex::encode(Sha256::digest(&payload.plain));
        let preview_text = if payload.kind == EntryKind::Image {
            super::images::thumbnail(&payload.plain)?
        } else {
            preview_for_kind(
                &payload.kind,
                super::platform::plain_bytes(payload.kind, &payload.plain),
            )
        };
        Ok(PreparedCapture {
            payload,
            fingerprint,
            preview_blob: preview_text.into_bytes(),
        })
    }

    pub fn commit_capture(
        &self,
        prepared: PreparedCapture,
        settings: &super::ClipboardSettings,
    ) -> Result<Option<String>, AppError> {
        let PreparedCapture {
            payload,
            fingerprint,
            preview_blob,
        } = prepared;
        let now = Utc::now().to_rfc3339();
        let size_bytes = (preview_blob.len() + payload.plain.len()) as i64;

        let mut db = self.conn.lock().map_err(lock_err)?;
        let conn = db.transaction().map_err(db_err)?;
        let sort_key = next_sort_key(&conn)?;
        if settings.dedupe_enabled {
            if let Some(existing) = conn
                .query_row(
                    "SELECT id FROM entries WHERE fingerprint = ?1 AND kind = ?2 ORDER BY copied_at DESC LIMIT 1",
                    params![fingerprint,kind_to_str(payload.kind)],
                    |r| r.get::<_, String>(0),
                )
                .optional()
                .map_err(db_err)?
            {
                conn.execute(
                    "UPDATE entries SET copied_at = ?1, sort_key = ?4, source_app = COALESCE(?2, source_app), revision = revision + 1 WHERE id = ?3",
                    params![now, payload.source_app, existing,sort_key],
                )
                .map_err(db_err)?;
                Self::bump_revision(&conn)?;
                Self::enforce_limits(&conn,settings)?;
                conn.commit().map_err(db_err)?;
                return Ok(Some(existing));
            }
        }

        let id = Uuid::new_v4().to_string();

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
                payload.plain,
            ],
        )
        .map_err(db_err)?;
        Self::bump_revision(&conn)?;
        Self::enforce_limits(&conn, settings)?;
        if !conn
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM entries WHERE id=?1)",
                [&id],
                |r| r.get::<_, bool>(0),
            )
            .map_err(db_err)?
        {
            return Err(AppError::new("clipboard_limit", "空间不足，收藏已保留"));
        }
        conn.commit().map_err(db_err)?;
        Ok(Some(id))
    }

    fn enforce_limits(
        conn: &Connection,
        settings: &super::ClipboardSettings,
    ) -> Result<usize, AppError> {
        let mut removed=conn.execute("DELETE FROM entries WHERE favorite=0 AND max(datetime(copied_at),coalesce(datetime(used_at),datetime(copied_at))) < datetime('now',?1)",[format!("-{} days",settings.retention_days)]).map_err(db_err)?;
        let (mut count, mut bytes): (i64, i64) = conn
            .query_row(
                "SELECT count(*),coalesce(sum(size_bytes),0) FROM entries",
                [],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .map_err(db_err)?;
        let limit = i64::from(settings.max_bytes_mb) * 1024 * 1024;
        let over = |n, b| n > i64::from(settings.max_entries) || b > limit;
        if over(count, bytes) {
            let mut stmt = conn
                .prepare("SELECT id,size_bytes FROM entries WHERE favorite=0 ORDER BY sort_key,id")
                .map_err(db_err)?;
            let mut victims = Vec::new();
            let mut rows = stmt.query([]).map_err(db_err)?;
            while over(count, bytes) {
                let Some(row) = rows.next().map_err(db_err)? else {
                    return Err(AppError::new(
                        "clipboard_limit",
                        "收藏超过上限，请先调整收藏或提高上限",
                    ));
                };
                victims.push(row.get::<_, String>(0).map_err(db_err)?);
                bytes -= row.get::<_, i64>(1).map_err(db_err)?;
                count -= 1;
            }
            drop(rows);
            for id in victims {
                removed += conn
                    .execute("DELETE FROM entries WHERE id=?1", [id])
                    .map_err(db_err)?;
            }
        }
        Ok(removed)
    }

    pub fn update_limits(
        &self,
        settings: &super::ClipboardSettings,
        save: impl FnOnce() -> Result<(), AppError>,
    ) -> Result<(), AppError> {
        let mut db = self.conn.lock().map_err(lock_err)?;
        let tx = db.transaction().map_err(db_err)?;
        if Self::enforce_limits(&tx, settings)? > 0 {
            Self::bump_revision(&tx)?
        }
        save()?;
        tx.commit().map_err(db_err)
    }

    #[cfg(test)]
    pub fn page(
        &self,
        search: &str,
        group: &str,
        limit: u32,
        cursor: Option<&str>,
    ) -> Result<HistoryPage, AppError> {
        self.filtered_page(search, group, "all", limit, cursor)
    }

    pub fn filtered_page(
        &self,
        search: &str,
        group: &str,
        filter: &str,
        limit: u32,
        cursor: Option<&str>,
    ) -> Result<HistoryPage, AppError> {
        let conn = self.conn.lock().map_err(lock_err)?;
        let revision = self.read_revision(&conn)?;
        let offset = cursor
            .unwrap_or("0")
            .parse::<usize>()
            .map_err(|_| AppError::new("clipboard_query", "分页参数无效"))?;
        let limit = limit.clamp(1, 64) as usize;
        let term = search.to_lowercase();
        let group_id = group.strip_prefix("group:");
        let from = if group_id.is_some() {
            "entries e JOIN group_members m ON m.entry_id=e.id WHERE m.group_id=:group"
        } else {
            "entries e WHERE (:group='history' OR (:group='favorites' AND e.favorite=1))"
        };
        let order = if group_id.is_some() {
            "m.rank DESC,e.sort_key DESC,e.id DESC"
        } else {
            "e.sort_key DESC,e.id DESC"
        };
        let clause = format!("{from} AND (:filter='all' OR e.kind=:filter)");
        let group_key = group_id.unwrap_or(group);
        let args = rusqlite::named_params! {":group":group_key,":filter":filter};
        let mut cache = self.search.lock().map_err(lock_err)?;
        let mut cached = cache.as_ref().filter(|c| {
            c.revision == revision && c.group == group && c.filter == filter && c.term == term
        });
        let columns = "e.id,e.revision,e.kind,e.created_at,e.copied_at,e.favorite,e.size_bytes,e.source_app,e.preview";
        // Unfiltered browsing stays on the indexed LIMIT/OFFSET path. Only build
        // a clean list of positions if a damaged preview would leave a hole.
        let mut items = Vec::new();
        let mut skipped_corrupt = 0;
        let mut total = 0;
        if term.is_empty() && cached.is_none() {
            total = conn
                .query_row(&format!("SELECT count(*) FROM {clause}"), args, |r| {
                    r.get::<_, i64>(0)
                })
                .map_err(db_err)? as usize;
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {columns} FROM {clause} ORDER BY {order} LIMIT {limit} OFFSET {offset}"
                ))
                .map_err(db_err)?;
            let mut rows = stmt.query(args).map_err(db_err)?;
            (items, skipped_corrupt) = read_cards(&mut rows)?;
        }
        if cached.is_none() && (!term.is_empty() || skipped_corrupt > 0) {
            // Sort only rowids, never large bodies, when a group has a custom rank.
            // SQLite lower() handles ASCII. Rust still checks Unicode and rich text.
            let sql = format!(
                "SELECT e.rowid,e.kind,e.source_app,e.size_bytes,e.preview,
                    CASE WHEN :term!='' AND e.kind!='image'
                         AND (e.kind='file_paths' OR substr(e.preview,-3)=CAST('…' AS BLOB))
                         AND instr(lower(coalesce(e.source_app,'')),:term)=0
                         AND instr(lower(e.preview),:term)=0
                         THEN e.payload END
                 FROM (SELECT e.rowid AS rid FROM {clause} ORDER BY {order} LIMIT -1) sorted
                 CROSS JOIN entries e WHERE e.rowid=sorted.rid"
            );
            let mut stmt = conn.prepare(&sql).map_err(db_err)?;
            let mut rows = stmt
                .query(rusqlite::named_params! {
                    ":group": group_key, ":filter": filter, ":term": term
                })
                .map_err(db_err)?;
            let mut rowids = Vec::new();
            let mut skipped = 0;
            while let Some(row) = rows.next().map_err(db_err)? {
                let rusqlite::types::ValueRef::Blob(preview) = row.get_ref(4).map_err(db_err)?
                else {
                    skipped += 1;
                    continue;
                };
                let Ok(preview) = std::str::from_utf8(preview) else {
                    skipped += 1;
                    continue;
                };
                if term.is_empty() || matches_search(row, preview, &term)? {
                    rowids.push(row.get(0).map_err(db_err)?);
                }
            }
            *cache = Some(SearchMatches {
                revision: revision.clone(),
                group: group.into(),
                filter: filter.into(),
                term,
                rowids,
                skipped,
            });
            cached = cache.as_ref();
        }
        if let Some(matches) = cached {
            total = matches.rowids.len();
            let page = &matches.rowids[offset.min(total)..offset.saturating_add(limit).min(total)];
            let ids = serde_json::to_string(page).map_err(|e| AppError::internal(e.to_string()))?;
            let mut stmt = conn
                .prepare(&format!(
                    "SELECT {columns} FROM json_each(?1) AS p CROSS JOIN entries e
                 WHERE e.rowid=p.value ORDER BY p.key"
                ))
                .map_err(db_err)?;
            let mut rows = stmt.query([ids]).map_err(db_err)?;
            (items, skipped_corrupt) = read_cards(&mut rows)?;
            skipped_corrupt += matches.skipped;
        }
        drop(cache);
        // Only load memberships for the returned window, even during full-text searches.
        if !items.is_empty() {
            let ids = items
                .iter()
                .map(|card| card.id.as_str())
                .collect::<Vec<_>>();
            let mut stmt = conn.prepare(
                "SELECT entry_id,group_id FROM group_members WHERE entry_id IN (SELECT value FROM json_each(?1))"
            ).map_err(db_err)?;
            let mut rows =
                stmt.query([
                    serde_json::to_string(&ids).map_err(|e| AppError::internal(e.to_string()))?
                ])
                .map_err(db_err)?;
            while let Some(row) = rows.next().map_err(db_err)? {
                let entry_id: String = row.get(0).map_err(db_err)?;
                if let Some(card) = items.iter_mut().find(|c| c.id == entry_id) {
                    card.group_ids.push(row.get(1).map_err(db_err)?);
                }
            }
        }
        let next_cursor =
            (offset.saturating_add(limit) < total).then(|| (offset + limit).to_string());
        Ok(HistoryPage {
            revision,
            items,
            next_cursor,
            total_estimate: total as u64,
            skipped_corrupt,
        })
    }

    pub fn checked_kind(&self, id: &str, revision: u64) -> Result<EntryKind, AppError> {
        self.conn
            .lock()
            .map_err(lock_err)?
            .query_row(
                "SELECT kind FROM entries WHERE id=?1 AND revision=?2",
                params![id, revision as i64],
                |r| r.get::<_, String>(0),
            )
            .map(|s| str_to_kind(&s))
            .map_err(|_| AppError::new("clipboard_conflict", "内容已变化，请重新选择"))
    }

    pub fn touch_used(&self, id: &str) -> Result<(), AppError> {
        let conn = self.conn.lock().map_err(lock_err)?;
        let now = Utc::now().to_rfc3339();
        let sort_key = next_sort_key(&conn)?;
        conn.execute(
            "UPDATE entries SET used_at = ?1, sort_key = ?2, revision = revision + 1 WHERE id = ?3",
            params![now, sort_key, id],
        )
        .map_err(db_err)?;
        Self::bump_revision(&conn)?;
        Ok(())
    }

    pub fn read_payload(&self, id: &str) -> Result<Vec<u8>, AppError> {
        let conn = self.conn.lock().map_err(lock_err)?;
        conn.query_row(
            "SELECT payload FROM entries WHERE id = ?1",
            params![id],
            |r| r.get(0),
        )
        .map_err(db_err)
    }

    pub fn preview_entry(&self, id: &str, revision: u64) -> Result<HistoryPreview, AppError> {
        let conn = self.conn.lock().map_err(lock_err)?;
        let (rev, kind, bytes): (i64, String, Vec<u8>) = conn
            .query_row(
                "SELECT revision, kind, payload FROM entries WHERE id = ?1",
                params![id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .map_err(db_err)?;
        if rev as u64 != revision {
            return Err(AppError::new(
                "clipboard_conflict",
                "entry revision mismatch",
            ));
        }
        let text = if kind == "image" {
            super::images::data_url(&bytes)
        } else {
            String::from_utf8_lossy(super::platform::plain_bytes(str_to_kind(&kind), &bytes))
                .into_owned()
        };
        Ok(HistoryPreview {
            id: id.to_string(),
            revision,
            kind: str_to_kind(&kind),
            text,
        })
    }

    pub fn list_groups(&self) -> Result<Vec<ClipboardGroupView>, AppError> {
        let conn = self.conn.lock().map_err(lock_err)?;
        let mut stmt = conn
            .prepare("SELECT id, name, rank, color FROM groups ORDER BY rank ASC, name ASC")
            .map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| {
                Ok(ClipboardGroupView {
                    id: r.get(0)?,
                    name: r.get(1)?,
                    rank: r.get::<_, i64>(2)? as u32,
                    color: r.get(3)?,
                })
            })
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(db_err)?);
        }
        Ok(out)
    }

    #[cfg(test)]
    fn mutate(&self, op: MutateOp) -> Result<MutateResult, AppError> {
        self.mutate_with_limit(op, super::ClipboardSettings::default().max_bytes_mb)
    }

    pub fn mutate_with_limit(
        &self,
        op: MutateOp,
        max_bytes_mb: u32,
    ) -> Result<MutateResult, AppError> {
        match op {
            MutateOp::EditEntry {
                entry_id,
                revision,
                text,
            } => {
                if text.is_empty() {
                    return Err(AppError::new("clipboard_empty", "内容不能为空"));
                }
                let kind = match super::platform::classify_text(&text) {
                    // A text edit must never become a file transfer.
                    EntryKind::FilePaths => EntryKind::PlainText,
                    kind => kind,
                };
                let prepared = self.prepare_capture(StoredPayload {
                    kind,
                    plain: text.into_bytes(),
                    source_app: None,
                })?;
                let size = (prepared.preview_blob.len() + prepared.payload.plain.len()) as i64;
                let mut conn = self.conn.lock().map_err(lock_err)?;
                let tx = conn.transaction().map_err(db_err)?;
                let updated = tx.execute(
                    "UPDATE entries SET kind=?1,size_bytes=?2,fingerprint=?3,preview=?4,payload=?5,revision=revision+1
                     WHERE id=?6 AND revision=?7 AND kind NOT IN ('image','file_paths')",
                    params![
                        kind_to_str(kind), size, prepared.fingerprint, prepared.preview_blob,
                        prepared.payload.plain, entry_id, revision as i64,
                    ]
                ).map_err(db_err)?;
                if updated == 0 {
                    return Err(AppError::new(
                        "clipboard_conflict",
                        "记录已变化或无法编辑，请重新打开",
                    ));
                }
                let used: i64 = tx
                    .query_row("SELECT sum(size_bytes) FROM entries", [], |r| r.get(0))
                    .map_err(db_err)?;
                if used > i64::from(max_bytes_mb) * 1024 * 1024 {
                    return Err(AppError::new("clipboard_limit", "保存后将超过存储上限"));
                }
                Self::bump_revision(&tx)?;
                let history_revision = self.read_revision(&tx)?;
                tx.commit().map_err(db_err)?;
                Ok(MutateResult {
                    history_revision,
                    undo_token: None,
                    message: None,
                })
            }
            MutateOp::ToggleFavorite { entry_ids } => {
                let conn = self.conn.lock().map_err(lock_err)?;
                for id in entry_ids {
                    conn.execute(
                        "UPDATE entries SET favorite = 1 - favorite, revision = revision + 1 WHERE id = ?1",
                        params![id],
                    )
                    .map_err(db_err)?;
                }
                Self::bump_revision(&conn)?;
                Ok(MutateResult {
                    history_revision: self.read_revision(&conn)?,
                    undo_token: None,
                    message: None,
                })
            }
            MutateOp::DeleteEntries { entry_ids } => {
                let conn = self.conn.lock().map_err(lock_err)?;
                let mut rows = Vec::new();
                for id in &entry_ids {
                    let mut row = conn
                        .query_row(
                            "SELECT id, kind, created_at, copied_at, sort_key, favorite, size_bytes, fingerprint, source_app, preview, payload
                             FROM entries WHERE id = ?1",
                            params![id],
                            |r| {
                                Ok(UndoRow {memberships:Vec::new(),
                                    id: r.get(0)?,
                                    kind: r.get(1)?,
                                    created_at: r.get(2)?,
                                    copied_at: r.get(3)?,
                                    sort_key: r.get(4)?,
                                    favorite: r.get(5)?,
                                    size_bytes: r.get(6)?,
                                    fingerprint: r.get(7)?,
                                    source_app: r.get(8)?,
                                    preview: r.get(9)?,
                                    payload: r.get(10)?,
                                })
                            },
                        )
                        .map_err(db_err)?;
                    let mut stmt = conn
                        .prepare("SELECT group_id,rank FROM group_members WHERE entry_id=?1")
                        .map_err(db_err)?;
                    row.memberships = stmt
                        .query_map([id], |r| Ok((r.get(0)?, r.get(1)?)))
                        .map_err(db_err)?
                        .collect::<Result<_, _>>()
                        .map_err(db_err)?;
                    rows.push(row);
                }
                for id in &entry_ids {
                    conn.execute("DELETE FROM entries WHERE id = ?1", params![id])
                        .map_err(db_err)?;
                }
                Self::bump_revision(&conn)?;
                let revision = self.read_revision(&conn)?;
                drop(conn);
                if let Ok(mut undo) = self.undo.lock() {
                    *undo = Some(UndoBatch {
                        expires: Instant::now() + Duration::from_secs(5),
                        rows,
                    });
                }
                Ok(MutateResult {
                    history_revision: revision,
                    undo_token: Some("undo".into()),
                    message: None,
                })
            }
            MutateOp::UndoDelete => {
                let batch = {
                    let mut undo = self.undo.lock().map_err(lock_err)?;
                    let Some(batch) = undo.take() else {
                        return Err(AppError::new("clipboard_mutate", "无可撤销的删除"));
                    };
                    if batch.expires < Instant::now() {
                        return Err(AppError::new("clipboard_mutate", "撤销窗口已过期"));
                    }
                    batch
                };
                let conn = self.conn.lock().map_err(lock_err)?;
                for row in batch.rows {
                    conn.execute(
                        "INSERT OR REPLACE INTO entries(id, revision, kind, created_at, copied_at, sort_key, favorite, size_bytes, fingerprint, source_app, preview, payload)
                         VALUES (?1, 1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11)",
                        params![
                            row.id,
                            row.kind,
                            row.created_at,
                            row.copied_at,
                            row.sort_key,
                            row.favorite,
                            row.size_bytes,
                            row.fingerprint,
                            row.source_app,
                            row.preview,
                            row.payload,
                        ],
                    )
                    .map_err(db_err)?;
                    for (group, rank) in row.memberships {
                        conn.execute(
                            "INSERT INTO group_members SELECT id,?2,?3 FROM groups WHERE id=?1",
                            params![group, row.id, rank],
                        )
                        .map_err(db_err)?;
                    }
                }
                Self::bump_revision(&conn)?;
                Ok(MutateResult {
                    history_revision: self.read_revision(&conn)?,
                    undo_token: None,
                    message: Some("已撤销删除".into()),
                })
            }
            MutateOp::CreateGroup { name } => {
                let name = name.trim();
                if name.is_empty() {
                    return Err(AppError::new("clipboard_mutate", "分组名不能为空"));
                }
                let conn = self.conn.lock().map_err(lock_err)?;
                let dup: i64 = conn
                    .query_row(
                        "SELECT COUNT(*) FROM groups WHERE name = ?1",
                        params![name],
                        |r| r.get(0),
                    )
                    .map_err(db_err)?;
                if dup > 0 {
                    return Err(AppError::new("clipboard_mutate", "分组名已存在"));
                }
                let id = Uuid::new_v4().to_string();
                let rank: i64 = conn
                    .query_row("SELECT COALESCE(MAX(rank),0) FROM groups", [], |r| r.get(0))
                    .map_err(db_err)?;
                conn.execute(
                    "INSERT INTO groups(id, name, rank) VALUES (?1, ?2, ?3)",
                    params![id, name, rank + 1],
                )
                .map_err(db_err)?;
                Self::bump_revision(&conn)?;
                Ok(MutateResult {
                    history_revision: self.read_revision(&conn)?,
                    undo_token: None,
                    message: None,
                })
            }
            MutateOp::RenameGroup { group_id, name } => {
                let name = name.trim();
                if name.is_empty() {
                    return Err(AppError::new("clipboard_mutate", "分组名不能为空"));
                }
                let conn = self.conn.lock().map_err(lock_err)?;
                if conn
                    .query_row(
                        "SELECT EXISTS(SELECT 1 FROM groups WHERE name=?1 AND id<>?2)",
                        params![name, group_id],
                        |r| r.get::<_, bool>(0),
                    )
                    .map_err(db_err)?
                {
                    return Err(AppError::new("clipboard_mutate", "分组名已存在"));
                }
                conn.execute(
                    "UPDATE groups SET name = ?1 WHERE id = ?2",
                    params![name, group_id],
                )
                .map_err(db_err)?;
                Self::bump_revision(&conn)?;
                Ok(MutateResult {
                    history_revision: self.read_revision(&conn)?,
                    undo_token: None,
                    message: None,
                })
            }
            MutateOp::SetGroupColor { group_id, color } => {
                if color >= 8 {
                    return Err(AppError::new("clipboard_mutate", "无效的分组颜色"));
                }
                let conn = self.conn.lock().map_err(lock_err)?;
                if conn
                    .execute(
                        "UPDATE groups SET color=?1 WHERE id=?2",
                        params![color, group_id],
                    )
                    .map_err(db_err)?
                    == 0
                {
                    return Err(AppError::new("clipboard_conflict", "分组已不存在"));
                }
                Self::bump_revision(&conn)?;
                Ok(MutateResult {
                    history_revision: self.read_revision(&conn)?,
                    undo_token: None,
                    message: None,
                })
            }
            MutateOp::DeleteGroup { group_id } => {
                let conn = self.conn.lock().map_err(lock_err)?;
                conn.execute("DELETE FROM groups WHERE id = ?1", params![group_id])
                    .map_err(db_err)?;
                Self::bump_revision(&conn)?;
                Ok(MutateResult {
                    history_revision: self.read_revision(&conn)?,
                    undo_token: None,
                    message: None,
                })
            }
            MutateOp::AddToGroup {
                group_id,
                entry_ids,
            } => {
                let conn = self.conn.lock().map_err(lock_err)?;
                for id in entry_ids {
                    let rank: i64 = conn
                        .query_row(
                            "SELECT COALESCE(MAX(rank),0) FROM group_members WHERE group_id = ?1",
                            params![group_id],
                            |r| r.get(0),
                        )
                        .map_err(db_err)?;
                    conn.execute(
                        "INSERT OR IGNORE INTO group_members(group_id, entry_id, rank) VALUES (?1, ?2, ?3)",
                        params![group_id, id, rank + 1],
                    )
                    .map_err(db_err)?;
                }
                Self::bump_revision(&conn)?;
                Ok(MutateResult {
                    history_revision: self.read_revision(&conn)?,
                    undo_token: None,
                    message: None,
                })
            }
            MutateOp::MoveToGroup { entry_id, group_id } => {
                // The card menu moves one entry. Dragging and batch add remain additive.
                let mut conn = self.conn.lock().map_err(lock_err)?;
                let tx = conn.transaction().map_err(db_err)?;
                tx.execute(
                    "DELETE FROM group_members WHERE entry_id=?1 AND (?2 IS NULL OR group_id<>?2)",
                    params![entry_id, group_id],
                )
                .map_err(db_err)?;
                if let Some(group) = group_id {
                    // Foreign keys reject missing targets and roll back the whole move.
                    tx.execute(
                        "INSERT INTO group_members(group_id,entry_id,rank)
                         VALUES (?1,?2,(SELECT COALESCE(MAX(rank),0)+1 FROM group_members WHERE group_id=?1))
                         ON CONFLICT(group_id,entry_id) DO NOTHING",
                        params![group, entry_id],
                    )
                    .map_err(db_err)?;
                }
                Self::bump_revision(&tx)?;
                let history_revision = self.read_revision(&tx)?;
                tx.commit().map_err(db_err)?;
                Ok(MutateResult {
                    history_revision,
                    undo_token: None,
                    message: None,
                })
            }
            MutateOp::RemoveFromGroup {
                group_id,
                entry_ids,
            } => {
                let conn = self.conn.lock().map_err(lock_err)?;
                for id in entry_ids {
                    conn.execute(
                        "DELETE FROM group_members WHERE group_id = ?1 AND entry_id = ?2",
                        params![group_id, id],
                    )
                    .map_err(db_err)?;
                }
                Self::bump_revision(&conn)?;
                Ok(MutateResult {
                    history_revision: self.read_revision(&conn)?,
                    undo_token: None,
                    message: None,
                })
            }
        }
    }

    pub fn expire_undo(&self) {
        if let Ok(mut slot) = self.undo.lock() {
            if slot.as_ref().is_some_and(|u| u.expires <= Instant::now()) {
                *slot = None
            }
        }
    }

    pub fn cleanup_preview(
        &self,
        caller: &str,
        scope: CleanupScope,
        include_favorites: bool,
    ) -> Result<CleanupPreview, AppError> {
        let ids = self.entries_for_scope(scope, include_favorites)?;
        let revision = self.history_revision()?;
        let fav = if include_favorites {
            ids.len() - self.entries_for_scope(scope, false)?.len()
        } else {
            0
        };
        let count = ids.len() as u64;
        let token = Uuid::new_v4().to_string();
        self.pending_cleanup.lock().map_err(lock_err)?.insert(
            caller.to_owned(),
            PendingCleanup {
                token: token.clone(),
                revision,
                ids,
            },
        );
        Ok(CleanupPreview {
            token,
            affected_entries: count,
            affected_favorites: fav as u64,
        })
    }

    pub fn cleanup_confirm(&self, caller: &str, token: &str) -> Result<MutateResult, AppError> {
        let ids = {
            let mut slot = self.pending_cleanup.lock().map_err(lock_err)?;
            let Some(pending) = slot.remove(caller) else {
                return Err(AppError::new("clipboard_cleanup", "无待确认的清理"));
            };
            if pending.token != token || pending.revision != self.history_revision()? {
                return Err(AppError::new("clipboard_cleanup", "确认 token 无效"));
            }
            pending.ids
        };
        let mut conn = self.conn.lock().map_err(lock_err)?;
        let tx = conn.transaction().map_err(db_err)?;
        for id in ids {
            tx.execute("DELETE FROM entries WHERE id=?1", [id])
                .map_err(db_err)?;
        }
        Self::bump_revision(&tx)?;
        let history_revision = self.read_revision(&tx)?;
        tx.commit().map_err(db_err)?;
        *self.undo.lock().map_err(lock_err)? = None;
        Ok(MutateResult {
            history_revision,
            undo_token: None,
            message: None,
        })
    }

    fn entries_for_scope(
        &self,
        scope: CleanupScope,
        include_favorites: bool,
    ) -> Result<Vec<String>, AppError> {
        let conn = self.conn.lock().map_err(lock_err)?;
        let fav_clause = if include_favorites {
            ""
        } else {
            " AND favorite = 0"
        };
        let sql = match scope {
            CleanupScope::All => format!("SELECT id FROM entries WHERE 1=1{fav_clause}"),
            CleanupScope::OlderThan10m => format!(
                "SELECT id FROM entries WHERE datetime(copied_at) < datetime('now', '-10 minutes'){fav_clause}"
            ),
            CleanupScope::OlderThan1h => format!(
                "SELECT id FROM entries WHERE datetime(copied_at) < datetime('now', '-1 hour'){fav_clause}"
            ),
            CleanupScope::OlderThan3h => format!(
                "SELECT id FROM entries WHERE datetime(copied_at) < datetime('now', '-3 hours'){fav_clause}"
            ),
            CleanupScope::OlderThan6h => format!(
                "SELECT id FROM entries WHERE datetime(copied_at) < datetime('now', '-6 hours'){fav_clause}"
            ),
            CleanupScope::OlderThan1d => format!(
                "SELECT id FROM entries WHERE datetime(copied_at) < datetime('now', '-1 day'){fav_clause}"
            ),
            CleanupScope::BeforeToday => format!(
                "SELECT id FROM entries WHERE date(copied_at,'localtime') < date('now','localtime'){fav_clause}"
            ),
            CleanupScope::OlderThan5d => format!(
                "SELECT id FROM entries WHERE datetime(copied_at) < datetime('now', '-5 days'){fav_clause}"
            ),
            CleanupScope::OlderThan15d => format!(
                "SELECT id FROM entries WHERE datetime(copied_at) < datetime('now', '-15 days'){fav_clause}"
            ),
            CleanupScope::OlderThan30d => format!(
                "SELECT id FROM entries WHERE datetime(copied_at) < datetime('now', '-30 days'){fav_clause}"
            ),
            CleanupScope::Last10m => format!(
                "SELECT id FROM entries WHERE datetime(copied_at) >= datetime('now', '-10 minutes'){fav_clause}"
            ),
            CleanupScope::Last1h => format!(
                "SELECT id FROM entries WHERE datetime(copied_at) >= datetime('now', '-1 hour'){fav_clause}"
            ),
            CleanupScope::Today => format!(
                "SELECT id FROM entries WHERE date(copied_at,'localtime') = date('now', 'localtime'){fav_clause}"
            ),
        };
        let mut stmt = conn.prepare(&sql).map_err(db_err)?;
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(db_err)?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(db_err)?);
        }
        Ok(out)
    }

    fn read_revision(&self, conn: &Connection) -> Result<String, AppError> {
        conn.query_row(
            "SELECT value FROM meta WHERE key = 'history_revision'",
            [],
            |r| r.get(0),
        )
        .map_err(db_err)
    }

    pub(super) fn clear_history(&self) -> Result<String, AppError> {
        let mut conn = self.conn.lock().map_err(lock_err)?;
        let tx = conn.transaction().map_err(db_err)?;
        tx.execute_batch("DELETE FROM entries; DELETE FROM groups;")
            .map_err(db_err)?;
        Self::bump_revision(&tx)?;
        let revision = self.read_revision(&tx)?;
        tx.commit().map_err(db_err)?;
        Ok(revision)
    }

    pub(super) fn compact_after_reset(&self) -> Result<(), AppError> {
        self.conn
            .lock()
            .map_err(lock_err)?
            .execute_batch("VACUUM")
            .map_err(|e| {
                AppError::new(
                    "clipboard_reset",
                    format!("历史已清空，但释放磁盘空间失败：{e}"),
                )
            })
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
        let disk_bytes = std::fs::metadata(self.dir.join(HISTORY_DB))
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

fn matches_search(row: &rusqlite::Row<'_>, preview: &str, term: &str) -> Result<bool, AppError> {
    let contains = |text: &str| text.contains(term) || text.to_lowercase().contains(term);
    if row
        .get::<_, Option<String>>(2)
        .map_err(db_err)?
        .as_deref()
        .is_some_and(contains)
    {
        return Ok(true);
    }
    let kind = str_to_kind(&row.get::<_, String>(1).map_err(db_err)?);
    if kind == EntryKind::Image {
        let bytes = row.get::<_, i64>(3).map_err(db_err)? as u64;
        return Ok(contains(&format!("图片 · {} KB", bytes.div_ceil(1024))));
    }
    if contains(preview) {
        return Ok(true);
    }
    let rusqlite::types::ValueRef::Blob(bytes) = row.get_ref(5).map_err(db_err)? else {
        return Ok(false);
    };
    Ok(contains(&String::from_utf8_lossy(
        super::platform::plain_bytes(kind, bytes),
    )))
}

fn read_cards(rows: &mut rusqlite::Rows<'_>) -> Result<(Vec<HistoryCard>, u32), AppError> {
    let mut items = Vec::new();
    let mut skipped_corrupt = 0;
    while let Some(r) = rows.next().map_err(db_err)? {
        let id: String = r.get(0).map_err(db_err)?;
        let kind = str_to_kind(&r.get::<_, String>(2).map_err(db_err)?);
        let source_app: Option<String> = r.get(7).map_err(db_err)?;
        let size_bytes = r.get::<_, i64>(6).map_err(db_err)? as u64;
        let rusqlite::types::ValueRef::Blob(blob) = r.get_ref(8).map_err(db_err)? else {
            skipped_corrupt += 1;
            continue;
        };
        let Ok(mut preview) = String::from_utf8(blob.to_vec()) else {
            skipped_corrupt += 1;
            continue;
        };
        let mut thumb_ref = None;
        if kind == EntryKind::Image && preview.starts_with("data:image/png;base64,") {
            thumb_ref = Some(preview);
            preview = format!("图片 · {} KB", size_bytes.div_ceil(1024));
        }
        items.push(HistoryCard {
            id,
            revision: r.get::<_, i64>(1).map_err(db_err)? as u64,
            kind,
            preview,
            source_app,
            favorite: r.get(5).map_err(db_err)?,
            group_ids: Vec::new(),
            created_at: r.get(3).map_err(db_err)?,
            copied_at: r.get(4).map_err(db_err)?,
            size_bytes,
            thumb_ref,
            meta_line: String::new(),
        });
    }
    Ok((items, skipped_corrupt))
}

fn next_sort_key(conn: &Connection) -> Result<i64, AppError> {
    conn.query_row(
        "SELECT max(COALESCE(max(sort_key),0)+1,?1) FROM entries",
        [Utc::now().timestamp_millis()],
        |r| r.get(0),
    )
    .map_err(db_err)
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
    use tempfile::TempDir;

    #[test]
    fn page_skips_corrupt_preview_rows() {
        let (_dir, store) = fixture();
        add(&store, "old");
        store
            .conn
            .lock()
            .unwrap()
            .execute("UPDATE entries SET preview=x'FF'", [])
            .unwrap();
        add(&store, "new");
        let page = store.page("", "history", 10, None).unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].preview, "new");
        assert_eq!(page.skipped_corrupt, 1);
    }

    fn assert_plain(store: &ClipboardStore, text: &str) {
        let (preview, payload, size): (Vec<u8>, Vec<u8>, i64) = store
            .conn
            .lock()
            .unwrap()
            .query_row(
                "SELECT preview,payload,size_bytes FROM entries",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )
            .unwrap();
        assert_eq!(preview, text.as_bytes());
        assert_eq!(payload, text.as_bytes());
        assert_eq!(size, 2 * text.len() as i64);
    }

    #[cfg(unix)]
    #[test]
    fn plaintext_database_is_private_to_the_owner() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, _store) = fixture();
        let permissions = dir
            .path()
            .join(HISTORY_DB)
            .metadata()
            .unwrap()
            .permissions();
        assert_eq!(permissions.mode() & 0o777, 0o600);
    }

    #[test]
    fn plaintext_store_does_not_open_the_old_database() {
        let dir = TempDir::new().unwrap();
        let old = dir.path().join("history.sqlite3");
        std::fs::write(&old, b"old database").unwrap();
        let store = ClipboardStore::open(dir.path()).unwrap();
        add(&store, "new");
        assert_plain(&store, "new");
        assert_eq!(std::fs::read(old).unwrap(), b"old database");
    }

    #[test]
    fn insert_and_page_roundtrip() {
        let dir = TempDir::new().unwrap();
        let store = ClipboardStore::open(dir.path()).unwrap();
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
        let page = store.page("", "history", 10, None).unwrap();
        assert_eq!(page.items.len(), 1);
        assert_eq!(page.items[0].id, id);
        assert_plain(&store, "hello world");
        let payload = store.read_payload(&id).unwrap();
        assert_eq!(payload, b"hello world");
    }

    #[test]
    fn toggle_favorite_flips_flag() {
        let dir = TempDir::new().unwrap();
        let store = ClipboardStore::open(dir.path()).unwrap();
        let id = store
            .insert_capture(
                StoredPayload {
                    kind: EntryKind::PlainText,
                    plain: b"x".to_vec(),
                    source_app: None,
                },
                false,
                300,
            )
            .unwrap()
            .unwrap();
        store
            .mutate(MutateOp::ToggleFavorite {
                entry_ids: vec![id.clone()],
            })
            .unwrap();
        let page = store.page("", "history", 10, None).unwrap();
        assert!(page.items[0].favorite);
    }

    #[test]
    fn dedupe_reuses_id_on_same_content() {
        let dir = TempDir::new().unwrap();
        let store = ClipboardStore::open(dir.path()).unwrap();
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
        let page = store.page("", "history", 10, None).unwrap();
        assert_eq!(page.items.len(), 1);
    }

    fn fixture() -> (TempDir, ClipboardStore) {
        let dir = TempDir::new().unwrap();
        let store = ClipboardStore::open(dir.path()).unwrap();
        (dir, store)
    }
    fn add(store: &ClipboardStore, text: &str) -> String {
        store
            .insert_capture(
                StoredPayload {
                    kind: EntryKind::PlainText,
                    plain: text.as_bytes().to_vec(),
                    source_app: Some("Writer".into()),
                },
                true,
                300,
            )
            .unwrap()
            .unwrap()
    }
    #[test]
    fn editing_updates_plain_text_and_preview_without_losing_metadata() {
        let (_dir, s) = fixture();
        let id = add(&s, "old");
        s.mutate(MutateOp::ToggleFavorite {
            entry_ids: vec![id.clone()],
        })
        .unwrap();
        let edit = || {
            serde_json::from_value::<MutateOp>(serde_json::json!({
                "op":"edit_entry","entry_id":id,"revision":2,"text":"https://example.org"
            }))
            .unwrap()
        };
        s.mutate(edit()).unwrap();
        assert_plain(&s, "https://example.org");
        assert!(s.mutate(edit()).is_err());
        let page = s.page("", "history", 10, None).unwrap();
        let c = &page.items[0];
        assert_eq!(page.total_estimate, 1);
        assert_eq!(c.id, id);
        assert!(c.favorite);
        assert_eq!(c.source_app.as_deref(), Some("Writer"));
        assert_eq!(c.kind, EntryKind::Url);
        assert_eq!(c.preview, "https://example.org");
        assert_eq!(s.preview_entry(&id, 3).unwrap().text, "https://example.org");
        let recaptured = s
            .insert_capture(
                StoredPayload {
                    kind: EntryKind::Url,
                    plain: b"https://example.org".to_vec(),
                    source_app: None,
                },
                true,
                300,
            )
            .unwrap();
        assert_eq!(recaptured.as_ref(), Some(&id));
    }

    #[test]
    fn editing_paths_as_text_does_not_create_file_references() {
        let (_dir, s) = fixture();
        let id = add(&s, "notes");
        s.mutate(MutateOp::EditEntry {
            entry_id: id.clone(),
            revision: 1,
            text: "/tmp/a\n/tmp/b".into(),
        })
        .unwrap();
        assert_eq!(s.checked_kind(&id, 2).unwrap(), EntryKind::PlainText);
    }

    #[test]
    fn cleanup_within_ten_minutes_preserves_older_entries_and_favorites() {
        let (_dir, s) = fixture();
        let old = add(&s, "old");
        s.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE entries SET copied_at=datetime('now','-30 minutes')",
                [],
            )
            .unwrap();
        let favorite = add(&s, "favorite");
        s.mutate(MutateOp::ToggleFavorite {
            entry_ids: vec![favorite.clone()],
        })
        .unwrap();
        add(&s, "recent");
        let preview = s
            .cleanup_preview("clipboard-settings", CleanupScope::Last10m, false)
            .unwrap();
        assert_eq!(preview.affected_entries, 1);
        s.cleanup_confirm("clipboard-settings", &preview.token)
            .unwrap();
        assert!(s
            .cleanup_confirm("clipboard-settings", &preview.token)
            .is_err());
        let page = s.page("", "history", 10, None).unwrap();
        assert_eq!(
            page.items.iter().map(|item| &item.id).collect::<Vec<_>>(),
            [&favorite, &old]
        );
    }

    #[test]
    fn cleanup_before_cutoffs_keeps_recent_entries_and_favorites() {
        for (scope, old_time) in [
            ("older_than_10m", "datetime('now','-11 minutes')"),
            ("older_than_1h", "datetime('now','-61 minutes')"),
            (
                "before_today",
                "datetime('now','localtime','start of day','-1 minute','utc')",
            ),
        ] {
            let (_dir, s) = fixture();
            add(&s, "old");
            let favorite = add(&s, "favorite");
            s.mutate(MutateOp::ToggleFavorite {
                entry_ids: vec![favorite.clone()],
            })
            .unwrap();
            s.conn
                .lock()
                .unwrap()
                .execute(&format!("UPDATE entries SET copied_at={old_time}"), [])
                .unwrap();
            let recent = add(&s, "recent");
            let scope = serde_json::from_value::<CleanupScope>(serde_json::json!(scope)).unwrap();
            let preview = s
                .cleanup_preview("clipboard-settings", scope, false)
                .unwrap();
            assert_eq!(preview.affected_entries, 1);
            s.cleanup_confirm("clipboard-settings", &preview.token)
                .unwrap();
            let page = s.page("", "history", 10, None).unwrap();
            assert_eq!(
                page.items.iter().map(|c| &c.id).collect::<Vec<_>>(),
                [&recent, &favorite]
            );
        }
    }

    #[test]
    fn cleanup_rolling_ranges_keep_recent_copies_and_old_favorites() {
        for (scope, cutoff) in [
            ("older_than_1h", "-1 hour"),
            ("older_than_3h", "-3 hours"),
            ("older_than_6h", "-6 hours"),
            ("older_than_1d", "-1 day"),
            ("older_than_5d", "-5 days"),
            ("older_than_15d", "-15 days"),
            ("older_than_30d", "-30 days"),
        ] {
            let (_dir, s) = fixture();
            add(&s, "old");
            let favorite = add(&s, "favorite");
            let recent = add(&s, "recent");
            s.mutate(MutateOp::ToggleFavorite {
                entry_ids: vec![favorite.clone()],
            })
            .unwrap();
            s.conn.lock().unwrap().execute(
                "UPDATE entries SET copied_at=datetime('now', ?1, CASE WHEN id=?2 THEN '+1 minute' ELSE '-1 minute' END)",
                rusqlite::params![cutoff, recent],
            ).unwrap();
            let scope = serde_json::from_value::<CleanupScope>(serde_json::json!(scope)).unwrap();
            let preview = s
                .cleanup_preview("clipboard-settings", scope, false)
                .unwrap();
            assert_eq!(preview.affected_entries, 1);
            s.cleanup_confirm("clipboard-settings", &preview.token)
                .unwrap();
            let page = s.page("", "history", 10, None).unwrap();
            assert_eq!(
                page.items.iter().map(|item| &item.id).collect::<Vec<_>>(),
                [&recent, &favorite]
            );
        }
    }

    #[test]
    fn previewing_quick_cleanup_does_not_cancel_a_settings_preview() {
        let (_dir, s) = fixture();
        add(&s, "recent");
        let settings = s
            .cleanup_preview("clipboard-settings", CleanupScope::All, false)
            .unwrap();
        let panel = s
            .cleanup_preview("clipboard", CleanupScope::OlderThan1h, false)
            .unwrap();
        assert_eq!(panel.affected_entries, 0);
        s.cleanup_confirm("clipboard-settings", &settings.token)
            .unwrap();
        assert!(s.cleanup_confirm("clipboard", &panel.token).is_err());
    }

    #[test]
    fn cleanup_rechecks_favorites_and_date() {
        let (_dir, s) = fixture();
        let id = add(&s, "entry");
        let preview = s
            .cleanup_preview("clipboard-settings", CleanupScope::All, false)
            .unwrap();
        s.mutate(MutateOp::ToggleFavorite {
            entry_ids: vec![id],
        })
        .unwrap();
        assert!(s
            .cleanup_confirm("clipboard-settings", &preview.token)
            .is_err());
        assert_eq!(
            s.cleanup_preview("clipboard-settings", CleanupScope::All, true)
                .unwrap()
                .affected_favorites,
            1
        );
        s.conn.lock().unwrap().execute("UPDATE entries SET copied_at=strftime('%Y-%m-%dT%H:%M:%S+00:00','now','-75 minutes')",[]).unwrap();
        assert_eq!(
            s.cleanup_preview("clipboard-settings", CleanupScope::Last1h, true)
                .unwrap()
                .affected_entries,
            0
        );
    }
    #[test]
    fn search_only_reads_long_bodies_when_needed() {
        let (_dir, s) = fixture();
        add(&s, &("prefix".to_string() + &"x".repeat(400)));
        // Force a SQLite error if a search reads payload despite a summary hit.
        s.conn
            .lock()
            .unwrap()
            .execute_batch(
                "CREATE TEMP VIEW entries AS
             SELECT rowid, id, revision, kind, created_at, copied_at, sort_key, favorite,
                    size_bytes, source_app, preview, abs(-9223372036854775808) AS payload
             FROM main.entries",
            )
            .unwrap();
        assert_eq!(s.page("writer", "history", 1, None).unwrap().items.len(), 1);
        assert_eq!(s.page("prefix", "history", 1, None).unwrap().items.len(), 1);
        assert!(s.page("absent", "history", 1, None).is_err());
    }

    #[test]
    fn search_respects_group_order_and_rich_text_boundaries() {
        let (_dir, s) = fixture();
        let rich = s
            .insert_capture(
                StoredPayload {
                    kind: EntryKind::RichText,
                    plain: super::super::platform::rich_payload(
                        &("文".repeat(300) + "查找"),
                        1,
                        b"format-only",
                    ),
                    source_app: None,
                },
                true,
                300,
            )
            .unwrap()
            .unwrap();
        let plain = add(&s, "查找");
        s.mutate(MutateOp::CreateGroup {
            name: "Work".into(),
        })
        .unwrap();
        let group_id = s.list_groups().unwrap()[0].id.clone();
        let group = format!("group:{group_id}");
        for id in [plain.clone(), rich.clone()] {
            s.mutate(MutateOp::AddToGroup {
                entry_ids: vec![id],
                group_id: group_id.clone(),
            })
            .unwrap();
        }
        assert_eq!(
            s.page("format-only", &group, 2, None)
                .unwrap()
                .total_estimate,
            0
        );
        let order = s.page("", &group, 2, None).unwrap();
        assert_eq!(order.items.len(), 2);
        for (i, item) in order.items.iter().enumerate() {
            let p = s.page("查找", &group, 1, Some(&i.to_string())).unwrap();
            assert_eq!(p.items[0].id, item.id);
            assert_eq!(p.items[0].group_ids, std::slice::from_ref(&group_id));
        }
    }

    #[test]
    fn search_pages_reuse_matches_until_history_changes() {
        let (_dir, s) = fixture();
        let prefix = "x".repeat(400);
        for i in 0..250 {
            add(&s, &format!("{prefix}Äpfel{i}"));
        }
        let first = s.page("äpfel", "history", 1, None).unwrap();
        assert_eq!(first.total_estimate, 250);
        // A single indexed card needs far less than 1,000 SQLite VM instructions.
        s.conn
            .lock()
            .unwrap()
            .progress_handler(1000, Some(|| true))
            .unwrap();
        let second = s
            .page("ÄPFEL", "history", 1, first.next_cursor.as_deref())
            .unwrap();
        s.conn
            .lock()
            .unwrap()
            .progress_handler(0, None::<fn() -> bool>)
            .unwrap();
        assert_ne!(first.items[0].id, second.items[0].id);
        let newest = add(&s, "Äpfel");
        let refreshed = s.page("äpfel", "history", 1, None).unwrap();
        assert_eq!(refreshed.total_estimate, 251);
        assert_eq!(refreshed.items[0].id, newest);
        assert_eq!(
            s.page("äpfel", "favorites", 1, None)
                .unwrap()
                .total_estimate,
            0
        );
        assert_eq!(
            s.filtered_page("äpfel", "history", "image", 1, None)
                .unwrap()
                .total_estimate,
            0
        );
    }

    #[test]
    fn corrupt_preview_does_not_displace_valid_cards() {
        let (_dir, s) = fixture();
        let oldest = add(&s, "oldest");
        let second = add(&s, "second");
        let bad = add(&s, "broken");
        let first = add(&s, "first");
        s.conn
            .lock()
            .unwrap()
            .execute("UPDATE entries SET preview=x'FF' WHERE id=?1", [bad])
            .unwrap();
        let page = s.page("", "history", 2, None).unwrap();
        assert_eq!(page.total_estimate, 3);
        assert_eq!(page.skipped_corrupt, 1);
        assert_eq!(page.items[0].id, first);
        assert_eq!(page.items[1].id, second);
        let last = s
            .page("", "history", 2, page.next_cursor.as_deref())
            .unwrap();
        assert_eq!(last.items[0].id, oldest);
        assert!(last.next_cursor.is_none());
    }

    #[test]
    #[ignore = "manual search timing"]
    fn measure_search_pages() {
        let (_dir, s) = fixture();
        let prefix = "x".repeat(32 * 1024);
        for i in 0..300 {
            add(&s, &format!("{prefix}needle{i}"));
        }
        let start = Instant::now();
        assert_eq!(
            s.page("needle", "history", 10, None)
                .unwrap()
                .total_estimate,
            300
        );
        let first = start.elapsed();
        let mut samples = Vec::new();
        for offset in (10..300).step_by(10) {
            let start = Instant::now();
            assert_eq!(
                s.page("needle", "history", 10, Some(&offset.to_string()))
                    .unwrap()
                    .items
                    .len(),
                10
            );
            samples.push(start.elapsed());
        }
        samples.sort();
        eprintln!(
            "search first={first:?}, next page median={:?}, p95={:?}",
            samples[14], samples[27]
        );
    }

    #[test]
    fn pagination_search_and_recency() {
        let (_dir, s) = fixture();
        let content = "a".repeat(400) + "needle";
        let a = add(&s, &content);
        add(&s, "next");
        add(&s, "last");
        let p = s.page("", "history", 1, None).unwrap();
        let second = s.page("", "history", 1, p.next_cursor.as_deref()).unwrap();
        assert_ne!(p.items[0].id, second.items[0].id);
        assert_eq!(
            s.page("needle", "history", 1, None).unwrap().total_estimate,
            1
        );
        assert_eq!(s.page("writer", "history", 1, None).unwrap().items.len(), 1);
        assert_eq!(s.page("", "favorites", 1, None).unwrap().total_estimate, 0);
        add(&s, &content);
        assert_eq!(s.page("", "history", 1, None).unwrap().items[0].id, a);
    }
    #[test]
    fn legacy_group_color_survives_rename_and_reopen() {
        let dir = TempDir::new().unwrap();
        let conn = Connection::open(dir.path().join(HISTORY_DB)).unwrap();
        conn.execute_batch(
            "CREATE TABLE groups(id TEXT PRIMARY KEY, name TEXT NOT NULL, rank INTEGER NOT NULL);
            INSERT INTO groups VALUES ('a','Old',1);",
        )
        .unwrap();
        drop(conn);
        let open = || ClipboardStore::open(dir.path()).unwrap();
        let store = open();
        let paint = |color| {
            let op = serde_json::from_value(
                serde_json::json!({"op":"set_group_color","group_id":"a","color":color}),
            )
            .unwrap();
            store.mutate(op)
        };
        paint(6).unwrap();
        assert!(paint(8).is_err());
        store
            .mutate(MutateOp::RenameGroup {
                group_id: "a".into(),
                name: "Work".into(),
            })
            .unwrap();
        drop(store);
        let groups = open().list_groups().unwrap();
        assert_eq!(groups[0].name, "Work");
        assert_eq!(serde_json::to_value(&groups[0]).unwrap()["color"], 6);
    }

    #[test]
    fn menu_moves_atomically_and_returns_current_membership() {
        let (_dir, s) = fixture();
        let entry = add(&s, "move me");
        for name in ["A", "B"] {
            s.mutate(MutateOp::CreateGroup { name: name.into() })
                .unwrap();
        }
        let groups = s.list_groups().unwrap();
        let memberships = || {
            serde_json::to_value(&s.page("", "history", 10, None).unwrap().items[0]).unwrap()
                ["group_ids"]
                .clone()
        };
        let move_to = |group: Option<&str>| {
            let op = serde_json::from_value(
                serde_json::json!({"op":"move_to_group","entry_id":entry,"group_id":group}),
            )
            .unwrap();
            s.mutate(op)
        };
        s.mutate(MutateOp::AddToGroup {
            entry_ids: vec![entry.clone()],
            group_id: groups[0].id.clone(),
        })
        .unwrap();
        assert_eq!(memberships(), serde_json::json!([groups[0].id]));
        move_to(Some(&groups[1].id)).unwrap();
        assert!(move_to(Some("missing")).is_err());
        assert_eq!(memberships(), serde_json::json!([groups[1].id]));
        move_to(None).unwrap();
        assert_eq!(memberships(), serde_json::json!([]));
    }

    #[test]
    fn undo_keeps_membership() {
        let (_dir, s) = fixture();
        let id = add(&s, "grouped");
        s.mutate(MutateOp::CreateGroup {
            name: "Work".into(),
        })
        .unwrap();
        let group_id = s.list_groups().unwrap()[0].id.clone();
        s.mutate(MutateOp::AddToGroup {
            entry_ids: vec![id.clone()],
            group_id: group_id.clone(),
        })
        .unwrap();
        s.mutate(MutateOp::DeleteEntries {
            entry_ids: vec![id],
        })
        .unwrap();
        s.mutate(MutateOp::UndoDelete).unwrap();
        assert_eq!(
            s.page("", &format!("group:{group_id}"), 10, None)
                .unwrap()
                .items
                .len(),
            1
        );
    }
    #[test]
    fn image_payload_over_text_limit_roundtrips() {
        let (_dir, s) = fixture();
        let mut png=hex::decode("89504e470d0a1a0a0000000d4948445200000001000000010804000000b51c0c020000000b4944415478da6364f80f00010501012718e3660000000049454e44ae426082").unwrap();
        png.resize(MAX_TEXT_BYTES + 1, 0);
        let id = s
            .insert_capture(
                StoredPayload {
                    kind: EntryKind::Image,
                    plain: png.clone(),
                    source_app: None,
                },
                true,
                100,
            )
            .unwrap()
            .unwrap();
        assert_eq!(s.read_payload(&id).unwrap(), png);
        assert!(s.page("", "history", 10, None).unwrap().items[0]
            .thumb_ref
            .is_some());
        assert!(s
            .preview_entry(&id, 1)
            .unwrap()
            .text
            .starts_with("data:image/png;base64,"));
    }

    #[test]
    fn duplicate_group_rename_is_rejected() {
        let (_dir, s) = fixture();
        for name in ["A", "B"] {
            s.mutate(MutateOp::CreateGroup { name: name.into() })
                .unwrap();
        }
        let g = s
            .list_groups()
            .unwrap()
            .into_iter()
            .find(|x| x.name == "B")
            .unwrap();
        assert!(s
            .mutate(MutateOp::RenameGroup {
                group_id: g.id,
                name: "A".into()
            })
            .is_err());
    }

    #[test]
    fn stale_items_expire_on_capture() {
        let (_dir, s) = fixture();
        add(&s, "expired");
        s.conn
            .lock()
            .unwrap()
            .execute(
                "UPDATE entries SET copied_at=datetime('now','-30 days')",
                [],
            )
            .unwrap();
        add(&s, "fresh");
        assert_eq!(s.stats().unwrap().entry_count, 1);
    }
    #[test]
    fn all_favorites_protect_existing_history() {
        let (_dir, s) = fixture();
        let id = add(&s, "saved");
        s.mutate(MutateOp::ToggleFavorite {
            entry_ids: vec![id],
        })
        .unwrap();
        let payload = StoredPayload {
            kind: EntryKind::PlainText,
            plain: b"other".to_vec(),
            source_app: None,
        };
        assert!(s.insert_capture(payload, true, 1).is_err());
        assert_eq!(s.stats().unwrap().favorite_count, 1);
    }
}
