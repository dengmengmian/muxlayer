use std::collections::HashSet;
use std::path::Path;

use rusqlite::Connection;
use serde_json::Value;

use super::jsonl::{self, RawLine};
use super::meta::{self, file_facts};
use super::model::{one_line, AgentScanNote, SourceError, SUMMARY_MAX};
use super::parse::{self, CodexLine, ParsedRecord};
use super::registry::{self, IndexedMessage, Locator, MessageWrite, SessionUpsert, UpsertOutcome};
use crate::errors::AppError;

const AGENT: &str = "codex";

struct Indexed {
    record: ParsedRecord,
    offset: i64,
    len: i64,
    origin: &'static str,
}

pub fn scan(
    conn: &Connection,
    device_id: &str,
    home: &Path,
    notes: &mut Vec<AgentScanNote>,
    errors: &mut Vec<SourceError>,
) -> Result<i64, AppError> {
    let sessions = home.join("sessions");
    if !home.exists() || !sessions.exists() {
        notes.push(AgentScanNote {
            agent: AGENT.into(),
            availability: "absent".into(),
            root: home.display().to_string(),
            message: Some("Codex home or sessions directory is not present".into()),
        });
        registry::put_source(
            conn,
            &format!("{AGENT}:{}", home.display()),
            AGENT,
            "absent",
            Some("sessions directory is not present"),
            &sessions.display().to_string(),
        )?;
        return Ok(0);
    }
    notes.push(AgentScanNote {
        agent: AGENT.into(),
        availability: "available".into(),
        root: home.display().to_string(),
        message: None,
    });
    let namespace = meta::canonical(home);
    let mut files = Vec::new();
    walk(&sessions, 0, &mut files);
    let mut seen = HashSet::new();
    let mut count = 0_i64;
    for path in files {
        if let Some(id) = scan_file(conn, device_id, &path, &namespace, errors)? {
            seen.insert(id);
            count += 1;
        }
    }
    registry::mark_unseen_missing(conn, device_id, AGENT, &namespace, &seen)?;
    Ok(count)
}

fn walk(dir: &Path, depth: u32, out: &mut Vec<std::path::PathBuf>) {
    if depth > 6 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            walk(&path, depth + 1, out);
        } else if path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(|name| name.starts_with("rollout-") && name.ends_with(".jsonl"))
        {
            out.push(path);
        }
    }
}

fn header_thread_replaced(path: &Path, stored_id: &str) -> bool {
    for line in jsonl::first_lines(path, 16) {
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if value.get("type").and_then(|item| item.as_str()) != Some("session_meta") {
            continue;
        }
        if let Some(id) = value
            .get("payload")
            .and_then(|payload| payload.get("id"))
            .and_then(|item| item.as_str())
        {
            return id != stored_id;
        }
    }
    false
}

