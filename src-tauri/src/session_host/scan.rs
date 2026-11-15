use std::cell::Cell;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, TryLockError};

use rusqlite::{Connection, OptionalExtension};

use super::identity;
use super::model::{AgentScanNote, ScanReport, SourceError};
use super::registry;
use crate::errors::AppError;

static SCAN_LOCK: Mutex<()> = Mutex::new(());

// 测试并行跑时不抢这把锁。生产构建始终加锁，避免手动刷新和后台扫描叠在一起。
thread_local! {
    static RESPECT_LOCK: Cell<bool> = const { Cell::new(false) };
}

pub struct ScanRoots {
    pub data_dir: PathBuf,
    pub leveler_home: Option<PathBuf>,
    pub claude_projects: Option<PathBuf>,
    pub codex_home: Option<PathBuf>,
}

pub fn scan(conn: &Connection, data_dir: &Path) -> Result<ScanReport, AppError> {
    scan_with_roots(conn, &resolve_roots(data_dir))
}

pub fn resolve_roots(data_dir: &Path) -> ScanRoots {
    let home = crate::fsutil::home_dir().ok();
    ScanRoots {
        data_dir: data_dir.to_path_buf(),
        leveler_home: env_path("LEVELER_HOME")
            .or_else(|| home.as_ref().map(|path| path.join(".leveler"))),
        claude_projects: env_path("CLAUDE_CONFIG_DIR")
            .or_else(|| home.as_ref().map(|path| path.join(".claude")))
            .map(|path| path.join("projects")),
        codex_home: env_path("CODEX_HOME")
            .or_else(|| home.as_ref().map(|path| path.join(".codex"))),
    }
}

fn env_path(key: &str) -> Option<PathBuf> {
    let value = std::env::var_os(key)?;
    if value.is_empty() {
        None
    } else {
        Some(PathBuf::from(value))
    }
}

pub fn scan_with_roots(conn: &Connection, roots: &ScanRoots) -> Result<ScanReport, AppError> {
    if !lock_respected() {
        return scan_locked(conn, roots);
    }
    let _guard = match SCAN_LOCK.try_lock() {
        Ok(guard) => guard,
        Err(TryLockError::WouldBlock) => return busy_report(conn),
        Err(TryLockError::Poisoned(poisoned)) => poisoned.into_inner(),
    };
    scan_locked(conn, roots)
}

fn lock_respected() -> bool {
    if cfg!(test) {
        RESPECT_LOCK.with(Cell::get)
    } else {
        true
    }
}

#[cfg(test)]
pub(super) fn respect_lock_for_test(value: bool) {
    RESPECT_LOCK.with(|flag| flag.set(value));
}

#[cfg(test)]
pub(super) fn lock_for_test() -> std::sync::MutexGuard<'static, ()> {
    SCAN_LOCK.lock().unwrap_or_else(|err| err.into_inner())
}

fn scan_locked(conn: &Connection, roots: &ScanRoots) -> Result<ScanReport, AppError> {
    let device_id = identity::device_id(conn, &roots.data_dir)?;
    let previous_status = registry::begin_scan(conn)?;
    let mut notes = Vec::new();
    let mut errors = Vec::new();
    if let Some(home) = roots.leveler_home.as_deref() {
        if let Err(error) =
            super::codeleveler::scan(conn, &device_id, home, &mut notes, &mut errors)
        {
            errors.push(agent_failure("codeleveler", home, &error));
        }
    } else {
        notes.push(absent("codeleveler", "home directory is unavailable"));
    }
    if let Some(projects) = roots.claude_projects.as_deref() {
        if let Err(error) = super::claude::scan(conn, &device_id, projects, &mut notes, &mut errors)
        {
            errors.push(agent_failure("claude-code", projects, &error));
        }
    } else {
        notes.push(absent("claude-code", "home directory is unavailable"));
    }
    if let Some(home) = roots.codex_home.as_deref() {
        if let Err(error) = super::codex::scan(conn, &device_id, home, &mut notes, &mut errors) {
            errors.push(agent_failure("codex", home, &error));
        }
    } else {
        notes.push(absent("codex", "home directory is unavailable"));
    }
    let sessions_seen = session_count(conn)?;
    let status = if errors.iter().any(|error| error.availability != "absent") {
        "completed_with_errors"
    } else {
        "completed"
    };
    let summary = if errors.is_empty() {
        None
    } else {
        Some(
            errors
                .iter()
                .take(5)
                .map(|error| error.message.as_str())
                .collect::<Vec<_>>()
                .join("; "),
        )
    };
    registry::finish_scan(conn, status, sessions_seen, summary.as_deref())?;
    let mut report = read_scan_row(conn)?;
    report.previous_status = previous_status.or(report.previous_status);
    report.sessions_seen = sessions_seen;
    report.source_errors = errors;
    report.agents = notes;
    report.status = status.to_string();
    Ok(report)
}

