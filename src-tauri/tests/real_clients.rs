//! 真实客户端 → 真实网关 → 本机模拟供应商。默认不跑:
//!
//! ```text
//! MUXLAYER_LIVE_CLIENTS=<装有客户端的 bin 目录> MUXLAYER_LIVE_REPORT=<报告.json> \
//!   cargo test --test real_clients -- --ignored --nocapture
//! ```
//!
//! 配置由产品自己的接入功能写进隔离 HOME,不碰用户的真实配置。供应商是模拟的,
//! 所以它证明「客户端和网关能配合」,不能代替真实供应商验收。

// 接入功能只在桌面版里有；命令行版没有可测的。
#![cfg(feature = "desktop")]

mod common;

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use agentgate_lib::client_access::client_change::{self, ClientChangeRequest};
use agentgate_lib::client_access::client_registry::ClientId;
use agentgate_lib::client_access::client_status::{self, ClientConfigState, LastSuccess};
use agentgate_lib::models::request_log::{FailureKind, RequestOutcome, RequestQuery};
use agentgate_lib::storage;
use common::gateway_harness::{GatewayHarness, ProviderSpec};
use common::mock_upstream::MockUpstream;
use serde_json::{json, Value};

const REPLY: &str = "MUXLAYER-LIVE-OK";
const CLIENT_TIMEOUT: Duration = Duration::from_secs(150);

struct Live {
    id: ClientId,
    program: &'static str,
    args: &'static [&'static str],
}

const CLIENTS: [Live; 4] = [
    Live {
        id: ClientId::Codex,
        program: "codex",
        args: &["exec", "--skip-git-repo-check", "Say OK"],
    },
    Live {
        id: ClientId::ClaudeCode,
        program: "claude",
        args: &["-p", "Say OK"],
    },
    Live {
        id: ClientId::Gemini,
        program: "gemini",
        // 没信任过的文件夹里 Gemini CLI 不读自己的配置;信任由用户决定,界面上有提示。
        args: &["--skip-trust", "-p", "Say OK"],
    },
    Live {
        id: ClientId::OpenCode,
        program: "opencode",
        args: &["run", "Say OK"],
    },
];

struct Outcome {
    exit: Option<i32>,
    output: String,
    seconds: f64,
}

/// 环境变量全部清空,只给 PATH 和隔离 HOME:真实凭证进不来。
async fn run_client(live: &Live, program: &Path, cwd: &Path) -> Outcome {
    let started = Instant::now();
    let child = tokio::process::Command::new(program)
        .args(live.args)
        .current_dir(cwd)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap())
        .env("HOME", std::env::var("HOME").unwrap())
        .env("TERM", "dumb")
        .env("DISABLE_AUTOUPDATER", "1")
        .env("CLAUDE_CODE_DISABLE_NONESSENTIAL_TRAFFIC", "1")
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .expect("start client");
    let finished = tokio::time::timeout(CLIENT_TIMEOUT, child.wait_with_output()).await;
    let seconds = started.elapsed().as_secs_f64();
    match finished {
        Ok(Ok(out)) => Outcome {
            exit: out.status.code(),
            output: format!(
                "{}\n{}",
                String::from_utf8_lossy(&out.stdout),
                String::from_utf8_lossy(&out.stderr)
            ),
            seconds,
        },
        Ok(Err(e)) => Outcome {
            exit: None,
            output: format!("client error: {e}"),
            seconds,
        },
        Err(_) => Outcome {
            exit: None,
            output: "client timed out".into(),
            seconds,
        },
    }
}

fn connect(h: &GatewayHarness, client: ClientId) {
    let request = ClientChangeRequest::Connect {
        client,
        legacy_deepseek: None,
    };
    let preview = client_change::preview(&h.db, &request).unwrap();
    client_change::execute(&h.db, &request, &preview.fingerprint).unwrap();
}

fn point_settings_at(h: &GatewayHarness) {
    let port: i64 = h.gateway_url.rsplit(':').next().unwrap().parse().unwrap();
    h.db.get()
        .unwrap()
        .execute("UPDATE gateway_settings SET port = ?1", [port])
        .unwrap();
}

fn set_budget_exceeded(h: &GatewayHarness, is_exceeded: bool) {
    let conn = h.db.get().unwrap();
    conn.execute(
        "UPDATE gateway_settings SET cost_budget_enabled = ?1, cost_budget_threshold = 0.0000001,
                cost_budget_strategy = 'block'",
        [is_exceeded],
    )
    .unwrap();
    if is_exceeded {
        conn.execute(
            "UPDATE request_logs SET cost = 1.0 WHERE id = (SELECT MAX(id) FROM request_logs)",
            [],
        )
        .unwrap();
    }
    storage::request_logs::invalidate_cost_caches();
}

async fn rows_since(h: &GatewayHarness, skip: i64) -> Vec<(RequestOutcome, Option<FailureKind>)> {
    // 日志在后台写入,等它落完。
    tokio::time::sleep(Duration::from_millis(600)).await;
    let conn = h.db.get().unwrap();
    let page = storage::request_logs::list_requests(
        &conn,
        &RequestQuery {
            limit: Some(200),
            ..Default::default()
        },
    )
    .unwrap();
    let fresh = (page.total as i64 - skip).max(0) as usize;
    page.items
        .into_iter()
        .take(fresh)
        .map(|r| (r.outcome, r.failure_kind))
        .collect()
}

