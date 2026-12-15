use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use rusqlite::{params, Connection};

use super::model::{SessionListQuery, SessionReadQuery};
use super::query::{find_item, list_page, read_page};
use super::registry::load_session;
use super::scan::{scan, scan_with_roots, ScanRoots};
use crate::storage::migrations::run_migrations;

fn open_index(dir: &Path) -> Connection {
    let conn = Connection::open(dir.join("agentgate.db")).unwrap();
    run_migrations(&conn).unwrap();
    conn
}

fn roots(
    data: &Path,
    leveler: Option<&Path>,
    claude: Option<&Path>,
    codex: Option<&Path>,
) -> ScanRoots {
    ScanRoots {
        data_dir: data.to_path_buf(),
        leveler_home: leveler.map(Path::to_path_buf),
        claude_projects: claude.map(Path::to_path_buf),
        codex_home: codex.map(Path::to_path_buf),
    }
}

fn scan_at(
    conn: &Connection,
    data: &Path,
    leveler: Option<&Path>,
    claude: Option<&Path>,
    codex: Option<&Path>,
) {
    scan_with_roots(conn, &roots(data, leveler, claude, codex)).unwrap();
}

fn session_count(conn: &Connection) -> i64 {
    conn.query_row("SELECT COUNT(*) FROM session_host_sessions", [], |row| {
        row.get(0)
    })
    .unwrap()
}

fn user_version(conn: &Connection) -> i64 {
    conn.query_row("PRAGMA user_version", [], |row| row.get(0))
        .unwrap()
}

fn write_jsonl(path: &Path, lines: &[String]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    let mut file = fs::File::create(path).unwrap();
    for line in lines {
        writeln!(file, "{line}").unwrap();
    }
}

fn claude_line(kind: &str, id: &str, uuid: &str, cwd: &str, timestamp: &str, text: &str) -> String {
    format!(
        r#"{{"type":"{kind}","sessionId":"{id}","uuid":"{uuid}","cwd":"{cwd}","timestamp":"{timestamp}","future":true,"message":{{"role":"{kind}","content":[{{"type":"text","text":"{text}"}}]}}}}"#
    )
}

fn leveler_db(path: &Path, id: &str, goal: &str, status: &str, payload: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
        fs::write(parent.join(".repository-root"), "/work/leveler\n").unwrap();
    }
    let conn = Connection::open(path).unwrap();
    conn.execute_batch(
        "CREATE TABLE sessions (
            id TEXT PRIMARY KEY,
            repository TEXT,
            goal TEXT,
            status TEXT,
            created_at TEXT,
            updated_at TEXT,
            collaboration TEXT,
            state TEXT,
            future_col TEXT
         );
         CREATE TABLE session_messages (
            id INTEGER PRIMARY KEY,
            session_id TEXT,
            ordinal INTEGER,
            payload TEXT,
            created_at TEXT
         );
         CREATE TABLE _sqlx_migrations (version INTEGER);
         INSERT INTO _sqlx_migrations (version) VALUES (56);",
    )
    .unwrap();
    conn.execute(
        "INSERT INTO sessions (id, repository, goal, status, created_at, updated_at, collaboration, state, future_col)
         VALUES (?1, '/work/leveler', ?2, ?3, '2026-01-01T00:00:00Z', '2026-01-03T00:00:00Z', 'solo', 'saved', 'extra')",
        params![id, goal, status],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO session_messages (id, session_id, ordinal, payload, created_at) VALUES (7, ?1, 1, ?2, '2026-01-03T00:00:01Z')",
        params![id, payload],
    )
    .unwrap();
}

fn leveler_payload(role: &str, origin: &str, text: &str) -> String {
    format!(
        r#"{{"role":"{role}","id":"snap-uuid","origin":{{"kind":"{origin}"}},"future":1,"content":[{{"type":"text","text":"{text}"}}]}}"#
    )
}