fn scan_file(
    conn: &Connection,
    device_id: &str,
    path: &Path,
    namespace: &str,
    errors: &mut Vec<SourceError>,
) -> Result<Option<String>, AppError> {
    let facts = file_facts(path);
    let path_text = path.display().to_string();
    if let Err(error) = std::fs::File::open(path) {
        let availability = if error.kind() == std::io::ErrorKind::PermissionDenied {
            "permission_denied"
        } else {
            "unreadable"
        };
        errors.push(SourceError {
            agent: AGENT.into(),
            path: path_text.clone(),
            availability: availability.into(),
            message: error.to_string(),
        });
        registry::put_source(
            conn,
            &format!("{AGENT}:{path_text}"),
            AGENT,
            availability,
            Some(&error.to_string()),
            &path_text,
        )?;
        registry::mark_path_state(
            conn,
            device_id,
            &path_text,
            availability,
            "unreadable",
            &error.to_string(),
        )?;
        return Ok(None);
    }
    let stored = load_by_path(conn, device_id, namespace, &path_text)?;
    if let Some(stored) = &stored {
        if stored.locator.fingerprint == facts.fingerprint
            && !stored.tail_held
            && stored.locator.path == path_text
            && stored.read_status == "readable"
        {
            return Ok(Some(stored.native_session_id.clone()));
        }
    }
    let can_resume = stored.as_ref().is_some_and(|stored| {
        stored.read_status == "readable"
            && stored.locator.path == path_text
            && stored.inode == facts.inode
            && facts.len.unwrap_or(0) >= stored.byte_offset
            && stored.byte_offset > 0
    });
    let accept_tail = stored.as_ref().is_some_and(|stored| {
        can_resume && stored.tail_held && stored.locator.fingerprint == facts.fingerprint
    });
    let mut start = if can_resume {
        stored
            .as_ref()
            .map(|stored| stored.byte_offset as u64)
            .unwrap_or(0)
    } else {
        0
    };
    let mut accept_tail = accept_tail;
    if start > 0
        && stored
            .as_ref()
            .is_some_and(|stored| header_thread_replaced(path, &stored.native_session_id))
    {
        start = 0;
        accept_tail = false;
    }
    let mut parsed = collect(path, start, accept_tail);
    let saw_response = parsed
        .records
        .iter()
        .any(|record| record.origin == "response_item");
    let previous_origin = stored
        .as_ref()
        .and_then(|stored| stored.history_origin.clone());
    if start > 0 && saw_response && previous_origin.as_deref() == Some("event_msg") {
        parsed = collect(path, 0, false);
        start = 0;
    }
    let Some(session_id) = parsed.session_id.clone() else {
        errors.push(SourceError {
            agent: AGENT.into(),
            path: path_text,
            availability: "unreadable".into(),
            message: "rollout has no session_meta.id".into(),
        });
        return Ok(None);
    };
    if start > 0
        && stored
            .as_ref()
            .is_some_and(|stored| stored.native_session_id != session_id)
    {
        parsed = collect(path, 0, false);
        start = 0;
    }
    let session_id = parsed.session_id.clone().unwrap_or(session_id);
    let use_response = parsed
        .records
        .iter()
        .any(|record| record.origin == "response_item")
        || previous_origin.as_deref() == Some("response_item");
    let mut records: Vec<Indexed> = parsed
        .records
        .into_iter()
        .filter(|record| {
            if use_response {
                record.origin == "response_item"
            } else {
                record.origin == "event_msg"
            }
        })
        .collect();
    let mut seen_ids = HashSet::new();
    records.retain(|record| seen_ids.insert(record.record.native_id.clone()));
    if start > 0
        && stored
            .as_ref()
            .is_some_and(|stored| stored.native_session_id == session_id)
    {
        let known = registry::indexed_message_ids(conn, device_id, AGENT, &session_id, namespace)?;
        records.retain(|record| !known.contains(&record.record.native_id));
    }
    let replacing = !(start > 0
        && stored
            .as_ref()
            .is_some_and(|stored| stored.native_session_id == session_id));
    let cwd = parsed
        .cwd
        .clone()
        .or_else(|| stored.as_ref().map(|stored| stored.cwd.clone()))
        .unwrap_or_else(|| "unknown".into());
    let project = if cwd == "unknown" {
        stored
            .as_ref()
            .map(|stored| stored.project.clone())
            .unwrap_or_else(|| "unknown".into())
    } else {
        cwd.clone()
    };
    let fresh_title = records.iter().find_map(|record| {
        if record.record.role == "user" {
            parse::title_from_text(&record.record.text)
        } else {
            None
        }
    });
    let title = if replacing {
        fresh_title
            .clone()
            .filter(|title| title != "unknown")
            .unwrap_or_else(|| "unknown".into())
    } else {
        stored
            .as_ref()
            .map(|stored| stored.title.clone())
            .filter(|title| title != "unknown")
            .or(fresh_title.clone())
            .unwrap_or_else(|| "unknown".into())
    };
    let title_source = if !replacing
        && stored
            .as_ref()
            .is_some_and(|stored| stored.title != "unknown")
    {
        stored
            .as_ref()
            .map(|stored| stored.title_source.clone())
            .unwrap_or_else(|| "unknown".into())
    } else if title == "unknown" {
        "unknown".into()
    } else {
        "first_user".into()
    };
    let summary = last_summary(&records)
        .or_else(|| stored.as_ref().and_then(|stored| stored.summary.clone()));
    let messages = records
        .iter()
        .map(|record| IndexedMessage {
            native_message_id: record.record.native_id.clone(),
            role: record.record.role.clone(),
            kind: record.record.kind.clone(),
            created_at: record.record.created_at.clone(),
            byte_offset: record.offset,
            byte_len: record.len,
            tool_name: record.record.tool_name.clone(),
        })
        .collect::<Vec<_>>();
    let message_count = if replacing {
        messages.len() as i64
    } else {
        stored
            .as_ref()
            .map(|stored| stored.message_count)
            .unwrap_or(0)
            + messages.len() as i64
    };
    let bad_line_count = if replacing {
        i64::from(parsed.bad_lines)
    } else {
        stored
            .as_ref()
            .map(|stored| stored.bad_line_count)
            .unwrap_or(0)
            + i64::from(parsed.bad_lines)
    };
    let history_origin = if use_response {
        "response_item"
    } else {
        "event_msg"
    };
    let (native_status, status_source) = match parsed.lifecycle.as_deref() {
        Some("task_complete") => ("completed".to_string(), "event_msg".to_string()),
        Some("turn_aborted") => ("interrupted".to_string(), "event_msg".to_string()),
        _ if !replacing => (
            stored
                .as_ref()
                .map(|stored| stored.native_history_status.clone())
                .unwrap_or_else(|| "unknown".into()),
            stored
                .as_ref()
                .map(|stored| stored.native_status_source.clone())
                .unwrap_or_else(|| "none".into()),
        ),
        _ => ("unknown".to_string(), "none".to_string()),
    };
    let outcome = registry::upsert(
        conn,
        SessionUpsert {
            device_id,
            agent: AGENT,
            native_session_id: &session_id,
            namespace,
            title,
            title_source,
            project,
            cwd,
            created_at: if replacing {
                parsed.created_at.clone()
            } else {
                stored
                    .as_ref()
                    .and_then(|stored| stored.created_at.clone())
                    .or(parsed.created_at.clone())
            },
            updated_at: parsed
                .updated_at
                .clone()
                .or_else(|| stored.as_ref().and_then(|stored| stored.updated_at.clone())),
            summary,
            locator: Locator {
                kind: "jsonl".into(),
                path: path_text.clone(),
                fingerprint: facts.fingerprint,
                schema_version: None,
            },
            read_status: if bad_line_count > 0 {
                "partial"
            } else {
                "readable"
            }
            .into(),
            source_availability: "available".into(),
            last_error: if bad_line_count > 0 {
                Some(format!("{bad_line_count} invalid json line(s)"))
            } else {
                None
            },
            native_history_status: native_status,
            native_status_source: status_source,
            native_json: serde_json::json!({
                "thread_source": parsed.thread_source,
                "parent_thread_id": parsed.parent_thread_id,
            })
            .to_string(),
            inode: facts.inode,
            file_size: facts.len,
            mtime_ns: None,
            byte_offset: parsed.next_offset as i64,
            tail_held: parsed.held_tail,
            schema_version: None,
            bad_line_count,
            message_count,
            history_origin: Some(history_origin.into()),
            messages: if replacing {
                MessageWrite::Replace(messages)
            } else {
                MessageWrite::Append(messages)
            },
        },
    )?;
    if matches!(outcome, UpsertOutcome::Conflict) {
        return Ok(Some(session_id));
    }
    registry::put_source(
        conn,
        &format!("{AGENT}:{path_text}"),
        AGENT,
        "available",
        None,
        &path_text,
    )?;
    registry::mark_other_ids_at_path_missing(conn, device_id, &path_text, &session_id)?;
    Ok(Some(session_id))
}