fn total(h: &GatewayHarness) -> i64 {
    let conn = h.db.get().unwrap();
    let page = storage::request_logs::list_requests(&conn, &RequestQuery::default()).unwrap();
    page.total as i64
}

fn tail(text: &str) -> String {
    let clean = text.trim();
    let start = clean.chars().count().saturating_sub(400);
    clean.chars().skip(start).collect()
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "需要真实客户端,见文件头"]
async fn real_clients_work_through_the_gateway() {
    let bin = PathBuf::from(std::env::var("MUXLAYER_LIVE_CLIENTS").expect("MUXLAYER_LIVE_CLIENTS"));
    let mut report = Vec::new();
    let mut problems = Vec::new();

    for live in &CLIENTS {
        let program = bin.join(live.program);
        let name = live.id.as_str();
        if !program.exists() {
            report.push(json!({"client": name, "status": "NOT_TESTED", "why": "没有安装"}));
            continue;
        }
        let first = MockUpstream::start().await;
        first.stub_chat_any("live-model", REPLY).await;
        let h =
            GatewayHarness::start(ProviderSpec::chat_only("custom", "live-model"), &first).await;
        point_settings_at(&h);
        let cwd = tempfile::tempdir().unwrap();
        let mut entry = serde_json::Map::new();
        let mut check = |key: &str, ok: bool, detail: Value| {
            if !ok {
                problems.push(format!("{name}/{key}: {detail}"));
            }
            entry.insert(key.into(), json!({"ok": ok, "detail": detail}));
        };

        connect(&h, live.id);
        let state = client_status::status(&h.db.get().unwrap(), live.id).unwrap();
        check(
            "connect",
            state.state == ClientConfigState::Connected,
            json!(state.state),
        );

        let chat = run_client(live, &program, cwd.path()).await;
        check(
            "chat",
            chat.exit == Some(0) && chat.output.contains(REPLY),
            json!({"exit": chat.exit, "seconds": chat.seconds, "requests": total(&h), "tail": tail(&chat.output)}),
        );
        check(
            "model_recognized",
            !chat.output.contains("unrecognized_model"),
            json!(null),
        );
        let after = client_status::status(&h.db.get().unwrap(), live.id).unwrap();
        check(
            "attributed",
            matches!(after.last_success, LastSuccess::Succeeded { .. }),
            json!(after.last_success),
        );

        let before = total(&h);
        set_budget_exceeded(&h, true);
        let blocked = run_client(live, &program, cwd.path()).await;
        let rows = rows_since(&h, before).await;
        set_budget_exceeded(&h, false);
        let is_all_blocked =
            !rows.is_empty() && rows.iter().all(|r| r.0 == RequestOutcome::Blocked);
        check(
            "budget_block",
            is_all_blocked && rows.len() <= 3,
            json!({"requests": rows.len(), "exit": blocked.exit, "seconds": blocked.seconds, "tail": tail(&blocked.output)}),
        );

        // 主力限流:同一台上游改为 429,备用接手。
        let limited = MockUpstream::start().await;
        limited
            .stub_chat_completions_err(429, json!({"error": {"message": "rate limited"}}))
            .await;
        let backup = MockUpstream::start().await;
        backup.stub_chat_any("backup-model", REPLY).await;
        h.db.get()
            .unwrap()
            .execute(
                "UPDATE providers SET base_url = ?1 WHERE id = ?2",
                [&limited.url(), &h.provider_id],
            )
            .unwrap();
        h.add_failover_candidate(&backup, "backup-model");
        let before = total(&h);
        let switched = run_client(live, &program, cwd.path()).await;
        let rows = rows_since(&h, before).await;
        check(
            "failover",
            switched.exit == Some(0)
                && switched.output.contains(REPLY)
                && rows
                    .iter()
                    .any(|r| r.0 == RequestOutcome::SucceededAfterSwitch),
            json!({"exit": switched.exit, "seconds": switched.seconds, "outcomes": rows.iter().map(|r| json!(r.0)).collect::<Vec<_>>(), "tail": tail(&switched.output)}),
        );

        let off = ClientChangeRequest::SwitchToOfficial { client: live.id };
        let preview = client_change::preview(&h.db, &off).unwrap();
        client_change::execute(&h.db, &off, &preview.fingerprint).unwrap();
        let state = client_status::status(&h.db.get().unwrap(), live.id).unwrap();
        check(
            "switch_back",
            state.state == ClientConfigState::NotConnected,
            json!(state.state),
        );
        entry.insert("client".into(), json!(name));
        report.push(Value::Object(entry));
        h.shutdown().await;
    }

    let text = serde_json::to_string_pretty(&report).unwrap();
    if let Ok(path) = std::env::var("MUXLAYER_LIVE_REPORT") {
        std::fs::write(path, &text).unwrap();
    }
    println!("{text}");
    assert!(problems.is_empty(), "{problems:#?}");
}
