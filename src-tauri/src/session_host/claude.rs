use std::collections::HashSet;
use std::path::Path;

use rusqlite::Connection;
use serde_json::Value;

use super::jsonl::{self, RawLine};
use super::meta::{self, file_facts};
use super::model::{one_line, AgentScanNote, SourceError, SUMMARY_MAX};
use super::parse::{self, ParsedRecord};
use super::registry::{self, IndexedMessage, Locator, MessageWrite, SessionUpsert, UpsertOutcome};
use crate::errors::AppError;

const AGENT: &str = "claude-code";

struct Indexed {
    record: ParsedRecord,
    offset: i64,
    len: i64,
}

pub fn scan(
    conn: &Connection,
    device_id: &str,
    projects: &Path,
    notes: &mut Vec<AgentScanNote>,
    errors: &mut Vec<SourceError>,
) -> Result<i64, AppError> {
    if !projects.exists() {
        notes.push(AgentScanNote {
            agent: AGENT.into(),
            availability: "absent".into(),
            root: projects.display().to_string(),
            message: Some("Claude Code projects directory is not present".into()),
        });
        registry::put_source(
            conn,
            &format!("{AGENT}:{}", projects.display()),
            AGENT,
            "absent",
            Some("projects directory is not present"),
            &projects.display().to_string(),
        )?;
        return Ok(0);
    }
    notes.push(AgentScanNote {
        agent: AGENT.into(),
        availability: "available".into(),
        root: projects.display().to_string(),
        message: None,
    });
    let config_root = projects.parent().unwrap_or(projects);
    let mut seen_by_namespace: HashSet<(String, String)> = HashSet::new();
    let mut namespaces = HashSet::new();
    let mut count = 0_i64;
    let entries = match std::fs::read_dir(projects) {
        Ok(entries) => entries,
        Err(error) => {
            let availability = if error.kind() == std::io::ErrorKind::PermissionDenied {
                "permission_denied"
            } else {
                "unreadable"
            };
            errors.push(SourceError {
                agent: AGENT.into(),
                path: projects.display().to_string(),
                availability: availability.into(),
                message: error.to_string(),
            });
            return Ok(0);
        }
    };
    for entry in entries.flatten() {
        let project = entry.path();
        if !project.is_dir() {
            continue;
        }
        let project_name = entry.file_name().to_string_lossy().to_string();
        let namespace = format!("{}:{project_name}", meta::canonical(config_root));
        namespaces.insert(namespace.clone());
        let files = match std::fs::read_dir(&project) {
            Ok(files) => files,
            Err(error) => {
                errors.push(SourceError {
                    agent: AGENT.into(),
                    path: project.display().to_string(),
                    availability: "unreadable".into(),
                    message: error.to_string(),
                });
                continue;
            }
        };
        for file in files.flatten() {
            let path = file.path();
            if !path.is_file() || path.extension().and_then(|ext| ext.to_str()) != Some("jsonl") {
                continue;
            }
            match scan_file(conn, device_id, &path, &namespace, &project_name, errors)? {
                Some(id) => {
                    seen_by_namespace.insert((namespace.clone(), id));
                    count += 1;
                }
                None => {}
            }
        }
    }
    for namespace in namespaces {
        let seen = seen_by_namespace
            .iter()
            .filter(|(item_namespace, _)| item_namespace == &namespace)
            .map(|(_, id)| id.clone())
            .collect();
        registry::mark_unseen_missing(conn, device_id, AGENT, &namespace, &seen)?;
    }
    Ok(count)
}