struct Collected {
    session_id: Option<String>,
    cwd: Option<String>,
    created_at: Option<String>,
    updated_at: Option<String>,
    parent_thread_id: Option<String>,
    thread_source: Option<String>,
    lifecycle: Option<String>,
    records: Vec<Indexed>,
    bad_lines: u32,
    next_offset: u64,
    held_tail: bool,
}

fn collect(path: &Path, start: u64, accept_tail: bool) -> Collected {
    let mut collected = Collected {
        session_id: None,
        cwd: None,
        created_at: None,
        updated_at: None,
        parent_thread_id: None,
        thread_source: None,
        lifecycle: None,
        records: Vec::new(),
        bad_lines: 0,
        next_offset: start,
        held_tail: false,
    };
    let end = jsonl::stream_jsonl(path, start, false, |line| absorb(&mut collected, line));
    if let Ok(end) = end {
        collected.next_offset = end.next_offset;
        collected.held_tail = end.held_tail;
        if accept_tail && end.held_tail {
            if let Some(line) = jsonl::completed_tail(path, end.next_offset) {
                let len = line.len;
                absorb(&mut collected, line);
                collected.next_offset = end.next_offset + len;
                collected.held_tail = false;
            }
        }
    } else {
        collected.bad_lines = collected.bad_lines.saturating_add(1);
    }
    collected
}

