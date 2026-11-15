use std::collections::HashSet;
use std::fs::File;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::Duration;

use rusqlite::{params, Connection, OpenFlags};

use super::model::{one_line, AgentScanNote, SourceError, SUMMARY_MAX};
use super::parse::{parse_codeleveler_payload, title_from_text};
use super::registry::{self, Locator, MessageWrite, SessionUpsert};
use crate::errors::AppError;

const AGENT: &str = "codeleveler";

pub fn scan(
    conn: &Connection,
    device_id: &str,
    home: &Path,
    notes: &mut Vec<AgentScanNote>,
    errors: &mut Vec<SourceError>,
) -> Result<i64, AppError> {
    if !home.exists() {
        notes.push(absent(home, "CodeLeveler home is not present"));
        registry::put_source(
            conn,
            &source_key(home),
            AGENT,
            "absent",
            Some("home directory is not present"),
            &home.display().to_string(),
        )?;
        return Ok(0);
    }
    notes.push(AgentScanNote {
        agent: AGENT.into(),
        availability: "available".into(),
        root: home.display().to_string(),
        message: None,
    });
    let mut seen = 0_i64;
    for database in databases(home) {
        match scan_database(conn, device_id, home, &database, errors) {
            Ok(count) => seen += count,
            Err(error) => record_database_failure(conn, device_id, &database.1, &error, errors)?,
        }
    }
    Ok(seen)
}

fn record_database_failure(
    conn: &Connection,
    device_id: &str,
    path: &Path,
    error: &AppError,
    errors: &mut Vec<SourceError>,
) -> Result<(), AppError> {
    let path_text = path.display().to_string();
    let message = error.to_string();
    errors.push(SourceError {
        agent: AGENT.into(),
        path: path_text.clone(),
        availability: "unreadable".into(),
        message: message.clone(),
    });
    registry::put_source(
        conn,
        &source_key(path),
        AGENT,
        "unreadable",
        Some(&message),
        &path_text,
    )?;
    registry::mark_path_state(
        conn,
        device_id,
        &path_text,
        "unreadable",
        "unreadable",
        &message,
    )
}

fn absent(home: &Path, message: &str) -> AgentScanNote {
    AgentScanNote {
        agent: AGENT.into(),
        availability: "absent".into(),
        root: home.display().to_string(),
        message: Some(message.into()),
    }
}

fn databases(home: &Path) -> Vec<(String, PathBuf)> {
    let mut found = Vec::new();
    let projects = home.join("state").join("projects");
    if let Ok(entries) = std::fs::read_dir(&projects) {
        for entry in entries.flatten() {
            let path = entry.path();
            if !path.is_dir() {
                continue;
            }
            let database = path.join("sessions.db");
            if database.is_file() {
                let slug = entry.file_name().to_string_lossy().to_string();
                found.push((slug, database));
            }
        }
    }
    let no_workspace = home.join("state").join("no-workspace").join("sessions.db");
    if no_workspace.is_file() {
        found.push(("no-workspace".into(), no_workspace));
    }
    found
}