fn absent(agent: &str, message: &str) -> AgentScanNote {
    AgentScanNote {
        agent: agent.to_string(),
        availability: "absent".into(),
        root: String::new(),
        message: Some(message.into()),
    }
}

fn agent_failure(agent: &str, path: &Path, error: &AppError) -> SourceError {
    SourceError {
        agent: agent.to_string(),
        path: path.display().to_string(),
        availability: "unreadable".into(),
        message: error.to_string(),
    }
}

fn session_count(conn: &Connection) -> Result<i64, AppError> {
    conn.query_row("SELECT COUNT(*) FROM session_host_sessions", [], |row| {
        row.get(0)
    })
    .map_err(AppError::from)
}

pub fn read_scan_row(conn: &Connection) -> Result<ScanReport, AppError> {
    let row = conn
        .query_row(
            "SELECT status, previous_status, started_at, finished_at, sessions_seen
             FROM session_host_scan WHERE id = 1",
            [],
            |row| {
                Ok(ScanReport {
                    status: row.get(0)?,
                    previous_status: row.get(1)?,
                    started_at: row.get(2)?,
                    finished_at: row.get(3)?,
                    sessions_seen: row.get(4)?,
                    source_errors: Vec::new(),
                    agents: Vec::new(),
                })
            },
        )
        .optional()?;
    let mut report = row.unwrap_or(ScanReport {
        status: "idle".into(),
        previous_status: None,
        started_at: None,
        finished_at: None,
        sessions_seen: 0,
        source_errors: Vec::new(),
        agents: Vec::new(),
    });
    report.source_errors = source_errors(conn)?;
    report.agents = agent_notes(conn)?;
    Ok(report)
}

fn busy_report(conn: &Connection) -> Result<ScanReport, AppError> {
    let mut report = read_scan_row(conn)?;
    report.status = "running".into();
    Ok(report)
}

fn source_errors(conn: &Connection) -> Result<Vec<SourceError>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT agent, path, availability, last_error FROM session_host_sources
         WHERE availability != 'available'
         ORDER BY agent, path
         LIMIT 40",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok(SourceError {
            agent: row.get(0)?,
            path: row.get(1)?,
            availability: row.get(2)?,
            message: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
        })
    })?;
    let mut errors = Vec::new();
    for row in rows {
        errors.push(row?);
    }
    Ok(errors)
}

fn agent_notes(conn: &Connection) -> Result<Vec<AgentScanNote>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT agent, availability, path, last_error FROM session_host_sources ORDER BY agent, path",
    )?;
    let rows = stmt.query_map([], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, String>(1)?,
            row.get::<_, String>(2)?,
            row.get::<_, Option<String>>(3)?,
        ))
    })?;
    let mut notes: Vec<AgentScanNote> = Vec::new();
    for row in rows {
        let (agent, availability, path, message) = row?;
        if let Some(existing) = notes.iter_mut().find(|note| note.agent == agent) {
            if rank(&availability) > rank(&existing.availability) {
                existing.availability = availability;
                existing.root = path;
                existing.message = message;
            }
            continue;
        }
        notes.push(AgentScanNote {
            agent,
            availability,
            root: path,
            message,
        });
    }
    Ok(notes)
}

fn rank(availability: &str) -> u8 {
    match availability {
        "unreadable" | "permission_denied" | "unsupported_schema" => 3,
        "available" => 2,
        "absent" => 1,
        _ => 0,
    }
}
