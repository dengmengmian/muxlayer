use std::collections::HashSet;
use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};

use super::model::{clip_error, SessionCapabilities, RUNTIME_UNKNOWN};
use crate::errors::AppError;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Locator {
    pub kind: String,
    pub path: String,
    pub fingerprint: String,
    pub schema_version: Option<String>,
}

#[derive(Debug, Clone)]
pub struct IndexedMessage {
    pub native_message_id: String,
    pub role: String,
    pub kind: String,
    pub created_at: Option<String>,
    pub byte_offset: i64,
    pub byte_len: i64,
    pub tool_name: Option<String>,
}

pub enum MessageWrite {
    Unchanged,
    Replace(Vec<IndexedMessage>),
    Append(Vec<IndexedMessage>),
}

pub struct SessionUpsert<'a> {
    pub device_id: &'a str,
    pub agent: &'a str,
    pub native_session_id: &'a str,
    pub namespace: &'a str,
    pub title: String,
    pub title_source: String,
    pub project: String,
    pub cwd: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub summary: Option<String>,
    pub locator: Locator,
    pub read_status: String,
    pub source_availability: String,
    pub last_error: Option<String>,
    pub native_history_status: String,
    pub native_status_source: String,
    pub native_json: String,
    pub inode: Option<String>,
    pub file_size: Option<i64>,
    pub mtime_ns: Option<i64>,
    pub byte_offset: i64,
    pub tail_held: bool,
    pub schema_version: Option<String>,
    pub bad_line_count: i64,
    pub message_count: i64,
    pub history_origin: Option<String>,
    pub messages: MessageWrite,
}

pub enum UpsertOutcome {
    Stored,
    Conflict,
}

#[derive(Debug, Clone)]
pub struct StoredSession {
    pub device_id: String,
    pub agent: String,
    pub native_session_id: String,
    pub namespace: String,
    pub title: String,
    pub title_source: String,
    pub project: String,
    pub cwd: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub summary: Option<String>,
    pub locator: Locator,
    pub read_status: String,
    pub source_availability: String,
    pub last_error: Option<String>,
    pub native_history_status: String,
    pub native_status_source: String,
    #[allow(dead_code)]
    pub conflict: bool,
    pub message_count: i64,
    pub bad_line_count: i64,
    pub byte_offset: i64,
    pub tail_held: bool,
    pub history_origin: Option<String>,
    pub inode: Option<String>,
}