#[test]
fn reads_three_agent_histories_without_changing_bytes() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let leveler = dir.path().join("leveler");
    let claude = dir.path().join("claude-projects");
    let codex = dir.path().join("codex");
    let db_path = leveler.join("state/projects/demo/sessions.db");
    leveler_db(
        &db_path,
        "lvl-1",
        "Plan the parser\nsecond line",
        "running",
        &leveler_payload("user", "user_input", "plan the work"),
    );
    let leveler_conn = Connection::open(&db_path).unwrap();
    leveler_conn
        .execute(
            "INSERT INTO session_messages (id, session_id, ordinal, payload, created_at) VALUES (8, 'lvl-1', 2, ?1, '2026-01-03T00:00:02Z')",
            params![
                r#"{"role":"assistant","content":[{"type":"text","text":"planned"},{"type":"tool_call","call":{"name":"shell","arguments":{"cmd":"ls"}}}]}"#
            ],
        )
        .unwrap();
    leveler_conn
        .execute(
            "INSERT INTO session_messages (id, session_id, ordinal, payload, created_at) VALUES (9, 'lvl-1', 3, ?1, '2026-01-03T00:00:03Z')",
            params![leveler_payload("user", "protocol_repair", "repair note")],
        )
        .unwrap();
    drop(leveler_conn);

    let project = claude.join("app");
    let claude_path = project.join("sid-1.jsonl");
    write_jsonl(
        &claude_path,
        &[
            r#"{"type":"ai-title","aiTitle":"Fix parser","sessionId":"sid-1","cwd":"/work/app","timestamp":"2026-01-01T00:00:00Z"}"#.into(),
            claude_line("user", "sid-1", "u1", "/work/app", "2026-01-01T00:00:01Z", "please fix"),
            r#"{"type":"assistant","sessionId":"sid-1","uuid":"u2","timestamp":"2026-01-01T00:00:02Z","cwd":"/work/app","message":{"role":"assistant","content":[{"type":"text","text":"fixed"},{"type":"tool_use","name":"edit","input":{"path":"a.rs"}}]}}"#.into(),
            r#"{"type":"user","sessionId":"sid-1","uuid":"u3","message":{"role":"user","content":[{"type":"tool_result","content":"ok"}]}}"#.into(),
            r#"{"type":"attachment","sessionId":"sid-1"}"#.into(),
            r#"{"type":"user","sessionId":"sid-1","uuid":"u4","isSidechain":true,"message":{"role":"user","content":[{"type":"text","text":"side"}]}}"#.into(),
            r#"{"type":"api-request","sessionId":"sid-1","request":{"api_key":"sk-test-secret-value"}}"#.into(),
        ],
    );
    fs::write(project.join("subagents").join("child.jsonl"), b"{}\n").ok();
    fs::create_dir_all(project.join("subagents")).unwrap();
    fs::write(
        project.join("subagents").join("child.jsonl"),
        "{\"sessionId\":\"child\"}\n",
    )
    .unwrap();

    let rollout = codex.join("sessions/2026/01/02/rollout-demo.jsonl");
    write_jsonl(
        &rollout,
        &[
            r#"{"timestamp":"2026-01-02T00:00:00Z","type":"session_meta","payload":{"id":"thread-1","cwd":"/work/codex","timestamp":"2026-01-02T00:00:00Z"}}"#.into(),
            r##"{"timestamp": "2026-01-02T00:00:00Z", "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "# AGENTS.md instructions for /work/codex\n\nrules"}]}}"##.into(),
            r##"{"timestamp": "2026-01-02T00:00:00Z", "type": "response_item", "payload": {"type": "message", "role": "user", "content": [{"type": "input_text", "text": "<environment_context>\n  <cwd>/work/codex</cwd>"}]}}"##.into(),
            r#"{"timestamp":"2026-01-02T00:00:01Z","type":"response_item","payload":{"type":"message","role":"user","id":"msg_user","content":[{"type":"input_text","text":"ship it"}]}}"#.into(),
            r#"{"timestamp":"2026-01-02T00:00:01Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"ulid-user","content":"ship it"}}}"#.into(),
            r#"{"timestamp":"2026-01-02T00:00:02Z","type":"response_item","payload":{"type":"message","role":"assistant","id":"msg_asst","content":[{"type":"output_text","text":"done"}]}}"#.into(),
            r#"{"timestamp":"2026-01-02T00:00:02Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"AgentMessage","id":"msg_asst","content":"done"}}}"#.into(),
            r#"{"timestamp":"2026-01-02T00:00:03Z","type":"response_item","payload":{"type":"function_call","id":"fc_1","name":"shell","arguments":"{\"cmd\":\"ls\"}","call_id":"call_1"}}"#.into(),
            r#"{"timestamp":"2026-01-02T00:00:04Z","type":"response_item","payload":{"type":"function_call_output","id":"fco_1","call_id":"call_1","output":"file.rs"}}"#.into(),
            r#"{"timestamp":"2026-01-02T00:00:05Z","type":"response_item","payload":{"type":"agent_message","id":"a1","content":[{"type":"output_text","text":"same words"}]}}"#.into(),
            r#"{"timestamp":"2026-01-02T00:00:06Z","type":"response_item","payload":{"type":"agent_message","id":"a2","content":[{"type":"output_text","text":"same words"}]}}"#.into(),
            r#"{"timestamp":"2026-01-02T00:00:07Z","type":"response_item","payload":{"type":"message","role":"developer","id":"dev1","content":[{"type":"input_text","text":"instructions"}]}}"#.into(),
            r#"{"timestamp":"2026-01-02T00:00:08Z","type":"response_item","payload":{"type":"reasoning","id":"r1","encrypted_content":"abc"}}"#.into(),
            r#"{"timestamp":"2026-01-02T00:00:09Z","type":"event_msg","payload":{"type":"task_started"}}"#.into(),
            r#"{"timestamp":"2026-01-02T00:00:10Z","type":"event_msg","payload":{"type":"task_complete"}}"#.into(),
            r#"{"timestamp":"2026-01-02T00:00:11Z","type":"turn_context","payload":{"cwd":"/work/codex"}}"#.into(),
            r#"{"timestamp":"2026-01-02T00:00:12Z","type":"token_count","payload":{"total":3}}"#.into(),
        ],
    );

    let before = [
        fs::read(&db_path).unwrap(),
        fs::read(&claude_path).unwrap(),
        fs::read(&rollout).unwrap(),
    ];
    let conn = open_index(&data);
    scan_at(&conn, &data, Some(&leveler), Some(&claude), Some(&codex));
    assert_eq!(session_count(&conn), 3);
    scan_at(&conn, &data, Some(&leveler), Some(&claude), Some(&codex));
    assert_eq!(session_count(&conn), 3);

    let page = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: None,
            project: None,
            search: None,
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    assert_eq!(page.items.len(), 3);
    let leveler_item = page
        .items
        .iter()
        .find(|item| item.agent == "codeleveler")
        .unwrap();
    assert_eq!(leveler_item.native_session_id, "lvl-1");
    let found = find_item(
        &conn,
        &data,
        "codeleveler",
        "lvl-1",
        &leveler_item.namespace,
    )
    .unwrap()
    .expect("an indexed session can be looked up without paging");
    assert_eq!(found.title, leveler_item.title);
    assert_eq!(found.project, leveler_item.project);
    assert!(find_item(&conn, &data, "codeleveler", "lvl-1", "elsewhere")
        .unwrap()
        .is_none());
    assert_eq!(leveler_item.title, "Plan the parser");
    assert_eq!(leveler_item.title_source, "goal");
    assert_eq!(leveler_item.cwd, "/work/leveler");
    assert_eq!(leveler_item.native_history_status, "running");
    assert_eq!(leveler_item.runtime_status, "unknown");
    assert!(!leveler_item.runtime_verified);
    assert!(!leveler_item.capabilities.muxlayer_resume);
    assert!(leveler_item.capabilities.native_resume_supported);
    assert!(leveler_item.capabilities.read_history);

    let claude_item = page
        .items
        .iter()
        .find(|item| item.agent == "claude-code")
        .unwrap();
    assert_eq!(claude_item.native_session_id, "sid-1");
    assert_eq!(claude_item.title, "Fix parser");
    assert_eq!(claude_item.title_source, "ai_title");
    assert_eq!(claude_item.cwd, "/work/app");

    let codex_item = page
        .items
        .iter()
        .find(|item| item.agent == "codex")
        .unwrap();
    assert_eq!(codex_item.native_session_id, "thread-1");
    assert_eq!(codex_item.title, "ship it");
    // 旧版本把 Codex 塞进对话的环境信息当成标题存了下来。升级后重建,不留着。
    conn.execute(
        "UPDATE session_host_sessions SET title = '<environment_context> <cwd>/work'
         WHERE agent = 'codex'",
        [],
    )
    .unwrap();
    crate::storage::migrations::run_migrations(&conn).unwrap();
    scan_at(&conn, &data, Some(&leveler), Some(&claude), Some(&codex));
    let rebuilt: String = conn
        .query_row(
            "SELECT title FROM session_host_sessions WHERE agent = 'codex'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rebuilt, "ship it");
    assert_eq!(codex_item.native_history_status, "completed");
    assert_eq!(codex_item.runtime_status, "unknown");
    assert!(!codex_item.namespace.contains("rollout"));

    let leveler_read = read_page(
        &conn,
        &data,
        SessionReadQuery {
            device_id: None,
            agent: "codeleveler".into(),
            native_session_id: "lvl-1".into(),
            namespace: leveler_item.namespace.clone(),
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    assert!(leveler_read
        .messages
        .iter()
        .any(|message| message.id == "m:7" && message.role == "user"));
    assert!(leveler_read
        .messages
        .iter()
        .all(|message| message.id != "snap-uuid"));
    assert!(leveler_read.messages.iter().any(
        |message| message.role == "assistant" && message.tool_name.as_deref() == Some("shell")
    ));
    assert!(leveler_read
        .messages
        .iter()
        .any(|message| message.role == "system" && message.auxiliary));
    assert_eq!(leveler_read.runtime_status, "unknown");

    let claude_read = read_page(
        &conn,
        &data,
        SessionReadQuery {
            device_id: None,
            agent: "claude-code".into(),
            native_session_id: "sid-1".into(),
            namespace: claude_item.namespace.clone(),
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    assert!(claude_read
        .messages
        .iter()
        .any(|message| message.role == "user" && message.text == "please fix"));
    assert!(
        claude_read
            .messages
            .iter()
            .any(|message| message.role == "assistant"
                && message.tool_name.as_deref() == Some("edit"))
    );
    assert!(claude_read
        .messages
        .iter()
        .any(|message| message.id == "u3" && message.role == "tool"));
    assert!(claude_read
        .messages
        .iter()
        .all(|message| !message.text.contains("sk-test-secret-value")));

    let codex_read = read_page(
        &conn,
        &data,
        SessionReadQuery {
            device_id: None,
            agent: "codex".into(),
            native_session_id: "thread-1".into(),
            namespace: codex_item.namespace.clone(),
            cursor: None,
            limit: Some(20),
        },
    )
    .unwrap();
    let user_ship = codex_read
        .messages
        .iter()
        .filter(|message| message.role == "user" && message.text == "ship it")
        .count();
    assert_eq!(user_ship, 1);
    assert!(codex_read
        .messages
        .iter()
        .any(|message| message.id == "fc_1"));
    assert!(codex_read
        .messages
        .iter()
        .any(|message| message.id == "fco_1"));
    assert_eq!(
        codex_read
            .messages
            .iter()
            .filter(|message| message.text == "same words")
            .count(),
        2
    );
    assert!(codex_read
        .messages
        .iter()
        .any(|message| message.role == "system" && message.text == "instructions"));
    assert!(codex_read.messages.iter().all(|message| message.id != "r1"));

    let index_bytes = fs::read(data.join("agentgate.db")).unwrap();
    assert!(!index_bytes
        .windows(20)
        .any(|window| window == b"sk-test-secret-value"));
    assert_eq!(fs::read(&db_path).unwrap(), before[0]);
    assert_eq!(fs::read(&claude_path).unwrap(), before[1]);
    assert_eq!(fs::read(&rollout).unwrap(), before[2]);
    let _ = (leveler, claude, codex);
}

#[test]
fn identity_survives_rescan_restart_move_and_conflict() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let claude = dir.path().join("projects");
    let file = claude.join("alpha").join("sid-a.jsonl");
    write_jsonl(
        &file,
        &[claude_line(
            "user",
            "sid-a",
            "ua",
            "/work/alpha",
            "2026-02-01T00:00:00Z",
            "alpha work",
        )],
    );
    let other = claude.join("beta").join("sid-a.jsonl");
    write_jsonl(
        &other,
        &[claude_line(
            "user",
            "sid-a",
            "ub",
            "/work/beta",
            "2026-02-02T00:00:00Z",
            "beta work",
        )],
    );
    let conn = open_index(&data);
    scan_at(&conn, &data, None, Some(&claude), None);
    assert_eq!(session_count(&conn), 2);
    let first = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: Some("claude-code".into()),
            project: None,
            search: None,
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    let device = first.device_id.clone();
    assert!(first
        .items
        .iter()
        .all(|item| item.native_session_id == "sid-a"));
    assert_ne!(first.items[0].namespace, first.items[1].namespace);

    let moved = claude.join("alpha").join("moved.jsonl");
    fs::rename(&file, &moved).unwrap();
    scan_at(&conn, &data, None, Some(&claude), None);
    assert_eq!(session_count(&conn), 2);
    let alpha = first
        .items
        .iter()
        .find(|item| item.namespace.contains("alpha"))
        .unwrap();
    let stored = load_session(&conn, &device, "claude-code", "sid-a", &alpha.namespace)
        .unwrap()
        .unwrap();
    assert_eq!(stored.locator.path, moved.display().to_string());

    let duplicate = claude.join("alpha").join("copy.jsonl");
    fs::copy(&moved, &duplicate).unwrap();
    scan_at(&conn, &data, None, Some(&claude), None);
    assert_eq!(session_count(&conn), 2);
    let stored = load_session(&conn, &device, "claude-code", "sid-a", &alpha.namespace)
        .unwrap()
        .unwrap();
    assert!(stored.conflict);
    assert_eq!(stored.locator.path, moved.display().to_string());
    let conflicts: i64 = conn
        .query_row("SELECT COUNT(*) FROM session_host_conflicts", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert!(conflicts >= 1);

    let db_path = data.join("agentgate.db");
    let device_file = fs::read_to_string(data.join("session-host-device-id")).unwrap();
    drop(conn);
    fs::remove_file(&db_path).unwrap();
    fs::remove_file(data.join("agentgate.db-wal")).ok();
    fs::remove_file(data.join("agentgate.db-shm")).ok();
    let conn = open_index(&data);
    scan_at(&conn, &data, None, Some(&claude), None);
    let again = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: None,
            project: None,
            search: None,
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    assert_eq!(again.device_id, device_file.trim());
    assert_eq!(session_count(&conn), 2);

    conn.execute("UPDATE session_host_scan SET status = 'running'", [])
        .unwrap();
    let report = scan_with_roots(&conn, &roots(&data, None, Some(&claude), None)).unwrap();
    assert_eq!(report.previous_status.as_deref(), Some("interrupted"));
    assert_eq!(session_count(&conn), 2);
    assert_eq!(report.status, "completed");
}

#[test]
fn incremental_jsonl_and_sqlite_updates_are_visible() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let claude = dir.path().join("projects");
    let path = claude.join("app").join("sid-inc.jsonl");
    let first = claude_line(
        "user",
        "sid-inc",
        "u1",
        "/work/app",
        "2026-03-01T00:00:00Z",
        "first line",
    );
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    let mut partial = fs::File::create(&path).unwrap();
    write!(partial, "{first}\n{{\"type\":\"user\"").unwrap();
    drop(partial);
    let conn = open_index(&data);
    scan_at(&conn, &data, None, Some(&claude), None);
    let listed = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: Some("claude-code".into()),
            project: None,
            search: None,
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    assert_eq!(listed.items.len(), 1);
    assert_eq!(listed.items[0].title, "first line");
    assert!(listed.items[0].message_count >= 1);
    let stored = load_session(
        &conn,
        &listed.device_id,
        "claude-code",
        "sid-inc",
        &listed.items[0].namespace,
    )
    .unwrap()
    .unwrap();
    assert!(stored.tail_held);
    assert_eq!(stored.bad_line_count, 0);

    scan_at(&conn, &data, None, Some(&claude), None);
    let stored = load_session(
        &conn,
        &listed.device_id,
        "claude-code",
        "sid-inc",
        &listed.items[0].namespace,
    )
    .unwrap()
    .unwrap();
    assert!(stored.tail_held);
    assert_eq!(stored.bad_line_count, 0);

    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(file, r#","sessionId":"sid-inc","uuid":"u2","message":{{"role":"user","content":[{{"type":"text","text":"second line"}}]}}}}"#).unwrap();
    drop(file);
    scan_at(&conn, &data, None, Some(&claude), None);
    scan_at(&conn, &data, None, Some(&claude), None);
    let stored = load_session(
        &conn,
        &listed.device_id,
        "claude-code",
        "sid-inc",
        &listed.items[0].namespace,
    )
    .unwrap()
    .unwrap();
    assert!(!stored.tail_held);
    assert_eq!(stored.title, "first line");
    let page = read_page(
        &conn,
        &data,
        SessionReadQuery {
            device_id: None,
            agent: "claude-code".into(),
            native_session_id: "sid-inc".into(),
            namespace: listed.items[0].namespace.clone(),
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    assert!(page
        .messages
        .iter()
        .any(|message| message.text == "second line"));

    let bad = claude.join("app").join("sid-bad.jsonl");
    write_jsonl(
        &bad,
        &[
            claude_line(
                "user",
                "sid-bad",
                "b1",
                "/work/app",
                "2026-03-02T00:00:00Z",
                "kept",
            ),
            "NOT-JSON SECRET-LINE-BODY".into(),
            claude_line(
                "assistant",
                "sid-bad",
                "b2",
                "/work/app",
                "2026-03-02T00:00:02Z",
                "also kept",
            ),
        ],
    );
    scan_at(&conn, &data, None, Some(&claude), None);
    let bad_item = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: None,
            project: None,
            search: Some("kept".into()),
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    let bad_row = bad_item
        .items
        .iter()
        .find(|item| item.native_session_id == "sid-bad")
        .unwrap();
    assert_eq!(bad_row.read_status, "partial");
    assert!(!bad_row
        .last_error
        .as_deref()
        .unwrap_or("")
        .contains("SECRET-LINE-BODY"));
    let shorter = format!(
        "{}\n",
        claude_line(
            "user",
            "sid-bad",
            "b1",
            "/work/app",
            "2026-03-02T00:00:00Z",
            "kept"
        )
    );
    fs::write(&bad, shorter).unwrap();
    scan_at(&conn, &data, None, Some(&claude), None);
    let healed = load_session(
        &conn,
        &bad_item.device_id,
        "claude-code",
        "sid-bad",
        &bad_row.namespace,
    )
    .unwrap()
    .unwrap();
    assert_eq!(healed.read_status, "readable");
    assert!(healed.last_error.is_none());

    let leveler = dir.path().join("leveler");
    let db_path = leveler.join("state/projects/demo/sessions.db");
    leveler_db(
        &db_path,
        "lvl-inc",
        "Old goal",
        "interrupted",
        &leveler_payload("user", "user_input", "old text"),
    );
    scan_at(&conn, &data, Some(&leveler), Some(&claude), None);
    let writer = Connection::open(&db_path).unwrap();
    writer
        .execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_autocheckpoint=0;")
        .unwrap();
    writer
        .execute(
            "UPDATE sessions SET goal = 'New goal', status = 'completed' WHERE id = 'lvl-inc'",
            [],
        )
        .unwrap();
    writer.execute(
        "INSERT INTO session_messages (id, session_id, ordinal, payload, created_at) VALUES (11, 'lvl-inc', 2, ?1, '2026-03-03T00:00:00Z')",
        params![leveler_payload("assistant", "model", "wal text")],
    ).unwrap();
    let db_before = fs::read(&db_path).unwrap();
    let wal_path = PathBuf::from(format!("{}-wal", db_path.display()));
    let wal_before = fs::read(&wal_path).unwrap_or_default();
    scan_at(&conn, &data, Some(&leveler), Some(&claude), None);
    let leveler_item = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: Some("codeleveler".into()),
            project: None,
            search: None,
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap()
    .items
    .into_iter()
    .find(|item| item.native_session_id == "lvl-inc")
    .unwrap();
    assert_eq!(leveler_item.title, "New goal");
    assert_eq!(leveler_item.native_history_status, "completed");
    let read = read_page(
        &conn,
        &data,
        SessionReadQuery {
            device_id: None,
            agent: "codeleveler".into(),
            native_session_id: "lvl-inc".into(),
            namespace: leveler_item.namespace,
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    assert!(read
        .messages
        .iter()
        .any(|message| message.text == "wal text"));
    assert_eq!(fs::read(&db_path).unwrap(), db_before);
    assert_eq!(fs::read(&wal_path).unwrap_or_default(), wal_before);
    drop(writer);
}

#[test]
fn source_errors_do_not_hide_other_sessions() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let leveler = dir.path().join("leveler");
    let good = leveler.join("state/projects/good/sessions.db");
    let bad = leveler.join("state/projects/bad/sessions.db");
    leveler_db(
        &good,
        "lvl-good",
        "Good goal",
        "completed",
        &leveler_payload("user", "user_input", "good text"),
    );
    fs::create_dir_all(bad.parent().unwrap()).unwrap();
    fs::write(&bad, b"this is not a database").unwrap();
    let claude = dir.path().join("missing-projects");
    let codex = dir.path().join("codex");
    let rollout = codex.join("sessions/2026/04/01/rollout-one.jsonl");
    write_jsonl(&rollout, &[
        r#"{"type":"session_meta","payload":{"id":"thread-ok","cwd":"/work/ok","timestamp":"2026-04-01T00:00:00Z"}}"#.into(),
        r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"only-user","content":"from events"}}}"#.into(),
        r#"{"type":"event_msg","payload":{"type":"task_started"}}"#.into(),
    ]);
    let conn = open_index(&data);
    let report = scan_with_roots(
        &conn,
        &roots(&data, Some(&leveler), Some(&claude), Some(&codex)),
    )
    .unwrap();
    assert_eq!(report.status, "completed_with_errors");
    assert!(report
        .source_errors
        .iter()
        .any(|error| error.availability == "unreadable"));
    assert!(report
        .agents
        .iter()
        .any(|note| note.agent == "claude-code" && note.availability == "absent"));
    let page = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: None,
            project: None,
            search: None,
            cursor: None,
            limit: Some(20),
        },
    )
    .unwrap();
    assert!(page.items.iter().any(
        |item| item.native_session_id == "lvl-good" && item.source_availability == "available"
    ));
    assert!(page.source_errors.iter().any(|error| {
        error.availability == "unreadable" && error.path.ends_with("bad/sessions.db")
    }));
    assert!(page
        .items
        .iter()
        .any(|item| item.native_session_id == "thread-ok"));
    let event_only = page
        .items
        .iter()
        .find(|item| item.native_session_id == "thread-ok")
        .unwrap();
    assert_ne!(event_only.native_history_status, "running");
    let read = read_page(
        &conn,
        &data,
        SessionReadQuery {
            device_id: None,
            agent: "codex".into(),
            native_session_id: "thread-ok".into(),
            namespace: event_only.namespace.clone(),
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    assert!(read
        .messages
        .iter()
        .any(|message| message.text == "from events"));

    fs::remove_file(&rollout).unwrap();
    scan_at(&conn, &data, Some(&leveler), Some(&claude), Some(&codex));
    let missing = load_session(
        &conn,
        &page.device_id,
        "codex",
        "thread-ok",
        &event_only.namespace,
    )
    .unwrap()
    .unwrap();
    assert_eq!(missing.source_availability, "missing");
    let still = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: Some("codeleveler".into()),
            project: None,
            search: None,
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    assert!(still
        .items
        .iter()
        .any(|item| item.native_session_id == "lvl-good" && item.read_status == "readable"));
    fs::create_dir_all(rollout.parent().unwrap()).unwrap();
    write_jsonl(&rollout, &[
        r#"{"type":"session_meta","payload":{"id":"thread-ok","cwd":"/work/ok","timestamp":"2026-04-01T00:00:00Z"}}"#.into(),
        r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"only-user","content":"from events"}}}"#.into(),
    ]);
    scan_at(&conn, &data, Some(&leveler), Some(&claude), Some(&codex));
    let restored = load_session(
        &conn,
        &page.device_id,
        "codex",
        "thread-ok",
        &event_only.namespace,
    )
    .unwrap()
    .unwrap();
    assert_eq!(restored.source_availability, "available");

    let unsupported = leveler.join("state/projects/odd/sessions.db");
    fs::create_dir_all(unsupported.parent().unwrap()).unwrap();
    let odd = Connection::open(&unsupported).unwrap();
    odd.execute_batch("CREATE TABLE sessions (goal TEXT);")
        .unwrap();
    drop(odd);
    scan_at(&conn, &data, Some(&leveler), None, None);
    let errors = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: None,
            project: None,
            search: None,
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    assert!(errors
        .source_errors
        .iter()
        .any(|error| error.availability == "unsupported_schema"));
    assert!(errors
        .items
        .iter()
        .any(|item| item.native_session_id == "lvl-good"));
}

#[test]
fn list_and_read_are_bounded_and_stable() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let claude = dir.path().join("projects");
    let mut lines = Vec::new();
    for index in 0..6 {
        lines.push(claude_line(
            "user",
            "sid-page",
            &format!("m{index}"),
            "/work/paged",
            &format!("2026-05-01T00:00:0{index}Z"),
            &format!("message {index}"),
        ));
    }
    write_jsonl(&claude.join("paged").join("sid-page.jsonl"), &lines);
    write_jsonl(
        &claude.join("other").join("sid-other.jsonl"),
        &[claude_line(
            "user",
            "sid-other",
            "o1",
            "/work/other",
            "2026-06-01T00:00:00Z",
            "other project",
        )],
    );
    let conn = open_index(&data);
    scan_at(&conn, &data, None, Some(&claude), None);
    let first = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: Some("claude-code".into()),
            project: None,
            search: None,
            cursor: None,
            limit: Some(1),
        },
    )
    .unwrap();
    assert_eq!(first.items.len(), 1);
    assert!(first.next_cursor.is_some());
    let second = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: Some("claude-code".into()),
            project: None,
            search: None,
            cursor: first.next_cursor.clone(),
            limit: Some(1),
        },
    )
    .unwrap();
    assert_ne!(
        first.items[0].native_session_id,
        second.items[0].native_session_id
    );
    let found = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: None,
            project: Some("/work/other".into()),
            search: Some("other".into()),
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    assert_eq!(found.items.len(), 1);
    assert_eq!(found.items[0].native_session_id, "sid-other");
    let none = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: None,
            project: None,
            search: Some("%".into()),
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    assert!(none.items.is_empty());
    let invalid = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: None,
            project: None,
            search: None,
            cursor: Some("nope".into()),
            limit: Some(10),
        },
    );
    assert!(invalid.is_err());

    let item = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: None,
            project: None,
            search: Some("message 5".into()),
            cursor: None,
            limit: Some(5),
        },
    )
    .unwrap()
    .items
    .pop()
    .unwrap();
    let page = read_page(
        &conn,
        &data,
        SessionReadQuery {
            device_id: None,
            agent: "claude-code".into(),
            native_session_id: item.native_session_id.clone(),
            namespace: item.namespace.clone(),
            cursor: None,
            limit: Some(2),
        },
    )
    .unwrap();
    assert_eq!(page.messages.len(), 2);
    assert_eq!(page.messages[0].text, "message 4");
    assert_eq!(page.messages[1].text, "message 5");
    assert!(page.older_cursor.is_some());
    let older = read_page(
        &conn,
        &data,
        SessionReadQuery {
            device_id: None,
            agent: "claude-code".into(),
            native_session_id: item.native_session_id.clone(),
            namespace: item.namespace.clone(),
            cursor: page.older_cursor.clone(),
            limit: Some(2),
        },
    )
    .unwrap();
    assert_eq!(older.messages.last().unwrap().text, "message 3");
    let wrong = read_page(
        &conn,
        &data,
        SessionReadQuery {
            device_id: Some("someone-else".into()),
            agent: "claude-code".into(),
            native_session_id: item.native_session_id,
            namespace: item.namespace,
            cursor: None,
            limit: Some(2),
        },
    );
    assert!(wrong.is_err());

    conn.execute(
        "UPDATE session_host_sessions SET capabilities_json = '{\"muxlayer_resume\":true}', runtime_status = 'running', runtime_verified = 1",
        [],
    )
    .unwrap();
    let tampered = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: None,
            project: None,
            search: None,
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    assert!(tampered
        .items
        .iter()
        .all(|item| !item.capabilities.muxlayer_resume
            && item.runtime_status == "unknown"
            && !item.runtime_verified));
}

