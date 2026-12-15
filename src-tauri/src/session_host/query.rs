use std::path::Path;

use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::identity;
use super::jsonl;
use super::model::{
    clamp_limit, resume_command, HistoryMessage, ScanReport, SessionCapabilities, SessionListItem,
    SessionListPage, SessionListQuery, SessionReadPage, SessionReadQuery, SessionSort, SourceError,
    LIST_DEFAULT, LIST_MAX, READ_DEFAULT, READ_MAX, RUNTIME_UNKNOWN,
};
use super::parse::{self, history_from_record};
use super::registry::{self, Locator};
use super::scan;
use crate::errors::AppError;

#[derive(Serialize, Deserialize)]
struct ListCursor {
    updated_at: String,
    agent: String,
    native_session_id: String,
    namespace: String,
}

/// `map_list_item` 按这里的列序取值。
const SELECT_ITEM: &str =
    "SELECT device_id, agent, native_session_id, namespace, title, title_source, project, cwd,
            created_at, updated_at, last_message_summary, locator_json, read_status,
            source_availability, last_error, native_history_status, native_status_source,
            conflict, message_count, bad_line_count
     FROM session_host_sessions";

pub fn list_page(
    conn: &Connection,
    data_dir: &Path,
    query: SessionListQuery,
) -> Result<SessionListPage, AppError> {
    let device_id = identity::device_id(conn, data_dir)?;
    let limit = clamp_limit(query.limit, LIST_DEFAULT, LIST_MAX);
    let cursor = match query.cursor.as_deref() {
        Some(value) if !value.is_empty() => Some(decode_cursor(value)?),
        _ => None,
    };
    let agent = blank_as_none(query.agent.as_deref());
    let project = blank_as_none(query.project.as_deref());
    let search = blank_as_none(query.search.as_deref()).map(|value| like_pattern(&value));
    let has_cursor = if cursor.is_some() { 1 } else { 0 };
    let cursor_updated = cursor
        .as_ref()
        .map(|item| item.updated_at.clone())
        .unwrap_or_default();
    let cursor_agent = cursor
        .as_ref()
        .map(|item| item.agent.clone())
        .unwrap_or_default();
    let cursor_id = cursor
        .as_ref()
        .map(|item| item.native_session_id.clone())
        .unwrap_or_default();
    let cursor_namespace = cursor
        .as_ref()
        .map(|item| item.namespace.clone())
        .unwrap_or_default();
    let mut stmt = conn.prepare(&format!(
        "{SELECT_ITEM}
         WHERE device_id = ?1
           AND (?2 = '' OR agent = ?2)
           AND (?3 = '' OR project = ?3)
           AND (?4 = '' OR title LIKE ?5 ESCAPE '\\' OR IFNULL(last_message_summary, '') LIKE ?5 ESCAPE '\\')
           AND (
                ?6 = 0
                OR COALESCE(updated_at, '') < ?7
                OR (COALESCE(updated_at, '') = ?7 AND agent > ?8)
                OR (COALESCE(updated_at, '') = ?7 AND agent = ?8 AND native_session_id > ?9)
                OR (COALESCE(updated_at, '') = ?7 AND agent = ?8 AND native_session_id = ?9 AND namespace > ?10)
           )
         ORDER BY COALESCE(updated_at, '') DESC, agent ASC, native_session_id ASC, namespace ASC
         LIMIT ?11"
    ))?;
    let rows = stmt.query_map(
        params![
            device_id,
            agent.unwrap_or_default(),
            project.unwrap_or_default(),
            if search.is_some() { "1" } else { "" },
            search.unwrap_or_default(),
            has_cursor,
            cursor_updated,
            cursor_agent,
            cursor_id,
            cursor_namespace,
            i64::from(limit) + 1,
        ],
        map_list_item,
    )?;
    let mut items = Vec::new();
    for row in rows {
        items.push(row?);
    }
    let next_cursor = if items.len() > limit as usize {
        items.pop();
        items.last().map(encode_cursor)
    } else {
        None
    };
    let controller = super::leveler_control::shared();
    controller.stamp_list(&mut items);
    let attention = controller.attention();
    Ok(SessionListPage {
        device_id,
        items,
        next_cursor,
        sort: SessionSort::UpdatedAtDesc,
        attention_total: attention.len() as u32,
        attention,
        scan: scan::read_scan_row(conn)?,
        source_errors: source_errors(conn)?,
    })
}