pub fn upsert(conn: &Connection, draft: SessionUpsert<'_>) -> Result<UpsertOutcome, AppError> {
    let tx = crate::storage::db::begin_write(conn)?;
    let existing = load_locator(
        &tx,
        draft.device_id,
        draft.agent,
        draft.native_session_id,
        draft.namespace,
    )?;
    if let Some((old_locator, old_inode)) = existing {
        if old_locator.path != draft.locator.path
            && paths_conflict(
                &old_locator.path,
                &draft.locator.path,
                old_inode.as_deref(),
                draft.inode.as_deref(),
            )
        {
            tx.execute(
                "INSERT INTO session_host_conflicts (
                    device_id, agent, native_session_id, namespace,
                    existing_locator_json, incoming_locator_json, reason, created_at
                 ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    draft.device_id,
                    draft.agent,
                    draft.native_session_id,
                    draft.namespace,
                    serde_json::to_string(&old_locator).unwrap_or_else(|_| "{}".into()),
                    serde_json::to_string(&draft.locator).unwrap_or_else(|_| "{}".into()),
                    "same native id is readable from two locations",
                    chrono::Utc::now().to_rfc3339(),
                ],
            )?;
            tx.execute(
                "UPDATE session_host_sessions SET conflict = 1, last_scan_at = ?5
                 WHERE device_id = ?1 AND agent = ?2 AND native_session_id = ?3 AND namespace = ?4",
                params![
                    draft.device_id,
                    draft.agent,
                    draft.native_session_id,
                    draft.namespace,
                    chrono::Utc::now().to_rfc3339(),
                ],
            )?;
            tx.commit()?;
            return Ok(UpsertOutcome::Conflict);
        }
    }
    let capabilities = serde_json::to_string(&SessionCapabilities::for_agent(draft.agent))
        .map_err(|err| AppError::internal(err.to_string()))?;
    let locator_json =
        serde_json::to_string(&draft.locator).map_err(|err| AppError::internal(err.to_string()))?;
    let now = chrono::Utc::now().to_rfc3339();
    tx.execute(
        "INSERT INTO session_host_sessions (
            device_id, agent, native_session_id, namespace, title, title_source, project, cwd,
            created_at, updated_at, last_message_summary, locator_json, read_status,
            source_availability, last_scan_at, last_error, native_history_status,
            native_status_source, runtime_status, runtime_verified, capabilities_json,
            native_json, inode, file_size, mtime_ns, byte_offset, tail_held, schema_version,
            bad_line_count, message_count, conflict, history_origin
         ) VALUES (
            ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8,
            ?9, ?10, ?11, ?12, ?13,
            ?14, ?15, ?16, ?17,
            ?18, ?19, 0, ?20,
            ?21, ?22, ?23, ?24, ?25, ?26, ?27,
            ?28, ?29, 0, ?30
         )
         ON CONFLICT(device_id, agent, native_session_id, namespace) DO UPDATE SET
            title = excluded.title,
            title_source = excluded.title_source,
            project = excluded.project,
            cwd = excluded.cwd,
            created_at = excluded.created_at,
            updated_at = excluded.updated_at,
            last_message_summary = excluded.last_message_summary,
            locator_json = excluded.locator_json,
            read_status = excluded.read_status,
            source_availability = excluded.source_availability,
            last_scan_at = excluded.last_scan_at,
            last_error = excluded.last_error,
            native_history_status = excluded.native_history_status,
            native_status_source = excluded.native_status_source,
            runtime_status = excluded.runtime_status,
            runtime_verified = 0,
            capabilities_json = excluded.capabilities_json,
            native_json = excluded.native_json,
            inode = excluded.inode,
            file_size = excluded.file_size,
            mtime_ns = excluded.mtime_ns,
            byte_offset = excluded.byte_offset,
            tail_held = excluded.tail_held,
            schema_version = excluded.schema_version,
            bad_line_count = excluded.bad_line_count,
            message_count = excluded.message_count,
            history_origin = excluded.history_origin",
        params![
            draft.device_id,
            draft.agent,
            draft.native_session_id,
            draft.namespace,
            draft.title,
            draft.title_source,
            draft.project,
            draft.cwd,
            draft.created_at,
            draft.updated_at,
            draft.summary,
            locator_json,
            draft.read_status,
            draft.source_availability,
            now,
            draft.last_error.as_deref().map(clip_error),
            draft.native_history_status,
            draft.native_status_source,
            RUNTIME_UNKNOWN,
            capabilities,
            draft.native_json,
            draft.inode,
            draft.file_size,
            draft.mtime_ns,
            draft.byte_offset,
            if draft.tail_held { 1 } else { 0 },
            draft.schema_version,
            draft.bad_line_count,
            draft.message_count,
            draft.history_origin,
        ],
    )?;
    match draft.messages {
        MessageWrite::Unchanged => {}
        MessageWrite::Replace(ref messages) => {
            tx.execute(
                "DELETE FROM session_host_messages
                 WHERE device_id = ?1 AND agent = ?2 AND native_session_id = ?3 AND namespace = ?4",
                params![
                    draft.device_id,
                    draft.agent,
                    draft.native_session_id,
                    draft.namespace
                ],
            )?;
            insert_messages(&tx, &draft, messages, 0)?;
        }
        MessageWrite::Append(ref messages) => {
            let start: i64 = tx
                .query_row(
                    "SELECT COALESCE(MAX(seq), -1) + 1 FROM session_host_messages
                     WHERE device_id = ?1 AND agent = ?2 AND native_session_id = ?3 AND namespace = ?4",
                    params![draft.device_id, draft.agent, draft.native_session_id, draft.namespace],
                    |row| row.get(0),
                )
                .unwrap_or(0);
            insert_messages(&tx, &draft, messages, start)?;
        }
    }
    tx.commit()?;
    Ok(UpsertOutcome::Stored)
}