#[test]
fn codex_subagent_file_keeps_its_own_id_and_response_items_replace_events() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let codex = dir.path().join("codex");
    let path = codex.join("sessions/2026/07/01/rollout-child.jsonl");
    write_jsonl(&path, &[
        r#"{"type":"session_meta","payload":{"id":"child","cwd":"/work/child","timestamp":"2026-07-01T00:00:00Z","parent_thread_id":"parent","thread_source":"subagent"}}"#.into(),
        r#"{"type":"session_meta","payload":{"id":"parent","cwd":"/work/parent","timestamp":"2026-07-01T00:00:01Z"}}"#.into(),
        r#"{"type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"event-only","content":"event copy"}}}"#.into(),
    ]);
    let conn = open_index(&data);
    scan_at(&conn, &data, None, None, Some(&codex));
    assert_eq!(session_count(&conn), 1);
    let item = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: Some("codex".into()),
            project: None,
            search: None,
            cursor: None,
            limit: Some(5),
        },
    )
    .unwrap()
    .items
    .pop()
    .unwrap();
    assert_eq!(item.native_session_id, "child");
    let native: serde_json::Value = conn
        .query_row(
            "SELECT native_json FROM session_host_sessions WHERE native_session_id = 'child'",
            [],
            |row| row.get::<_, String>(0),
        )
        .unwrap()
        .parse()
        .unwrap();
    assert_eq!(native["parent_thread_id"], "parent");

    let mut file = fs::OpenOptions::new().append(true).open(&path).unwrap();
    writeln!(file, r#"{{"type":"response_item","payload":{{"type":"message","role":"user","id":"msg_real","content":[{{"type":"input_text","text":"real user"}}]}}}}"#).unwrap();
    drop(file);
    scan_at(&conn, &data, None, None, Some(&codex));
    assert_eq!(session_count(&conn), 1);
    let read = read_page(
        &conn,
        &data,
        SessionReadQuery {
            device_id: None,
            agent: "codex".into(),
            native_session_id: "child".into(),
            namespace: item.namespace,
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    assert!(read.messages.iter().any(|message| message.id == "msg_real"));
    assert!(read
        .messages
        .iter()
        .all(|message| message.id != "event-only"));
}

#[test]
fn migration_keeps_gateway_rows_and_schema_version() {
    let conn = Connection::open_in_memory().unwrap();
    run_migrations(&conn).unwrap();
    assert_eq!(user_version(&conn), 12);
    conn.execute(
        "INSERT INTO agent_sessions (session_id, agent, provider_session_id, cwd, mode, active_task_id, created_at, updated_at)
         VALUES ('keep-me', 'codex', NULL, '/work', 'ask', NULL, 't', 't')",
        [],
    )
    .unwrap();
    run_migrations(&conn).unwrap();
    let kept: String = conn
        .query_row("SELECT session_id FROM agent_sessions", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(kept, "keep-me");
    assert_eq!(user_version(&conn), 12);
    let tables: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE name = 'session_host_sessions'",
            [],
            |row| row.get(0),
        )
        .unwrap();
    assert_eq!(tables, 1);
}

#[test]
fn session_host_sources_do_not_spawn_or_listen() {
    let root = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/session_host");
    for entry in fs::read_dir(&root).unwrap() {
        let path = entry.unwrap().path();
        let name = path
            .file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("");
        if name == "tests.rs" || name == "leveler_control.rs" {
            continue;
        }
        let text = fs::read_to_string(&path).unwrap();
        assert!(
            !text.contains("std::process::Command"),
            "{}",
            path.display()
        );
        assert!(!text.contains("Command::new"), "{}", path.display());
        assert!(!text.contains("TcpListener"), "{}", path.display());
        assert!(!text.contains("immutable=1"), "{}", path.display());
    }
    // 只有 Session Controller 可以拉起官方 leveler serve。历史扫描仍然不能起进程。
    let control = fs::read_to_string(root.join("leveler_control.rs")).unwrap();
    assert!(control.contains("Command::new"));
    assert!(
        !control.contains("TcpListener"),
        "runtime launch must not open a port"
    );
    assert!(!control.contains("auto-approve"));
    assert!(!control.contains("AutoApprove"));
    assert!(!control.contains("FullAccess"));
}

#[test]
fn a_busy_scan_does_not_start_a_second_one() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let conn = open_index(&data);
    super::scan::respect_lock_for_test(true);
    let _guard = super::scan::lock_for_test();
    let report = scan_with_roots(&conn, &roots(&data, None, None, None)).unwrap();
    assert_eq!(report.status, "running");
    assert_eq!(session_count(&conn), 0);
    drop(_guard);
    super::scan::respect_lock_for_test(false);
}

#[test]
fn empty_home_is_not_an_error_and_large_text_is_truncated() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let claude = dir.path().join("projects");
    fs::create_dir_all(&claude).unwrap();
    let marker = "MARKER-END-9000";
    let text = format!("{}{marker}", "x".repeat(9_000));
    let line = format!(
        r#"{{"type":"user","sessionId":"sid-long","uuid":"long","cwd":"/work/long","timestamp":"2026-08-01T00:00:00Z","message":{{"role":"user","content":[{{"type":"text","text":"{text}"}}]}}}}"#
    );
    write_jsonl(&claude.join("long").join("sid-long.jsonl"), &[line]);
    let conn = open_index(&data);
    let report = scan_with_roots(
        &conn,
        &roots(
            &data,
            Some(&dir.path().join("no-leveler")),
            Some(&claude),
            Some(&dir.path().join("no-codex")),
        ),
    )
    .unwrap();
    assert_eq!(report.status, "completed");
    let read = read_page(
        &conn,
        &data,
        SessionReadQuery {
            device_id: None,
            agent: "claude-code".into(),
            native_session_id: "sid-long".into(),
            namespace: list_page(
                &conn,
                &data,
                SessionListQuery {
                    agent: None,
                    project: None,
                    search: None,
                    cursor: None,
                    limit: Some(5),
                },
            )
            .unwrap()
            .items[0]
                .namespace
                .clone(),
            cursor: None,
            limit: Some(5),
        },
    )
    .unwrap();
    assert!(read.messages[0].text_truncated);
    assert_eq!(read.messages[0].text.chars().count(), 8_000);
    assert!(!read.messages[0].text.contains(marker));
    let index = fs::read(data.join("agentgate.db")).unwrap();
    assert!(!index
        .windows(marker.len())
        .any(|window| window == marker.as_bytes()));
}