fn header_session_replaced(path: &Path, stored_id: &str) -> bool {
    for line in jsonl::first_lines(path, 16) {
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        if let Some(id) = value.get("sessionId").and_then(|item| item.as_str()) {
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
    project_name: &str,
    errors: &mut Vec<SourceError>,
) -> Result<Option<String>, AppError> {
    let facts = file_facts(path);
    let path_text = path.display().to_string();
    let opened = std::fs::File::open(path);
    if let Err(error) = opened {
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
    let stem = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or("")
        .to_string();
    let stored = guess_existing(conn, device_id, namespace, &stem, &path_text)?;
    if let Some(stored) = &stored {
        if stored.locator.path == path_text
            && stored.locator.fingerprint == facts.fingerprint
            && !stored.tail_held
            && stored.read_status == "readable"
        {
            return Ok(Some(stored.native_session_id.clone()));
        }
    }
    let resume = stored.as_ref().filter(|stored| {
        stored.read_status == "readable"
            && stored.locator.path == path_text
            && stored.inode == facts.inode
            && facts.len.unwrap_or(0) >= stored.byte_offset
            && stored.byte_offset > 0
    });
    let mut start = resume.map(|stored| stored.byte_offset as u64).unwrap_or(0);
    let mut accept_tail = resume
        .map(|stored| stored.tail_held && stored.locator.fingerprint == facts.fingerprint)
        .unwrap_or(false);
    if start > 0
        && stored
            .as_ref()
            .is_some_and(|stored| header_session_replaced(path, &stored.native_session_id))
    {
        start = 0;
        accept_tail = false;
    }
    let mut parsed = collect(path, start, accept_tail);
    if start > 0
        && parsed.session_ids.iter().any(|id| {
            stored
                .as_ref()
                .is_some_and(|stored| &stored.native_session_id != id)
        })
    {
        parsed = collect(path, 0, false);
        start = 0;
    }
    let session_id = parsed.session_id.clone().or_else(|| {
        if stem.is_empty() {
            None
        } else {
            Some(stem.clone())
        }
    });
    let Some(session_id) = session_id else {
        errors.push(SourceError {
            agent: AGENT.into(),
            path: path_text,
            availability: "unreadable".into(),
            message: "jsonl has no sessionId".into(),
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
    let mut records = parsed.records;
    if let Some(stored) = &stored {
        if start > 0 && stored.native_session_id == session_id {
            let known =
                registry::indexed_message_ids(conn, device_id, AGENT, &session_id, namespace)?;
            records.retain(|record| !known.contains(&record.record.native_id));
        }
    }
    let appending = start > 0
        && stored
            .as_ref()
            .is_some_and(|item| item.native_session_id == session_id);
    let cwd = parsed
        .cwd
        .clone()
        .or_else(|| appending.then(|| stored.as_ref().unwrap().cwd.clone()))
        .unwrap_or_else(|| "unknown".into());
    let project = if cwd == "unknown" {
        if appending {
            stored
                .as_ref()
                .map(|item| item.project.clone())
                .unwrap_or_else(|| project_name.to_string())
        } else {
            project_name.to_string()
        }
    } else {
        cwd.clone()
    };
    let fresh_title = parsed.title.clone().or_else(|| first_user_title(&records));
    let title = if appending && parsed.title.is_none() {
        stored
            .as_ref()
            .map(|item| item.title.clone())
            .unwrap_or_else(|| "unknown".into())
    } else {
        fresh_title.clone().unwrap_or_else(|| "unknown".into())
    };
    let title_source = if parsed.title.is_some() {
        "ai_title".to_string()
    } else if appending {
        stored
            .as_ref()
            .map(|item| item.title_source.clone())
            .unwrap_or_else(|| "unknown".into())
    } else if fresh_title.is_some() {
        "first_user".to_string()
    } else {
        "unknown".to_string()
    };
    let summary = last_summary(&records).or_else(|| {
        appending
            .then(|| stored.as_ref().and_then(|item| item.summary.clone()))
            .flatten()
    });
    let created_at = if appending {
        stored
            .as_ref()
            .and_then(|item| item.created_at.clone())
            .or(parsed.created_at.clone())
    } else {
        parsed.created_at.clone()
    };
    let updated_at = parsed
        .updated_at
        .clone()
        .or_else(|| stored.as_ref().and_then(|item| item.updated_at.clone()));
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
    let message_count = if start > 0 {
        stored
            .as_ref()
            .map(|stored| stored.message_count)
            .unwrap_or(0)
            + messages.len() as i64
    } else {
        messages.len() as i64
    };
    let bad_line_count = if start > 0 {
        stored
            .as_ref()
            .map(|stored| stored.bad_line_count)
            .unwrap_or(0)
            + i64::from(parsed.bad_lines)
    } else {
        i64::from(parsed.bad_lines)
    };
    let read_status = if bad_line_count > 0 {
        "partial"
    } else {
        "readable"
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
            created_at,
            updated_at,
            summary,
            locator: Locator {
                kind: "jsonl".into(),
                path: path_text.clone(),
                fingerprint: facts.fingerprint,
                schema_version: None,
            },
            read_status: read_status.into(),
            source_availability: "available".into(),
            last_error: if bad_line_count > 0 {
                Some(format!("{bad_line_count} invalid json line(s)"))
            } else {
                None
            },
            native_history_status: "unknown".into(),
            native_status_source: "none".into(),
            native_json: serde_json::json!({
                "git_branch": parsed.git_branch,
                "extra_session_ids": parsed.extra_session_ids,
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
            history_origin: Some("jsonl".into()),
            messages: if start > 0
                && stored
                    .as_ref()
                    .is_some_and(|item| item.native_session_id == session_id)
            {
                MessageWrite::Append(messages)
            } else {
                MessageWrite::Replace(messages)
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
    let _ = errors;
    Ok(Some(session_id))
}

struct Collected {
    session_id: Option<String>,
    session_ids: Vec<String>,
    extra_session_ids: usize,
    title: Option<String>,
    cwd: Option<String>,
    git_branch: Option<String>,
    created_at: Option<String>,
    updated_at: Option<String>,
    records: Vec<Indexed>,
    bad_lines: u32,
    next_offset: u64,
    held_tail: bool,
}

fn collect(path: &Path, start: u64, accept_tail: bool) -> Collected {
    let mut collected = Collected {
        session_id: None,
        session_ids: Vec::new(),
        extra_session_ids: 0,
        title: None,
        cwd: None,
        git_branch: None,
        created_at: None,
        updated_at: None,
        records: Vec::new(),
        bad_lines: 0,
        next_offset: start,
        held_tail: false,
    };
    let mut seen_ids = HashSet::new();
    let end = jsonl::stream_jsonl(path, start, false, |line| {
        absorb_claude_line(&mut collected, &mut seen_ids, line);
    });
    match end {
        Ok(end) => {
            collected.next_offset = end.next_offset;
            collected.held_tail = end.held_tail;
            if accept_tail && end.held_tail {
                if let Some(line) = jsonl::completed_tail(path, end.next_offset) {
                    let len = line.len;
                    absorb_claude_line(&mut collected, &mut seen_ids, line);
                    collected.next_offset = end.next_offset + len;
                    collected.held_tail = false;
                }
            }
        }
        Err(error) => {
            collected.bad_lines = collected.bad_lines.saturating_add(1);
            let _ = error;
        }
    }
    collected
}

fn absorb_claude_line(collected: &mut Collected, seen_ids: &mut HashSet<String>, line: RawLine) {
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
    if let Some(id) = parse::claude_session_id(&value) {
        if collected.session_id.is_none() {
            collected.session_id = Some(id.clone());
        } else if collected.session_id.as_deref() != Some(&id) {
            collected.extra_session_ids += 1;
        }
        collected.session_ids.push(id);
    }
    if collected.title.is_none() {
        collected.title = parse::claude_title(&value);
    }
    if collected.cwd.is_none() {
        collected.cwd = parse::claude_cwd(&value);
    }
    if collected.git_branch.is_none() {
        collected.git_branch = value
            .get("gitBranch")
            .and_then(|item| item.as_str())
            .filter(|item| !item.is_empty())
            .map(str::to_string);
    }
    if let Some(timestamp) = value.get("timestamp").and_then(|item| item.as_str()) {
        if collected.created_at.is_none() {
            collected.created_at = Some(timestamp.to_string());
        }
        collected.updated_at = Some(timestamp.to_string());
    }
    let fallback = format!("offset:{}", line.offset);
    if let Some(record) = parse::parse_claude_line(&value, &fallback) {
        if !seen_ids.insert(record.native_id.clone()) {
            return;
        }
        collected.records.push(Indexed {
            record,
            offset: line.offset as i64,
            len: line.len as i64,
        });
    }
}

fn first_user_title(records: &[Indexed]) -> Option<String> {
    records.iter().find_map(|record| {
        if record.record.role == "user" {
            parse::title_from_text(&record.record.text)
        } else {
            None
        }
    })
}

fn last_summary(records: &[Indexed]) -> Option<String> {
    records.iter().rev().find_map(|record| {
        if matches!(record.record.role.as_str(), "user" | "assistant")
            && !record.record.text.is_empty()
        {
            Some(one_line(&record.record.text, SUMMARY_MAX))
        } else {
            None
        }
    })
}

fn guess_existing(
    conn: &Connection,
    device_id: &str,
    namespace: &str,
    stem: &str,
    path: &str,
) -> Result<Option<registry::StoredSession>, AppError> {
    if !stem.is_empty() {
        if let Some(stored) = registry::load_session(conn, device_id, AGENT, stem, namespace)? {
            if stored.locator.path == path || !Path::new(&stored.locator.path).exists() {
                return Ok(Some(stored));
            }
        }
    }
    let mut stmt = conn.prepare(
        "SELECT native_session_id, locator_json FROM session_host_sessions
         WHERE device_id = ?1 AND agent = ?2 AND namespace = ?3",
    )?;
    let rows = stmt.query_map(rusqlite::params![device_id, AGENT, namespace], |row| {
        Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
    })?;
    for row in rows {
        let (id, locator_json) = row?;
        let locator_path = serde_json::from_str::<Locator>(&locator_json)
            .map(|locator| locator.path)
            .unwrap_or_default();
        if locator_path == path {
            return registry::load_session(conn, device_id, AGENT, &id, namespace);
        }
    }
    Ok(None)
}