fn insert_messages(
    conn: &Connection,
    draft: &SessionUpsert<'_>,
    messages: &[IndexedMessage],
    start: i64,
) -> Result<(), AppError> {
    for (offset, message) in messages.iter().enumerate() {
        conn.execute(
            "INSERT OR REPLACE INTO session_host_messages (
                device_id, agent, native_session_id, namespace, seq, native_message_id,
                role, kind, created_at, byte_offset, byte_len, tool_name
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                draft.device_id,
                draft.agent,
                draft.native_session_id,
                draft.namespace,
                start + offset as i64,
                message.native_message_id,
                message.role,
                message.kind,
                message.created_at,
                message.byte_offset,
                message.byte_len,
                message.tool_name,
            ],
        )?;
    }
    Ok(())
}

fn paths_conflict(
    old_path: &str,
    new_path: &str,
    old_inode: Option<&str>,
    new_inode: Option<&str>,
) -> bool {
    if old_path == new_path {
        return false;
    }
    let old_missing = !Path::new(old_path).exists();
    if old_missing {
        return false;
    }
    !matches!(
        (old_inode, new_inode),
        (Some(left), Some(right)) if !left.is_empty() && left != "0" && left == right
    )
}

fn load_locator(
    conn: &Connection,
    device_id: &str,
    agent: &str,
    native_session_id: &str,
    namespace: &str,
) -> Result<Option<(Locator, Option<String>)>, AppError> {
    let row = conn
        .query_row(
            "SELECT locator_json, inode FROM session_host_sessions
             WHERE device_id = ?1 AND agent = ?2 AND native_session_id = ?3 AND namespace = ?4",
            params![device_id, agent, native_session_id, namespace],
            |row| {
                let locator: String = row.get(0)?;
                let inode: Option<String> = row.get(1)?;
                Ok((locator, inode))
            },
        )
        .optional()?;
    let Some((locator, inode)) = row else {
        return Ok(None);
    };
    let parsed = serde_json::from_str(&locator).unwrap_or(Locator {
        kind: "unknown".into(),
        path: String::new(),
        fingerprint: String::new(),
        schema_version: None,
    });
    Ok(Some((parsed, inode)))
}

pub fn load_session(
    conn: &Connection,
    device_id: &str,
    agent: &str,
    native_session_id: &str,
    namespace: &str,
) -> Result<Option<StoredSession>, AppError> {
    conn.query_row(
        "SELECT device_id, agent, native_session_id, namespace, title, title_source, project, cwd,
                created_at, updated_at, last_message_summary, locator_json, read_status,
                source_availability, last_error, native_history_status, native_status_source,
                conflict, message_count, bad_line_count, byte_offset, tail_held, history_origin, inode
         FROM session_host_sessions
         WHERE device_id = ?1 AND agent = ?2 AND native_session_id = ?3 AND namespace = ?4",
        params![device_id, agent, native_session_id, namespace],
        map_session,
    )
    .optional()
    .map_err(AppError::from)
}

fn map_session(row: &rusqlite::Row<'_>) -> rusqlite::Result<StoredSession> {
    let locator_json: String = row.get(11)?;
    let locator = serde_json::from_str(&locator_json).unwrap_or(Locator {
        kind: "unknown".into(),
        path: String::new(),
        fingerprint: String::new(),
        schema_version: None,
    });
    Ok(StoredSession {
        device_id: row.get(0)?,
        agent: row.get(1)?,
        native_session_id: row.get(2)?,
        namespace: row.get(3)?,
        title: row.get(4)?,
        title_source: row.get(5)?,
        project: row.get(6)?,
        cwd: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        summary: row.get(10)?,
        locator,
        read_status: row.get(12)?,
        source_availability: row.get(13)?,
        last_error: row.get(14)?,
        native_history_status: row.get(15)?,
        native_status_source: row.get(16)?,
        conflict: row.get::<_, i64>(17)? != 0,
        message_count: row.get(18)?,
        bad_line_count: row.get(19)?,
        byte_offset: row.get(20)?,
        tail_held: row.get::<_, i64>(21)? != 0,
        history_origin: row.get(22)?,
        inode: row.get(23)?,
    })
}