#[cfg(unix)]
#[test]
fn permission_denied_is_explicit() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let claude = dir.path().join("projects");
    let path = claude.join("locked").join("sid-lock.jsonl");
    write_jsonl(
        &path,
        &[claude_line(
            "user",
            "sid-lock",
            "lk",
            "/work/locked",
            "2026-09-01T00:00:00Z",
            "hidden",
        )],
    );
    let conn = open_index(&data);
    scan_at(&conn, &data, None, Some(&claude), None);
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    scan_at(&conn, &data, None, Some(&claude), None);
    let item = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: None,
            project: None,
            search: None,
            cursor: None,
            limit: Some(5),
        },
    )
    .unwrap()
    .items
    .pop()
    .unwrap();
    assert_eq!(item.source_availability, "permission_denied");
    assert_ne!(item.read_status, "readable");
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    scan_at(&conn, &data, None, Some(&claude), None);
    let restored = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: None,
            project: None,
            search: None,
            cursor: None,
            limit: Some(5),
        },
    )
    .unwrap();
    assert!(restored
        .source_errors
        .iter()
        .all(|error| error.availability != "permission_denied"));
    let item = restored
        .items
        .into_iter()
        .find(|item| item.native_session_id == "sid-lock")
        .unwrap();
    assert_eq!(item.read_status, "readable");
    assert_eq!(item.source_availability, "available");
}