fn scan_database(
    conn: &Connection,
    device_id: &str,
    home: &Path,
    database: &(String, PathBuf),
    errors: &mut Vec<SourceError>,
) -> Result<i64, AppError> {
    let (slug, path) = database;
    let namespace = namespace_for(home, slug);
    let key = source_key(path);
    let opened = match open_readonly(path) {
        Ok(connection) => connection,
        Err(failure) => {
            errors.push(SourceError {
                agent: AGENT.into(),
                path: path.display().to_string(),
                availability: failure.availability.clone(),
                message: failure.message.clone(),
            });
            registry::put_source(
                conn,
                &key,
                AGENT,
                &failure.availability,
                Some(&failure.message),
                &path.display().to_string(),
            )?;
            registry::mark_path_state(
                conn,
                device_id,
                &path.display().to_string(),
                &failure.availability,
                "unreadable",
                &failure.message,
            )?;
            return Ok(0);
        }
    };
    let columns = table_columns(&opened, "sessions")?;
    if !columns.contains("id") {
        let message = "unsupported schema: sessions.id is missing";
        errors.push(SourceError {
            agent: AGENT.into(),
            path: path.display().to_string(),
            availability: "unsupported_schema".into(),
            message: message.into(),
        });
        registry::put_source(
            conn,
            &key,
            AGENT,
            "unsupported_schema",
            Some(message),
            &path.display().to_string(),
        )?;
        registry::mark_path_state(
            conn,
            device_id,
            &path.display().to_string(),
            "unsupported_schema",
            "unreadable",
            message,
        )?;
        return Ok(0);
    }
    let schema_version = schema_version(&opened)?;
    let cwd = repository_root(path);
    let message_columns = table_columns(&opened, "session_messages")?;
    let has_messages = message_columns.contains("session_id")
        && message_columns.contains("ordinal")
        && message_columns.contains("payload");
    let select = format!(
        "SELECT {id}, {goal}, {status}, {repository}, {created}, {updated}, {collaboration}, {state}
         FROM sessions",
        id = "id",
        goal = project(&columns, "goal"),
        status = project(&columns, "status"),
        repository = project(&columns, "repository"),
        created = project(&columns, "created_at"),
        updated = project(&columns, "updated_at"),
        collaboration = project(&columns, "collaboration"),
        state = project(&columns, "state"),
    );
    let mut stmt = opened.prepare(&select)?;
    let rows = stmt.query_map([], |row| {
        Ok(SessionMeta {
            id: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
            goal: row.get(1)?,
            status: row.get(2)?,
            repository: row.get(3)?,
            created_at: row.get(4)?,
            updated_at: row.get(5)?,
            collaboration: row.get(6)?,
            state: row.get(7)?,
        })
    })?;
    let mut seen_ids = HashSet::new();
    let mut count = 0_i64;
    let fingerprint = fingerprint(path);
    for row in rows {
        let meta = row?;
        if meta.id.is_empty() {
            continue;
        }
        seen_ids.insert(meta.id.clone());
        let project_path = cwd
            .clone()
            .or(meta.repository.clone())
            .filter(|item| !item.is_empty())
            .unwrap_or_else(|| "unknown".into());
        let (message_count, max_id, summary) = if has_messages {
            message_facts(&opened, &meta.id)?
        } else {
            (0, 0, None)
        };
        let (title, title_source) = match title_from_text(meta.goal.as_deref().unwrap_or("")) {
            Some(title) => (title, "goal".to_string()),
            None => match summary.as_deref().and_then(|text| title_from_text(text)) {
                Some(title) => (title, "first_user".into()),
                None => ("unknown".into(), "unknown".into()),
            },
        };
        let status = meta
            .status
            .filter(|item| !item.is_empty())
            .unwrap_or_else(|| "unknown".into());
        let native = serde_json::json!({
            "collaboration": meta.collaboration,
            "state": meta.state,
            "schema_version": schema_version,
        });
        registry::upsert(
            conn,
            SessionUpsert {
                device_id,
                agent: AGENT,
                native_session_id: &meta.id,
                namespace: &namespace,
                title,
                title_source,
                project: project_path.clone(),
                cwd: project_path,
                created_at: meta.created_at,
                updated_at: meta.updated_at.clone(),
                summary: summary.map(|text| one_line(&text, SUMMARY_MAX)),
                locator: Locator {
                    kind: "sqlite".into(),
                    path: path.display().to_string(),
                    fingerprint: fingerprint.clone(),
                    schema_version: schema_version.clone(),
                },
                read_status: "readable".into(),
                source_availability: "available".into(),
                last_error: None,
                native_history_status: status,
                native_status_source: "sessions.status".into(),
                native_json: native.to_string(),
                inode: file_inode(path),
                file_size: file_len(path),
                mtime_ns: None,
                byte_offset: max_id,
                tail_held: false,
                schema_version: schema_version.clone(),
                bad_line_count: 0,
                message_count,
                history_origin: Some("sqlite".into()),
                messages: MessageWrite::Unchanged,
            },
        )?;
        count += 1;
    }
    registry::mark_sqlite_rows_missing(conn, device_id, &path.display().to_string(), &seen_ids)?;
    registry::put_source(
        conn,
        &key,
        AGENT,
        "available",
        None,
        &path.display().to_string(),
    )?;
    Ok(count)
}

struct SessionMeta {
    id: String,
    goal: Option<String>,
    status: Option<String>,
    repository: Option<String>,
    created_at: Option<String>,
    updated_at: Option<String>,
    collaboration: Option<String>,
    state: Option<String>,
}

fn message_facts(
    conn: &Connection,
    session_id: &str,
) -> Result<(i64, i64, Option<String>), AppError> {
    let (count, max_id): (i64, i64) = conn.query_row(
        "SELECT COUNT(*), COALESCE(MAX(id), 0) FROM session_messages WHERE session_id = ?1",
        params![session_id],
        |row| Ok((row.get(0)?, row.get(1)?)),
    )?;
    let mut stmt = conn.prepare(
        "SELECT id, payload FROM session_messages WHERE session_id = ?1 ORDER BY ordinal DESC LIMIT 8",
    )?;
    let rows = stmt.query_map(params![session_id], |row| {
        Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
    })?;
    let mut summary = None;
    for row in rows {
        let (id, payload) = row?;
        let parsed = parse_codeleveler_payload(id, &payload, None);
        if matches!(parsed.role.as_str(), "user" | "assistant") && !parsed.text.is_empty() {
            summary = Some(parsed.text);
            break;
        }
    }
    Ok((count, max_id, summary))
}

fn project(columns: &HashSet<String>, name: &str) -> String {
    if columns.contains(name) {
        name.to_string()
    } else {
        "NULL".to_string()
    }
}