fn absorb(collected: &mut Collected, line: RawLine) {
    if !line.utf8 {
        collected.bad_lines = collected.bad_lines.saturating_add(1);
        return;
    }
    let text = line.text.trim();
    if text.is_empty() {
        return;
    }
    let value: Value = match serde_json::from_str(text) {
        Ok(value) => value,
        Err(_) => {
            collected.bad_lines = collected.bad_lines.saturating_add(1);
            return;
        }
    };
    let fallback = format!("ord:{}", line.offset);
    let parsed: CodexLine = parse::parse_codex_line(&value, &fallback);
    if collected.session_id.is_none() {
        if let Some(id) = parsed.session_id.clone() {
            collected.session_id = Some(id);
            collected.cwd = parsed.cwd.clone().or(collected.cwd.clone());
            collected.created_at = parsed.timestamp.clone().or(collected.created_at.clone());
            collected.parent_thread_id = parsed.parent_thread_id.clone();
            collected.thread_source = parsed.thread_source.clone();
        }
    }
    if collected.cwd.is_none() {
        collected.cwd = parsed.cwd.clone();
    }
    if let Some(timestamp) = parsed.timestamp.clone() {
        if collected.created_at.is_none() {
            collected.created_at = Some(timestamp.clone());
        }
        collected.updated_at = Some(timestamp);
    }
    if let Some(lifecycle) = parsed.lifecycle.clone() {
        if lifecycle != "task_started" {
            collected.lifecycle = Some(lifecycle);
        }
    }
    if let Some(record) = parsed.record {
        collected.records.push(Indexed {
            record,
            offset: line.offset as i64,
            len: line.len as i64,
            origin: parsed.origin,
        });
    }
}

fn last_summary(records: &[Indexed]) -> Option<String> {
    records.iter().rev().find_map(|record| {
        if matches!(record.record.role.as_str(), "user" | "assistant")
            && record.record.kind != "reasoning"
            && !record.record.text.is_empty()
        {
            Some(one_line(&record.record.text, SUMMARY_MAX))
        } else {
            None
        }
    })
}

fn load_by_path(
    conn: &Connection,
    device_id: &str,
    namespace: &str,
    path: &str,
) -> Result<Option<registry::StoredSession>, AppError> {
    let mut stmt = conn.prepare(
        "SELECT native_session_id FROM session_host_sessions
         WHERE device_id = ?1 AND agent = ?2 AND namespace = ?3",
    )?;
    let rows = stmt.query_map(rusqlite::params![device_id, AGENT, namespace], |row| {
        row.get::<_, String>(0)
    })?;
    for row in rows {
        let id = row?;
        if let Some(stored) = registry::load_session(conn, device_id, AGENT, &id, namespace)? {
            if stored.locator.path == path {
                return Ok(Some(stored));
            }
        }
    }
    Ok(None)
}