#[cfg(unix)]
#[test]
fn codex_permission_restore_rereads_without_mtime_change() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let codex = dir.path().join("codex");
    let path = codex.join("sessions/2026/01/02/rollout-lock.jsonl");
    write_jsonl(
        &path,
        &[
            r#"{"timestamp":"2026-01-02T00:00:00Z","type":"session_meta","payload":{"id":"thread-lock","cwd":"/work/codex","timestamp":"2026-01-02T00:00:00Z"}}"#.into(),
            r#"{"timestamp":"2026-01-02T00:00:01Z","type":"response_item","payload":{"type":"message","role":"user","id":"cu","content":[{"type":"input_text","text":"locked"}]}}"#.into(),
        ],
    );
    let conn = open_index(&data);
    scan_at(&conn, &data, None, None, Some(&codex));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o000)).unwrap();
    scan_at(&conn, &data, None, None, Some(&codex));
    fs::set_permissions(&path, fs::Permissions::from_mode(0o644)).unwrap();
    scan_at(&conn, &data, None, None, Some(&codex));
    let restored = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: Some("codex".into()),
            project: None,
            search: None,
            cursor: None,
            limit: Some(5),
        },
    )
    .unwrap();
    let item = restored
        .items
        .into_iter()
        .find(|item| item.native_session_id == "thread-lock")
        .unwrap();
    assert_eq!(item.read_status, "readable");
    assert_eq!(item.source_availability, "available");
}