/// 按身份取一条会话，不受筛选和分页影响。深链和待处理提醒指向的会话可能不在已加载的那几页里。
/// 还没进索引（例如刚新建）时返回空。
pub fn find_item(
    conn: &Connection,
    data_dir: &Path,
    agent: &str,
    native_session_id: &str,
    namespace: &str,
) -> Result<Option<SessionListItem>, AppError> {
    let device_id = identity::device_id(conn, data_dir)?;
    let mut item = conn
        .query_row(
            &format!(
                "{SELECT_ITEM}
                 WHERE device_id = ?1 AND agent = ?2 AND native_session_id = ?3 AND namespace = ?4"
            ),
            params![device_id, agent, native_session_id, namespace],
            map_list_item,
        )
        .optional()?;
    if let Some(item) = item.as_mut() {
        super::leveler_control::shared().stamp_list(std::slice::from_mut(item));
    }
    Ok(item)
}

pub fn projects(conn: &Connection, data_dir: &Path) -> Result<Vec<String>, AppError> {
    let device_id = identity::device_id(conn, data_dir)?;
    let mut stmt = conn.prepare(
        "SELECT DISTINCT project FROM session_host_sessions
         WHERE device_id = ?1 AND project != ''
         ORDER BY project
         LIMIT 200",
    )?;
    let rows = stmt.query_map(params![device_id], |row| row.get::<_, String>(0))?;
    let mut projects = Vec::new();
    for row in rows {
        projects.push(row?);
    }
    Ok(projects)
}

pub fn scan_status(conn: &Connection) -> Result<ScanReport, AppError> {
    scan::read_scan_row(conn)
}

pub fn read_page(
    conn: &Connection,
    data_dir: &Path,
    query: SessionReadQuery,
) -> Result<SessionReadPage, AppError> {
    let device_id = identity::device_id(conn, data_dir)?;
    if query.device_id.as_ref().is_some_and(|id| id != &device_id) {
        return Err(AppError::not_found("session", &query.native_session_id));
    }
    if query.agent.is_empty() || query.native_session_id.is_empty() || query.namespace.is_empty() {
        return Err(AppError::validation("session identity is incomplete"));
    }
    let Some(stored) = registry::load_session(
        conn,
        &device_id,
        &query.agent,
        &query.native_session_id,
        &query.namespace,
    )?
    else {
        return Err(AppError::not_found("session", &query.native_session_id));
    };
    let limit = clamp_limit(query.limit, READ_DEFAULT, READ_MAX);
    let cursor = match query.cursor.as_deref() {
        Some(value) if !value.is_empty() => Some(parse_order(value)?),
        _ => None,
    };
    if stored.source_availability != "available" || stored.locator.path.is_empty() {
        return Ok(empty_read(
            &device_id,
            &stored,
            stored
                .last_error
                .clone()
                .or_else(|| Some(stored.source_availability.clone())),
        ));
    }
    if !Path::new(&stored.locator.path).exists() {
        let mut page = empty_read(&device_id, &stored, Some("source file is gone".into()));
        page.source_availability = "missing".into();
        page.read_status = "missing".into();
        return Ok(page);
    }
    match stored.agent.as_str() {
        "codeleveler" => read_codeleveler(&device_id, &stored, cursor, limit),
        "claude-code" | "codex" => read_jsonl(conn, &device_id, &stored, cursor, limit),
        _ => Ok(empty_read(
            &device_id,
            &stored,
            Some("unsupported agent".into()),
        )),
    }
}