pub fn mark_path_state(
    conn: &Connection,
    device_id: &str,
    path: &str,
    availability: &str,
    read_status: &str,
    error: &str,
) -> Result<(), AppError> {
    let ids = session_ids_at_path(conn, device_id, path)?;
    for (agent, native_id, namespace) in ids {
        conn.execute(
            "UPDATE session_host_sessions
             SET source_availability = ?1, read_status = ?2, last_error = ?3, last_scan_at = ?4
             WHERE device_id = ?5 AND agent = ?6 AND native_session_id = ?7 AND namespace = ?8",
            params![
                availability,
                read_status,
                clip_error(error),
                chrono::Utc::now().to_rfc3339(),
                device_id,
                agent,
                native_id,
                namespace,
            ],
        )?;
    }
    Ok(())
}

pub fn mark_sqlite_rows_missing(
    conn: &Connection,
    device_id: &str,
    path: &str,
    seen: &HashSet<String>,
) -> Result<(), AppError> {
    let ids = session_ids_at_path(conn, device_id, path)?;
    for (agent, native_id, namespace) in ids {
        if seen.contains(&native_id) {
            continue;
        }
        conn.execute(
            "UPDATE session_host_sessions
             SET source_availability = 'missing', read_status = 'missing',
                 last_error = 'session row is no longer in the source database', last_scan_at = ?4
             WHERE device_id = ?1 AND agent = ?2 AND native_session_id = ?3 AND namespace = ?5",
            params![
                device_id,
                agent,
                native_id,
                chrono::Utc::now().to_rfc3339(),
                namespace,
            ],
        )?;
    }
    Ok(())
}

fn session_ids_at_path(
    conn: &Connection,
    device_id: &str,
    path: &str,
) -> Result<Vec<(String, String, String)>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT agent, native_session_id, namespace, locator_json
         FROM session_host_sessions WHERE device_id = ?1",
    )?;
    let rows = stmt.query_map(params![device_id], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, String>(3)?,
        ))
    })?;
    let mut matched = Vec::new();
    for row in rows {
        let (agent, native_id, namespace, locator_json) = row?;
        let locator_path = serde_json::from_str::<Locator>(&locator_json)
            .map(|locator| locator.path)
            .unwrap_or_default();
        if locator_path == path {
            matched.push((agent, native_id, namespace));
        }
    }
    Ok(matched)
}