#[test]
fn readonly_scan_does_not_create_wal_sidecars() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let leveler = dir.path().join("leveler");
    let db = leveler.join("state/projects/plain/sessions.db");
    leveler_db(
        &db,
        "lvl-plain",
        "Plain goal",
        "completed",
        &leveler_payload("user", "user_input", "plain text"),
    );
    let writer = Connection::open(&db).unwrap();
    writer
        .execute_batch("PRAGMA journal_mode=WAL; PRAGMA wal_checkpoint(TRUNCATE);")
        .unwrap();
    drop(writer);
    let wal = PathBuf::from(format!("{}-wal", db.display()));
    let shm = PathBuf::from(format!("{}-shm", db.display()));
    let _ = fs::remove_file(&wal);
    let _ = fs::remove_file(&shm);
    let conn = open_index(&data);
    scan_at(&conn, &data, Some(&leveler), None, None);
    assert!(!wal.exists());
    assert!(!shm.exists());
    let page = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: Some("codeleveler".into()),
            project: None,
            search: None,
            cursor: None,
            limit: Some(5),
        },
    )
    .unwrap();
    assert!(page
        .items
        .iter()
        .all(|item| item.native_session_id != "lvl-plain"));
    assert!(page.source_errors.iter().any(|error| {
        error.availability == "unreadable" && error.message.contains("-wal file is absent")
    }));
}