fn read_jsonl(
    conn: &Connection,
    device_id: &str,
    stored: &registry::StoredSession,
    cursor: Option<i64>,
    limit: u32,
) -> Result<SessionReadPage, AppError> {
    let mut stmt = conn.prepare(
        "SELECT seq, native_message_id, role, kind, created_at, byte_offset, byte_len, tool_name
         FROM session_host_messages
         WHERE device_id = ?1 AND agent = ?2 AND native_session_id = ?3 AND namespace = ?4
           AND (?5 IS NULL OR seq < ?5)
         ORDER BY seq DESC
         LIMIT ?6",
    )?;
    let rows = stmt.query_map(
        params![
            stored.device_id,
            stored.agent,
            stored.native_session_id,
            stored.namespace,
            cursor,
            i64::from(limit),
        ],
        |row| {
            Ok(IndexedSpan {
                seq: row.get(0)?,
                native_id: row.get(1)?,
                role: row.get(2)?,
                kind: row.get(3)?,
                created_at: row.get(4)?,
                byte_offset: row.get(5)?,
                byte_len: row.get(6)?,
                tool_name: row.get(7)?,
            })
        },
    )?;
    let mut spans = Vec::new();
    for row in rows {
        spans.push(row?);
    }
    spans.reverse();
    let mut messages = Vec::new();
    let mut failures = 0_u32;
    for span in &spans {
        match message_from_span(&stored.agent, &stored.locator.path, span) {
            Ok(message) => messages.push(message),
            Err(_) => {
                failures += 1;
                messages.push(HistoryMessage {
                    id: span.native_id.clone(),
                    role: span.role.clone(),
                    kind: span.kind.clone(),
                    text: String::new(),
                    text_truncated: false,
                    tool_name: span.tool_name.clone(),
                    tool_detail: None,
                    tool_detail_truncated: false,
                    created_at: span.created_at.clone(),
                    auxiliary: span.role == "system",
                });
            }
        }
    }
    let older_cursor = older_jsonl_cursor(conn, stored, spans.first().map(|span| span.seq))?;
    let mut error = stored.last_error.clone();
    if failures > 0 {
        error = Some(format!("{failures} history line(s) could not be read"));
    }
    Ok(finish_read(SessionReadPage {
        device_id: device_id.to_string(),
        agent: stored.agent.clone(),
        native_session_id: stored.native_session_id.clone(),
        namespace: stored.namespace.clone(),
        messages,
        older_cursor,
        read_status: if failures > 0 {
            "partial".into()
        } else {
            stored.read_status.clone()
        },
        source_availability: stored.source_availability.clone(),
        error,
        native_history_status: stored.native_history_status.clone(),
        native_status_source: stored.native_status_source.clone(),
        runtime_status: RUNTIME_UNKNOWN.into(),
        runtime_verified: false,
    }))
}

fn finish_read(mut page: SessionReadPage) -> SessionReadPage {
    super::leveler_control::shared().stamp_read(&mut page);
    page
}

fn older_jsonl_cursor(
    conn: &Connection,
    stored: &registry::StoredSession,
    oldest_seq: Option<i64>,
) -> Result<Option<String>, AppError> {
    let Some(oldest_seq) = oldest_seq else {
        return Ok(None);
    };
    let older: i64 = conn.query_row(
        "SELECT COUNT(*) FROM session_host_messages
         WHERE device_id = ?1 AND agent = ?2 AND native_session_id = ?3 AND namespace = ?4
           AND seq < ?5",
        params![
            stored.device_id,
            stored.agent,
            stored.native_session_id,
            stored.namespace,
            oldest_seq,
        ],
        |row| row.get(0),
    )?;
    if older > 0 {
        Ok(Some(oldest_seq.to_string()))
    } else {
        Ok(None)
    }
}

struct IndexedSpan {
    seq: i64,
    native_id: String,
    role: String,
    kind: String,
    created_at: Option<String>,
    byte_offset: Option<i64>,
    byte_len: Option<i64>,
    tool_name: Option<String>,
}