pub fn mark_unseen_missing(
    conn: &Connection,
    device_id: &str,
    agent: &str,
    namespace: &str,
    seen: &HashSet<String>,
) -> Result<(), AppError> {
    let mut stmt = conn.prepare(
        "SELECT native_session_id, locator_json FROM session_host_sessions
         WHERE device_id = ?1 AND agent = ?2 AND namespace = ?3
           AND source_availability != 'missing'",
    )?;
    let rows = stmt.query_map(params![device_id, agent, namespace], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut stale = Vec::new();
    for row in rows {
        let (id, locator_json) = row?;
        if seen.contains(&id) {
            continue;
        }
        let path = serde_json::from_str::<Locator>(&locator_json)
            .map(|locator| locator.path)
            .unwrap_or_default();
        if path.is_empty() || !Path::new(&path).exists() {
            stale.push(id);
        }
    }
    for id in stale {
        conn.execute(
            "UPDATE session_host_sessions
             SET source_availability = 'missing', read_status = 'missing',
                 last_error = 'source file is gone', last_scan_at = ?4
             WHERE device_id = ?1 AND agent = ?2 AND native_session_id = ?3 AND namespace = ?5",
            params![
                device_id,
                agent,
                id,
                chrono::Utc::now().to_rfc3339(),
                namespace
            ],
        )?;
    }
    Ok(())
}

pub fn put_source(
    conn: &Connection,
    key: &str,
    agent: &str,
    availability: &str,
    error: Option<&str>,
    path: &str,
) -> Result<(), AppError> {
    conn.execute(
        "INSERT INTO session_host_sources (source_key, agent, availability, last_error, last_scan_at, path)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6)
         ON CONFLICT(source_key) DO UPDATE SET
            availability = excluded.availability,
            last_error = excluded.last_error,
            last_scan_at = excluded.last_scan_at,
            path = excluded.path",
        params![
            key,
            agent,
            availability,
            error.map(clip_error),
            chrono::Utc::now().to_rfc3339(),
            path,
        ],
    )?;
    Ok(())
}

pub fn begin_scan(conn: &Connection) -> Result<Option<String>, AppError> {
    let previous: Option<String> = conn
        .query_row(
            "SELECT status FROM session_host_scan WHERE id = 1",
            [],
            |row| row.get(0),
        )
        .optional()?;
    let previous_status = if previous.as_deref() == Some("running") {
        Some("interrupted".to_string())
    } else {
        None
    };
    let now = chrono::Utc::now().to_rfc3339();
    conn.execute(
        "INSERT INTO session_host_scan (id, status, started_at, finished_at, previous_status, error_summary, sessions_seen)
         VALUES (1, 'running', ?1, NULL, ?2, NULL, 0)
         ON CONFLICT(id) DO UPDATE SET
            status = 'running',
            started_at = excluded.started_at,
            finished_at = NULL,
            previous_status = excluded.previous_status,
            error_summary = NULL,
            sessions_seen = 0",
        params![now, previous_status],
    )?;
    Ok(previous_status)
}

pub fn finish_scan(
    conn: &Connection,
    status: &str,
    sessions_seen: i64,
    error_summary: Option<&str>,
) -> Result<(), AppError> {
    conn.execute(
        "UPDATE session_host_scan
         SET status = ?1, finished_at = ?2, error_summary = ?3, sessions_seen = ?4
         WHERE id = 1",
        params![
            status,
            chrono::Utc::now().to_rfc3339(),
            error_summary.map(clip_error),
            sessions_seen,
        ],
    )?;
    Ok(())
}

pub fn mark_other_ids_at_path_missing(
    conn: &Connection,
    device_id: &str,
    path: &str,
    keep_id: &str,
) -> Result<(), AppError> {
    let ids = session_ids_at_path(conn, device_id, path)?;
    for (agent, native_id, namespace) in ids {
        if native_id == keep_id {
            continue;
        }
        conn.execute(
            "UPDATE session_host_sessions
             SET source_availability = 'missing', read_status = 'missing',
                 last_error = 'source file now contains a different session', last_scan_at = ?4
             WHERE device_id = ?1 AND agent = ?2 AND native_session_id = ?3 AND namespace = ?5",
            params![
                device_id,
                agent,
                native_id,
                chrono::Utc::now().to_rfc3339(),
                namespace,
            ],
        )?;
    }
    Ok(())
}

pub fn indexed_message_ids(
    conn: &Connection,
    device_id: &str,
    agent: &str,
    native_session_id: &str,
    namespace: &str,
) -> Result<HashSet<String>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT native_message_id FROM session_host_messages
         WHERE device_id = ?1 AND agent = ?2 AND native_session_id = ?3 AND namespace = ?4",
    )?;
    let rows = stmt.query_map(
        params![device_id, agent, native_session_id, namespace],
        |row| row.get(0),
    )?;
    let mut ids = HashSet::new();
    for row in rows {
        ids.insert(row?);
    }
    Ok(ids)
}