fn table_columns(conn: &Connection, table: &str) -> Result<HashSet<String>, AppError> {
    let mut stmt = conn.prepare("SELECT name FROM pragma_table_info(?1)")?;
    let rows = stmt.query_map(params![table], |row| row.get::<_, String>(0))?;
    let mut names = HashSet::new();
    for row in rows {
        names.insert(row?);
    }
    Ok(names)
}

fn schema_version(conn: &Connection) -> Result<Option<String>, AppError> {
    let exists: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name = '_sqlx_migrations'",
        [],
        |row| row.get(0),
    )?;
    if exists == 0 {
        return Ok(None);
    }
    let version: Option<i64> =
        conn.query_row("SELECT MAX(version) FROM _sqlx_migrations", [], |row| {
            row.get(0)
        })?;
    Ok(version.map(|value| value.to_string()))
}

fn repository_root(database: &Path) -> Option<String> {
    let path = database.parent()?.join(".repository-root");
    let mut file = File::open(path).ok()?;
    let mut text = String::new();
    file.read_to_string(&mut text).ok()?;
    let text = text.trim();
    if text.is_empty() {
        None
    } else {
        Some(text.to_string())
    }
}

pub(super) struct OpenFailure {
    pub availability: String,
    pub message: String,
}

pub(super) fn open_readonly(path: &Path) -> Result<Connection, OpenFailure> {
    if let Err(error) = File::open(path) {
        return Err(classify_io(error));
    }
    // WAL 库缺少 -wal 时，SQLite 会在旁边新建空文件才能打开。那是在改用户目录。
    // 这种库记为 unreadable，不另找打开方式。
    if wal_sidecar_missing(path) {
        return Err(OpenFailure {
            availability: "unreadable".into(),
            message: "SQLite is in WAL mode and the -wal file is absent".into(),
        });
    }
    // file: URI mode=ro。打开失败就记为 unreadable。
    let conn = Connection::open_with_flags(
        readonly_uri(path),
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_URI,
    )
    .map_err(sqlite_failure)?;
    conn.busy_timeout(Duration::from_millis(1500)).ok();
    // 非数据库文件往往要到第一次读才失败。在这里探明，避免一次查询错误中断同目录的其他库。
    conn.execute_batch("PRAGMA query_only = ON;")
        .map_err(sqlite_failure)?;
    conn.query_row("SELECT COUNT(*) FROM sqlite_master", [], |row| {
        row.get::<_, i64>(0)
    })
    .map_err(sqlite_failure)?;
    Ok(conn)
}

fn wal_sidecar_missing(path: &Path) -> bool {
    if sibling(path, "-wal").is_file() {
        return false;
    }
    let mut file = match File::open(path) {
        Ok(file) => file,
        Err(_) => return false,
    };
    let mut header = [0_u8; 20];
    if file.read_exact(&mut header).is_err() {
        return false;
    }
    header.starts_with(b"SQLite format 3\0") && header[18] == 2
}

fn readonly_uri(path: &Path) -> String {
    let text = path.to_string_lossy();
    let mut encoded = String::from("file://");
    for byte in text.as_bytes() {
        match *byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b':' | b'-' | b'.' | b'_' | b'~' => {
                encoded.push(*byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded.push_str("?mode=ro");
    encoded
}

fn sqlite_failure(error: rusqlite::Error) -> OpenFailure {
    OpenFailure {
        availability: "unreadable".into(),
        message: error.to_string(),
    }
}

fn classify_io(error: std::io::Error) -> OpenFailure {
    let availability = if error.kind() == std::io::ErrorKind::PermissionDenied {
        "permission_denied"
    } else {
        "unreadable"
    };
    OpenFailure {
        availability: availability.into(),
        message: error.to_string(),
    }
}

fn namespace_for(home: &Path, slug: &str) -> String {
    format!("{}:{slug}", canonical(home))
}

fn canonical(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .display()
        .to_string()
}

fn source_key(path: &Path) -> String {
    format!("{AGENT}:{}", path.display())
}

fn fingerprint(path: &Path) -> String {
    let main = stat(path);
    let wal = stat(&sibling(path, "-wal"));
    let shm = stat(&sibling(path, "-shm"));
    format!("{main}|{wal}|{shm}")
}

fn sibling(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn stat(path: &Path) -> String {
    let Ok(meta) = std::fs::metadata(path) else {
        return "missing".into();
    };
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|time| time.as_nanos())
        .unwrap_or(0);
    format!("{}:{}:{modified}", inode_of(&meta), meta.len())
}

fn file_inode(path: &Path) -> Option<String> {
    std::fs::metadata(path)
        .ok()
        .map(|meta| inode_of(&meta).to_string())
}

fn file_len(path: &Path) -> Option<i64> {
    std::fs::metadata(path).ok().map(|meta| meta.len() as i64)
}

fn inode_of(meta: &std::fs::Metadata) -> u64 {
    #[cfg(unix)]
    {
        std::os::unix::fs::MetadataExt::ino(meta)
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        0
    }
}