fn message_from_span(
    agent: &str,
    path: &str,
    span: &IndexedSpan,
) -> Result<HistoryMessage, String> {
    let offset = span.byte_offset.unwrap_or(0);
    let len = span.byte_len.unwrap_or(0);
    if offset < 0 || len < 0 {
        return Err("invalid span".into());
    }
    let text = jsonl::read_span(Path::new(path), offset as u64, len as u64)?;
    let value: Value = serde_json::from_str(text.trim()).map_err(|_| "history line is not json")?;
    let record = match agent {
        "claude-code" => parse::parse_claude_line(&value, &span.native_id),
        "codex" => parse::parse_codex_line(&value, &span.native_id).record,
        _ => None,
    };
    let Some(record) = record else {
        return Err("history record could not be displayed".into());
    };
    Ok(history_from_record(&record))
}

fn read_codeleveler(
    device_id: &str,
    stored: &registry::StoredSession,
    cursor: Option<i64>,
    limit: u32,
) -> Result<SessionReadPage, AppError> {
    let opened = match super::codeleveler::open_readonly(Path::new(&stored.locator.path)) {
        Ok(connection) => connection,
        Err(failure) => {
            return Ok(finish_read(SessionReadPage {
                device_id: device_id.to_string(),
                agent: stored.agent.clone(),
                native_session_id: stored.native_session_id.clone(),
                namespace: stored.namespace.clone(),
                messages: Vec::new(),
                older_cursor: None,
                read_status: "unreadable".into(),
                source_availability: failure.availability,
                error: Some(failure.message),
                native_history_status: stored.native_history_status.clone(),
                native_status_source: stored.native_status_source.clone(),
                runtime_status: RUNTIME_UNKNOWN.into(),
                runtime_verified: false,
            }));
        }
    };
    let columns = sqlite_columns(&opened, "session_messages")?;
    if !columns.contains("id")
        || !columns.contains("ordinal")
        || !columns.contains("payload")
        || !columns.contains("session_id")
    {
        let mut page = empty_read(
            device_id,
            stored,
            Some("unsupported schema: session_messages is missing required columns".into()),
        );
        page.source_availability = "unsupported_schema".into();
        return Ok(page);
    }
    let created = if columns.contains("created_at") {
        "created_at"
    } else {
        "NULL"
    };
    let sql = format!(
        "SELECT id, ordinal, payload, {created}
         FROM session_messages
         WHERE session_id = ?1 AND (?2 IS NULL OR ordinal < ?2)
         ORDER BY ordinal DESC
         LIMIT ?3"
    );
    let mut stmt = opened.prepare(&sql)?;
    let rows = stmt.query_map(
        params![stored.native_session_id, cursor, i64::from(limit)],
        |row| {
            Ok((
                sqlite_i64(row, 0)?,
                sqlite_i64(row, 1)?,
                row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                row.get::<_, Option<String>>(3)?,
            ))
        },
    )?;
    let mut parsed = Vec::new();
    for row in rows {
        let (id, ordinal, payload, created_at) = row?;
        parsed.push((
            ordinal,
            parse::parse_codeleveler_payload(id, &payload, created_at),
        ));
    }
    parsed.reverse();
    let oldest = parsed.first().map(|(ordinal, _)| *ordinal);
    let messages = parsed
        .iter()
        .map(|(_, record)| history_from_record(record))
        .collect();
    let older_cursor = if let Some(oldest) = oldest {
        let older: i64 = opened.query_row(
            "SELECT COUNT(*) FROM session_messages WHERE session_id = ?1 AND ordinal < ?2",
            params![stored.native_session_id, oldest],
            |row| row.get(0),
        )?;
        if older > 0 {
            Some(oldest.to_string())
        } else {
            None
        }
    } else {
        None
    };
    Ok(finish_read(SessionReadPage {
        device_id: device_id.to_string(),
        agent: stored.agent.clone(),
        native_session_id: stored.native_session_id.clone(),
        namespace: stored.namespace.clone(),
        messages,
        older_cursor,
        read_status: stored.read_status.clone(),
        source_availability: stored.source_availability.clone(),
        error: stored.last_error.clone(),
        native_history_status: stored.native_history_status.clone(),
        native_status_source: stored.native_status_source.clone(),
        runtime_status: RUNTIME_UNKNOWN.into(),
        runtime_verified: false,
    }))
}

