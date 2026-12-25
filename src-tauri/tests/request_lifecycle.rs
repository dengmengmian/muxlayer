//! 一次客户端请求从进入网关到结束的完整记录:取消、预算拦截、故障切换。
//! 客户端走真实 HTTP,上游是离线假服务。

mod common;

use std::time::Duration;

use agentgate_lib::models::request_log::{FailureKind, RequestOutcome, RequestQuery};
use agentgate_lib::storage;
use common::gateway_harness::{GatewayHarness, ProviderSpec};
use common::mock_upstream::{start_trickle_sse_upstream, MockUpstream};
use serde_json::{json, Value};

type LogRow = (String, i64, Option<String>, Option<String>);

/// 日志是后台写入:轮询到至少 `min` 行再返回。
async fn wait_rows(h: &GatewayHarness, min: usize) -> Vec<LogRow> {
    let read = || {
        let conn = h.db.get().unwrap();
        let mut stmt = conn
            .prepare("SELECT request_id, status_code, provider, error_message FROM request_logs ORDER BY rowid")
            .unwrap();
        let rows = stmt
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .collect::<Result<Vec<LogRow>, _>>()
            .unwrap();
        rows
    };
    for _ in 0..100 {
        let rows = read();
        if rows.len() >= min {
            return rows;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    read()
}

fn responses_body(stream: bool) -> Value {
    json!({"model": "m1", "stream": stream,
           "input": [{"role": "user", "content": [{"type": "input_text", "text": "hi"}]}]})
}

fn messages_body(stream: bool) -> Value {
    json!({"model": "m1", "max_tokens": 64, "stream": stream,
           "messages": [{"role": "user", "content": "hi"}]})
}

/// 让今日花费超过预算,并设成「拦截」。
fn exceed_budget(h: &GatewayHarness) {
    let conn = h.db.get().unwrap();
    conn.execute(
        "UPDATE gateway_settings SET cost_budget_enabled = 1, cost_budget_threshold = 1.0,
                cost_budget_strategy = 'block'",
        [],
    )
    .unwrap();
    conn.execute(
        "INSERT INTO request_logs (id, request_id, timestamp, client, provider, model, route,
                status_code, latency_ms, cost, source)
         VALUES ('seed', 'seed', ?1, 'Codex', 'mock', 'm1', '/v1/responses', 200, 1, 5.0, 'gateway')",
        [chrono::Utc::now().to_rfc3339()],
    )
    .unwrap();
    storage::request_logs::invalidate_cost_caches();
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_before_first_byte_is_recorded_as_cancelled() {
    // 上游收到请求后 30 秒才出第一帧;客户端 300ms 就放弃。
    let mock = MockUpstream::start().await;
    let h = GatewayHarness::start(ProviderSpec::chat_only("custom", "m1"), &mock).await;
    let (slow, _) = start_trickle_sse_upstream(
        vec![String::new(), "data: [DONE]\n\n".into()],
        Duration::from_secs(30),
    )
    .await;
    h.db.get()
        .unwrap()
        .execute("UPDATE providers SET base_url = ?1", [&slow])
        .unwrap();

    let client = reqwest::Client::builder()
        .no_proxy()
        .timeout(Duration::from_millis(300))
        .build()
        .unwrap();
    let sent = client
        .post(h.url("/v1/responses"))
        .bearer_auth(&h.token)
        .json(&responses_body(true))
        .send()
        .await;
    assert!(sent.is_err(), "客户端应当先超时放弃");

    let rows = wait_rows(&h, 1).await;
    assert_eq!(rows.len(), 1, "取消的请求必须留下一条记录");
    assert_eq!(rows[0].1, 499);
    assert_eq!(rows[0].2.as_deref(), Some("mock"));
    h.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn budget_block_is_not_a_retryable_server_error_and_is_recorded() {
    let mock = MockUpstream::start().await;
    let h = GatewayHarness::start(ProviderSpec::chat_only("custom", "m1"), &mock).await;
    exceed_budget(&h);

    let resp = h
        .client()
        .post(h.url("/v1/messages"))
        .header("x-api-key", &h.token)
        .json(&messages_body(false))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400, "Codex 会重试 402");
    let body: Value = resp.json().await.unwrap();
    assert_eq!(
        body["type"], "error",
        "Messages 协议要回 Anthropic 形态: {body}"
    );
    assert_eq!(body["error"]["type"], "billing_error");

    let resp = h
        .client()
        .post(h.url("/v1/responses"))
        .bearer_auth(&h.token)
        .json(&responses_body(false))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 400, "Codex 会重试 402");
    let body: Value = resp.json().await.unwrap();
    assert_eq!(body["error"]["code"], "DAILY_BUDGET_EXCEEDED");

    assert!(mock.received().await.is_empty(), "拦截后不能再打上游");
    let rows = wait_rows(&h, 3).await;
    assert_eq!(rows.len(), 3, "两次拦截都要留下记录: {rows:?}");
    assert!(rows[1..].iter().all(|r| r.1 == 400));
    {
        let conn = h.db.get().unwrap();
        let page = storage::request_logs::list_requests(&conn, &Default::default()).unwrap();
        // 没发给任何供应商,列表里不能冒出一个叫 unknown 的供应商。
        let mut blocked = page
            .items
            .iter()
            .filter(|item| item.outcome == RequestOutcome::Blocked)
            .peekable();
        assert!(blocked.peek().is_some());
        assert!(blocked.all(|item| item.provider.is_none() && item.model.is_none()));
    }
    h.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn failover_is_one_request_with_two_attempts() {
    let primary = MockUpstream::start().await;
    let secondary = MockUpstream::start().await;
    primary
        .stub_chat_completions_err(429, json!({"error": {"message": "slow down"}}))
        .await;
    secondary
        .stub_chat_completions_ok("backup-model", "hello")
        .await;
    let h = GatewayHarness::start(ProviderSpec::chat_only("custom", "m1"), &primary).await;
    h.add_failover_candidate(&secondary, "backup-model");

    let resp = h
        .client()
        .post(h.url("/v1/responses"))
        .bearer_auth(&h.token)
        .json(&responses_body(false))
        .send()
        .await
        .unwrap();
    assert_eq!(resp.status().as_u16(), 200);
    let _ = resp.bytes().await;
    assert_eq!(wait_rows(&h, 2).await.len(), 2);

    let conn = h.db.get().unwrap();
    let page = storage::request_logs::list_requests(&conn, &Default::default()).unwrap();
    assert_eq!(page.total, 1, "两次尝试属于同一条请求");
    let req = &page.items[0];
    assert_eq!(req.outcome, RequestOutcome::SucceededAfterSwitch);
    assert_eq!(req.provider.as_deref(), Some("mock-secondary"));
    assert_eq!(req.abandoned_providers, vec!["mock".to_string()]);

    let trace = storage::request_logs::get_request_trace(&conn, &req.request_id).unwrap();
    assert_eq!(trace.attempts.len(), 2);
    assert_eq!(trace.attempts[0].index, Some(1));
    assert_eq!(
        trace.attempts[0].status_code,
        Some(429),
        "要记上游真实状态码"
    );
    assert_eq!(
        trace.attempts[0].failure_kind,
        Some(FailureKind::RateLimited)
    );

    // 按失败的那家搜也要能找到这条请求。
    let by_failed = storage::request_logs::list_requests(
        &conn,
        &RequestQuery {
            provider: Some("mock".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(by_failed.total, 1);

    let stats = storage::request_logs::get_stats(&conn).unwrap();
    assert_eq!(
        (stats.total, stats.success, stats.errors),
        (1, 1, 0),
        "切换后成功不是失败请求"
    );

    // 线路状态按真实应答方展示,而不是配置首选。
    let overview = agentgate_lib::gateway::line_status::overview(&conn).unwrap();
    let line = overview
        .lines
        .iter()
        .find(|l| l.profile.input_protocol == "openai_responses" && l.is_effective)
        .unwrap();
    assert_eq!(
        line.preferred_provider_id.as_deref(),
        Some(h.provider_id.as_str())
    );
    assert_eq!(
        line.last_answer.as_ref().unwrap().provider.as_deref(),
        Some("mock-secondary")
    );
    assert!(line.last_switch.is_some());
    assert!(line.active.is_empty());
    drop(conn);
    h.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn line_shows_actual_provider_only_while_streaming() {
    let mock = MockUpstream::start().await;
    let h = GatewayHarness::start(ProviderSpec::chat_only("custom", "m1"), &mock).await;
    let chunk = |t: &str| {
        format!(
            "data: {}\n\n",
            json!({"id": "c", "object": "chat.completion.chunk", "model": "m1",
                   "choices": [{"index": 0, "delta": {"content": t}}]})
        )
    };
    let (slow, _) = start_trickle_sse_upstream(
        vec![chunk("a"), chunk("b"), "data: [DONE]\n\n".into()],
        Duration::from_millis(400),
    )
    .await;
    h.db.get()
        .unwrap()
        .execute("UPDATE providers SET base_url = ?1", [&slow])
        .unwrap();
    let active = || {
        let conn = h.db.get().unwrap();
        agentgate_lib::gateway::line_status::overview(&conn)
            .unwrap()
            .lines
            .into_iter()
            .flat_map(|l| l.active)
            .collect::<Vec<_>>()
    };

    let resp = h
        .client()
        .post(h.url("/v1/responses"))
        .bearer_auth(&h.token)
        .json(&responses_body(true))
        .send()
        .await
        .unwrap();
    let during = active();
    assert_eq!(during.len(), 1);
    assert_eq!(
        during[0].current.as_ref().unwrap().provider_id,
        h.provider_id
    );
    let _ = resp.bytes().await;
    for _ in 0..50 {
        if active().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert!(active().is_empty(), "流结束后不能还显示正在应答");
    h.shutdown().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn cancel_mid_stream_keeps_usage_the_upstream_already_reported() {
    let mock = MockUpstream::start().await;
    let h = GatewayHarness::start(ProviderSpec::chat_only("custom", "m1"), &mock).await;
    let first = format!(
        "data: {}\n\n",
        json!({"id": "c", "object": "chat.completion.chunk", "model": "m1",
               "choices": [{"index": 0, "delta": {"content": "a"}}],
               "usage": {"prompt_tokens": 120, "completion_tokens": 7}})
    );
    let more = "data: {\"id\":\"c\",\"object\":\"chat.completion.chunk\",\"model\":\"m1\",\"choices\":[{\"index\":0,\"delta\":{\"content\":\"b\"}}]}\n\n".to_string();
    let mut frames = vec![first];
    frames.extend(std::iter::repeat_n(more, 40));
    let (slow, _) = start_trickle_sse_upstream(frames, Duration::from_millis(50)).await;
    h.db.get()
        .unwrap()
        .execute("UPDATE providers SET base_url = ?1", [&slow])
        .unwrap();

    let mut resp = h
        .client()
        .post(h.url("/v1/messages"))
        .header("x-api-key", &h.token)
        .json(&messages_body(true))
        .send()
        .await
        .unwrap();
    resp.chunk().await.unwrap();
    drop(resp);

    assert_eq!(wait_rows(&h, 1).await.len(), 1);
    let conn = h.db.get().unwrap();
    let page = storage::request_logs::list_requests(&conn, &Default::default()).unwrap();
    assert_eq!(page.items[0].outcome, RequestOutcome::Cancelled);
    assert_eq!(page.items[0].input_tokens, Some(120));
    assert_eq!(page.items[0].output_tokens, Some(7));
    drop(conn);
    h.shutdown().await;
}

fn migrated_db() -> r2d2::PooledConnection<r2d2_sqlite::SqliteConnectionManager> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_path_buf();
    std::mem::forget(dir);
    storage::db::init_database(&path).unwrap().get().unwrap()
}

#[test]
fn legacy_rows_without_attempt_index_still_merge_into_one_request() {
    let conn = migrated_db();
    for (id, status, provider) in [("a", 500, "A"), ("b", 200, "B")] {
        conn.execute(
            "INSERT INTO request_logs (id, request_id, timestamp, provider, route, status_code, source)
             VALUES (?1, 'req_old', '2026-01-01T00:00:00+00:00', ?2, '/v1/responses', ?3, 'gateway')",
            rusqlite::params![id, provider, status],
        )
        .unwrap();
    }
    let page = storage::request_logs::list_requests(&conn, &Default::default()).unwrap();
    assert_eq!(page.total, 1);
    assert_eq!(page.items[0].provider.as_deref(), Some("B"));
    assert_eq!(page.items[0].outcome, RequestOutcome::SucceededAfterSwitch);
}

#[test]
fn imported_usage_does_not_count_toward_the_gateway_budget() {
    let conn = migrated_db();
    for (id, source, cost) in [("g", "gateway", 1.5), ("i", "claude_session", 90.0)] {
        conn.execute(
            "INSERT INTO request_logs (id, request_id, timestamp, source, cost, status_code)
             VALUES (?1, ?1, ?2, ?3, ?4, 200)",
            rusqlite::params![id, chrono::Utc::now().to_rfc3339(), source, cost],
        )
        .unwrap();
    }
    assert_eq!(storage::request_logs::today_cost(&conn).unwrap(), 1.5);
}

#[tokio::test(flavor = "multi_thread")]
async fn cost_keeps_its_basis_after_the_price_changes() {
    use agentgate_lib::storage::pricing;
    let mock = MockUpstream::start().await;
    mock.stub_chat_completions_ok("m1", "hello").await;
    let h = GatewayHarness::start(ProviderSpec::chat_only("custom", "m1"), &mock).await;
    let set = |input_price: f64| {
        let conn = h.db.get().unwrap();
        let input = serde_json::from_value(json!({
            "provider_id": h.provider_id, "model_pattern": "m1", "unit": "usd_per_1m_tokens",
            "input_price": input_price, "output_price": 0.0
        }))
        .unwrap();
        pricing::save_price(&conn, input).unwrap();
    };
    let send = || async {
        let resp = h
            .client()
            .post(h.url("/v1/responses"))
            .bearer_auth(&h.token)
            .json(&responses_body(false))
            .send()
            .await
            .unwrap();
        let _ = resp.bytes().await;
    };
    send().await;
    wait_rows(&h, 1).await;
    set(1000.0);
    send().await;
    wait_rows(&h, 2).await;
    set(5.0);

    let conn = h.db.get().unwrap();
    let page = storage::request_logs::list_requests(&conn, &Default::default()).unwrap();
    let unpriced = &page.items[1];
    assert!(
        (unpriced.cost.expect("有了价格要马上补算,不等重启")
            - unpriced.input_tokens.unwrap() as f64 * 1000.0 / 1e6)
            .abs()
            < 1e-9
    );
    let trace = storage::request_logs::get_request_trace(&conn, &page.items[0].request_id).unwrap();
    let attempt = &trace.attempts[0];
    let basis: serde_json::Value =
        serde_json::from_str(attempt.cost_basis.as_deref().expect("要留下计价依据")).unwrap();
    assert_eq!(
        basis["input_price"],
        json!(1000.0),
        "改价不能影响已记录的成本"
    );
    let expected = attempt.input_tokens.unwrap() as f64 * 1000.0 / 1e6;
    assert!((attempt.cost.unwrap() - expected).abs() < 1e-9);
    drop(conn);
    h.shutdown().await;
}