#[test]
fn replacing_a_longer_jsonl_does_not_keep_the_old_id() {
    let dir = tempfile::tempdir().unwrap();
    let data = dir.path().join("data");
    fs::create_dir_all(&data).unwrap();
    let claude = dir.path().join("projects");
    let path = claude.join("proj").join("sid-a.jsonl");
    write_jsonl(
        &path,
        &[claude_line(
            "user",
            "sid-a",
            "a1",
            "/work/a",
            "2026-03-01T00:00:00Z",
            "first body",
        )],
    );
    let conn = open_index(&data);
    scan_at(&conn, &data, None, Some(&claude), None);
    let original = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: Some("claude-code".into()),
            project: None,
            search: None,
            cursor: None,
            limit: Some(5),
        },
    )
    .unwrap()
    .items
    .pop()
    .unwrap();
    assert_eq!(original.native_session_id, "sid-a");
    write_jsonl(
        &path,
        &[
            claude_line(
                "user",
                "sid-b",
                "b1",
                "/work/a",
                "2026-03-02T00:00:00Z",
                "replaced body",
            ),
            claude_line(
                "assistant",
                "sid-b",
                "b2",
                "/work/a",
                "2026-03-02T00:00:01Z",
                "replaced reply",
            ),
            claude_line(
                "user",
                "sid-b",
                "b3",
                "/work/a",
                "2026-03-02T00:00:02Z",
                "still the new session",
            ),
        ],
    );
    scan_at(&conn, &data, None, Some(&claude), None);
    let old = load_session(
        &conn,
        &original.device_id,
        "claude-code",
        "sid-a",
        &original.namespace,
    )
    .unwrap()
    .unwrap();
    assert_eq!(old.source_availability, "missing");
    assert_eq!(
        old.last_error.as_deref(),
        Some("source file now contains a different session")
    );
    let page = list_page(
        &conn,
        &data,
        SessionListQuery {
            agent: Some("claude-code".into()),
            project: None,
            search: None,
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    let current = page
        .items
        .iter()
        .find(|item| item.native_session_id == "sid-b")
        .unwrap();
    assert_eq!(current.source_availability, "available");
    assert_eq!(session_count(&conn), 2);
    let read = read_page(
        &conn,
        &data,
        SessionReadQuery {
            device_id: None,
            agent: "claude-code".into(),
            native_session_id: "sid-b".into(),
            namespace: current.namespace.clone(),
            cursor: None,
            limit: Some(10),
        },
    )
    .unwrap();
    assert!(read
        .messages
        .iter()
        .any(|message| message.text == "replaced body"));
    assert!(read
        .messages
        .iter()
        .all(|message| message.text != "first body"));
}

#[test]
fn dogfood_real_homes_redacted() {
    if std::env::var("MUXLAYER_SESSION_DOGFOOD").ok().as_deref() != Some("1") {
        return;
    }
    let before = agent_process_ids();
    let dir = tempfile::tempdir().unwrap();
    let conn = open_index(dir.path());
    let report = scan(&conn, dir.path()).unwrap();
    let counts = dogfood_counts(&conn);
    println!(
        "DOGFOOD status={} sessions_seen={} source_errors={}",
        report.status,
        report.sessions_seen,
        report.source_errors.len()
    );
    for (agent, count) in &counts {
        println!("DOGFOOD agent={agent} count={count}");
    }
    let availability = dogfood_availability(&conn);
    for (agent, availability, count) in &availability {
        println!("DOGFOOD source agent={agent} availability={availability} count={count}");
    }
    for agent in ["codeleveler", "claude-code", "codex"] {
        let count = counts
            .iter()
            .find(|(name, _)| name == agent)
            .map(|(_, count)| *count)
            .unwrap_or(0);
        let problems = availability
            .iter()
            .filter(|(name, availability, _)| {
                name == agent && availability != "available" && availability != "absent"
            })
            .count();
        assert!(
            count > 0 || problems > 0,
            "{agent} produced neither sessions nor a source error"
        );
        let candidates = dogfood_candidates(&conn, agent);
        if candidates.is_empty() {
            println!("DOGFOOD agent={agent} readable_with_messages=0");
            continue;
        }
        let mut matched = false;
        for (native_id, namespace, cursor) in candidates {
            let mut roles = std::collections::BTreeMap::<String, usize>::new();
            let mut next = cursor;
            let mut read_status = String::new();
            let mut runtime = String::new();
            let mut verified = false;
            let mut seen = 0_usize;
            for _ in 0..4 {
                let read = read_page(
                    &conn,
                    dir.path(),
                    SessionReadQuery {
                        device_id: None,
                        agent: agent.into(),
                        native_session_id: native_id.clone(),
                        namespace: namespace.clone(),
                        cursor: next.clone(),
                        limit: Some(50),
                    },
                )
                .unwrap();
                read_status = read.read_status.clone();
                runtime = read.runtime_status.clone();
                verified = read.runtime_verified;
                seen += read.messages.len();
                for message in &read.messages {
                    *roles.entry(message.role.clone()).or_default() += 1;
                }
                next = read.older_cursor;
                if next.is_none() || (roles.contains_key("user") && roles.contains_key("assistant"))
                {
                    break;
                }
            }
            println!(
                "DOGFOOD sample agent={agent} id_prefix={} read_status={read_status} runtime={runtime} verified={verified} messages={seen} roles={roles:?}",
                native_id.chars().take(8).collect::<String>()
            );
            assert_eq!(runtime, "unknown");
            assert!(!verified);
            if roles.contains_key("user") && roles.contains_key("assistant") {
                matched = true;
                break;
            }
        }
        assert!(matched, "{agent} sample had no user and assistant");
    }
    for (agent, role, count) in dogfood_indexed_roles(&conn) {
        println!("DOGFOOD indexed agent={agent} role={role} count={count}");
    }
    let after = agent_process_ids();
    let started: Vec<_> = after.difference(&before).cloned().collect();
    println!("DOGFOOD new_agent_pids={}", started.len());
    assert!(started.is_empty(), "scan started agent pids: {started:?}");
    drop(conn);
    let conn = open_index(dir.path());
    let again = scan(&conn, dir.path()).unwrap();
    assert_eq!(again.sessions_seen, report.sessions_seen);
}

fn dogfood_counts(conn: &Connection) -> Vec<(String, i64)> {
    let mut stmt = conn
        .prepare("SELECT agent, COUNT(*) FROM session_host_sessions GROUP BY agent ORDER BY agent")
        .unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .map(|row| row.unwrap())
        .collect()
}

fn dogfood_availability(conn: &Connection) -> Vec<(String, String, i64)> {
    let mut stmt = conn
        .prepare(
            "SELECT agent, availability, COUNT(*) FROM session_host_sources GROUP BY agent, availability ORDER BY agent, availability",
        )
        .unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(|row| row.unwrap())
        .collect()
}

/// JSONL 索引里，优先挑「同一页 50 条里同时有 user 和 assistant」的会话，
/// 并把游标停在这个窗口上。CodeLeveler 没有消息索引，退回消息最多的会话。
fn dogfood_candidates(conn: &Connection, agent: &str) -> Vec<(String, String, Option<String>)> {
    let mut stmt = conn
        .prepare(
            "SELECT s.native_session_id, s.namespace, u.seq
             FROM session_host_sessions s
             JOIN session_host_messages u
               ON u.device_id = s.device_id AND u.agent = s.agent
              AND u.native_session_id = s.native_session_id AND u.namespace = s.namespace
              AND u.role = 'user'
             WHERE s.agent = ?1
               AND s.source_availability = 'available'
               AND s.read_status = 'readable'
               AND EXISTS (
                 SELECT 1 FROM session_host_messages a
                 WHERE a.device_id = s.device_id AND a.agent = s.agent
                   AND a.native_session_id = s.native_session_id
                   AND a.namespace = s.namespace AND a.role = 'assistant'
                   AND a.seq >= u.seq AND a.seq < u.seq + 50
               )
             ORDER BY s.message_count DESC, u.seq DESC
             LIMIT 4",
        )
        .unwrap();
    let preferred: Vec<_> = stmt
        .query_map(params![agent], |row| {
            let seq: i64 = row.get(2)?;
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                Some((seq + 50).to_string()),
            ))
        })
        .unwrap()
        .map(|row| row.unwrap())
        .collect();
    if !preferred.is_empty() {
        return preferred;
    }
    let mut fallback = conn
        .prepare(
            "SELECT native_session_id, namespace FROM session_host_sessions
             WHERE agent = ?1 AND source_availability = 'available' AND read_status = 'readable'
               AND message_count > 0
             ORDER BY message_count DESC LIMIT 8",
        )
        .unwrap();
    fallback
        .query_map(params![agent], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?, None))
        })
        .unwrap()
        .map(|row| row.unwrap())
        .collect()
}