fn sqlite_columns(
    conn: &Connection,
    table: &str,
) -> Result<std::collections::HashSet<String>, AppError> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
    let rows = stmt.query_map(params![table], |row| row.get::<_, String>(0))?;
    let mut names = std::collections::HashSet::new();
    for row in rows {
        names.insert(row?);
    }
    Ok(names)
}

fn sqlite_i64(row: &rusqlite::Row<'_>, index: usize) -> rusqlite::Result<i64> {
    match row.get_ref(index)? {
        rusqlite::types::ValueRef::Integer(value) => Ok(value),
        rusqlite::types::ValueRef::Text(value) => {
            let text = String::from_utf8_lossy(value);
            Ok(text.parse::<i64>().unwrap_or(0))
        }
        _ => Ok(0),
    }
}

fn empty_read(
    device_id: &str,
    stored: &registry::StoredSession,
    error: Option<String>,
) -> SessionReadPage {
    let availability = if stored.source_availability == "available" && error.is_some() {
        "unreadable".to_string()
    } else {
        stored.source_availability.clone()
    };
    finish_read(SessionReadPage {
        device_id: device_id.to_string(),
        agent: stored.agent.clone(),
        native_session_id: stored.native_session_id.clone(),
        namespace: stored.namespace.clone(),
        messages: Vec::new(),
        older_cursor: None,
        read_status: if error.is_some() {
            "unreadable".into()
        } else {
            stored.read_status.clone()
        },
        source_availability: availability,
        error,
        native_history_status: stored.native_history_status.clone(),
        native_status_source: stored.native_status_source.clone(),
        runtime_status: RUNTIME_UNKNOWN.into(),
        runtime_verified: false,
    })
}

fn map_list_item(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionListItem> {
    let agent: String = row.get(1)?;
    let locator_json: String = row.get(11)?;
    let source_path = serde_json::from_str::<Locator>(&locator_json)
        .map(|locator| locator.path)
        .unwrap_or_default();
    let native_session_id: String = row.get(2)?;
    Ok(SessionListItem {
        device_id: row.get(0)?,
        agent: agent.clone(),
        resume_command: resume_command(&agent, &native_session_id),
        attention: Vec::new(),
        native_session_id,
        namespace: row.get(3)?,
        title: row.get(4)?,
        title_source: row.get(5)?,
        project: row.get(6)?,
        cwd: row.get(7)?,
        created_at: row.get(8)?,
        updated_at: row.get(9)?,
        last_message_summary: row.get(10)?,
        read_status: row.get(12)?,
        source_availability: row.get(13)?,
        last_error: row.get(14)?,
        native_history_status: row.get(15)?,
        native_status_source: row.get(16)?,
        runtime_status: RUNTIME_UNKNOWN.into(),
        runtime_verified: false,
        conflict: row.get::<_, i64>(17)? != 0,
        source_path,
        message_count: row.get(18)?,
        bad_line_count: row.get(19)?,
        capabilities: SessionCapabilities::for_agent(&agent),
    })
}

fn source_errors(conn: &Connection) -> Result<Vec<SourceError>, AppError> {
    scan::read_scan_row(conn).map(|report| report.source_errors)
}

fn encode_cursor(item: &SessionListItem) -> String {
    serde_json::to_string(&ListCursor {
        updated_at: item.updated_at.clone().unwrap_or_default(),
        agent: item.agent.clone(),
        native_session_id: item.native_session_id.clone(),
        namespace: item.namespace.clone(),
    })
    .unwrap_or_default()
}

fn decode_cursor(value: &str) -> Result<ListCursor, AppError> {
    serde_json::from_str(value).map_err(|_| AppError::validation("session list cursor is invalid"))
}

fn parse_order(value: &str) -> Result<i64, AppError> {
    value
        .parse::<i64>()
        .map_err(|_| AppError::validation("history cursor is invalid"))
}

fn blank_as_none(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(str::to_string)
}

fn like_pattern(search: &str) -> String {
    let mut pattern = String::from('%');
    for ch in search.chars().take(200) {
        if matches!(ch, '%' | '_' | '\\') {
            pattern.push('\\');
        }
        pattern.push(ch);
    }
    pattern.push('%');
    pattern
}