fn dogfood_indexed_roles(conn: &Connection) -> Vec<(String, String, i64)> {
    let mut stmt = conn
        .prepare(
            "SELECT agent, role, COUNT(*) FROM session_host_messages
             GROUP BY agent, role ORDER BY agent, role",
        )
        .unwrap();
    stmt.query_map([], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))
        .unwrap()
        .map(|row| row.unwrap())
        .collect()
}

fn agent_process_ids() -> std::collections::BTreeSet<String> {
    let output = std::process::Command::new("ps")
        .args(["-ax", "-o", "pid=,command="])
        .output();
    let Ok(output) = output else {
        return std::collections::BTreeSet::new();
    };
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .filter_map(|line| {
            let line = line.trim();
            let (pid, command) = line.split_once(' ')?;
            let lower = command.to_lowercase();
            let looks_like_agent =
                lower.contains("leveler") || lower.contains("claude") || lower.contains("codex");
            let own_tool = lower.contains("cargo")
                || lower.contains("agentgate")
                || lower.contains("muxlayer");
            if looks_like_agent && !own_tool {
                Some(pid.to_string())
            } else {
                None
            }
        })
        .collect()
}

#[test]
fn resume_commands_come_only_from_clients_that_have_one() {
    use super::model::resume_command;
    assert_eq!(
        resume_command("claude-code", "0b5c-1").as_deref(),
        Some("claude --resume 0b5c-1")
    );
    assert_eq!(
        resume_command("codex_session", "0b5c-1").as_deref(),
        Some("codex resume 0b5c-1")
    );
    for client in [
        "codeleveler",
        "gateway",
        "mixed",
        "gemini-cli",
        "opencode",
        "",
    ] {
        assert_eq!(resume_command(client, "0b5c-1"), None, "{client}");
    }
    for id in ["", "a b", "a;rm -rf x", "$(id)", "--help"] {
        assert_eq!(resume_command("claude-code", id), None, "{id}");
    }
}

#[test]
fn the_list_says_how_it_is_sorted_and_how_to_resume() {
    let dir = tempfile::tempdir().unwrap();
    let conn = open_index(dir.path());
    let device = super::identity::device_id(&conn, dir.path()).unwrap();
    for (agent, id, updated) in [
        ("codex", "older", Some("2026-01-01T00:00:00Z")),
        ("claude-code", "newer", Some("2026-02-01T00:00:00Z")),
        ("codeleveler", "undated", None),
    ] {
        conn.execute(
            "INSERT INTO session_host_sessions
                (device_id, agent, native_session_id, namespace, title, title_source, project,
                 cwd, updated_at, locator_json, read_status, source_availability,
                 native_history_status, native_status_source, runtime_status, runtime_verified,
                 capabilities_json, native_json)
             VALUES (?1, ?2, ?3, 'ns', 't', 'goal', '', '', ?4, '{}', 'readable', 'available',
                     'unknown', '', 'unknown', 0, '{}', '{}')",
            params![device, agent, id, updated],
        )
        .unwrap();
    }
    let query = SessionListQuery {
        agent: None,
        project: None,
        search: None,
        cursor: None,
        limit: None,
    };
    let page = list_page(&conn, dir.path(), query).unwrap();
    assert_eq!(page.sort, super::model::SessionSort::UpdatedAtDesc);
    assert_eq!(page.attention_total as usize, page.attention.len());
    let resume: Vec<_> = page
        .items
        .iter()
        .map(|item| {
            (
                item.native_session_id.as_str(),
                item.resume_command.as_deref(),
            )
        })
        .collect();
    assert_eq!(
        resume,
        vec![
            ("newer", Some("claude --resume newer")),
            ("older", Some("codex resume older")),
            ("undated", None),
        ]
    );
}
