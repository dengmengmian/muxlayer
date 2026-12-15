//! 客户端连接测试:读客户端自己的配置文件,用里面写的地址和令牌走一遍真实网关链路。
//!
//! 每一步各自给出结果;没执行的步骤标为跳过并说明原因,不会算成通过。会产生费用的
//! 步骤由调用方明确同意后才执行。

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::errors::AppError;
use crate::storage::db::DbPool;
use crate::tools::client_connection::{ConnectionOnDisk, GatewayTarget};
use crate::tools::client_registry::{ClientId, ClientProtocol};
use crate::tools::client_status::{self, ClientConfigState};

/// 测试请求的 User-Agent:请求日志据此与客户端的真实请求分开。
pub const USER_AGENT: &str = concat!("MuxLayer-ClientTest/", env!("CARGO_PKG_VERSION"));

/// 客户端配置没写模型时用的虚拟模型名,由网关映射到当前供应商。
const DEFAULT_MODEL: &str = "muxlayer";
/// Responses API 允许的最小输出上限。
const MAX_OUTPUT_TOKENS: u32 = 16;
const MAX_DETAIL_CHARS: usize = 300;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum TestStep {
    /// 读磁盘上的客户端配置。
    ReadConfig,
    /// 配置里的地址和令牌与当前网关一致。
    ConfigMatchesGateway,
    /// 配置里的地址上确实有 MuxLayer 网关在应答。
    GatewayReachable,
    /// 网关接受配置里的令牌。
    GatewayAuth,
    /// 经网关向供应商发一次最小的模型请求。
    ModelRequest,
}

const STEPS: [TestStep; 5] = [
    TestStep::ReadConfig,
    TestStep::ConfigMatchesGateway,
    TestStep::GatewayReachable,
    TestStep::GatewayAuth,
    TestStep::ModelRequest,
];

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct TestStepPlan {
    pub step: TestStep,
    /// 会消耗供应商额度。
    pub may_incur_cost: bool,
}

/// 是否同意执行会产生费用的步骤。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum BillableConsent {
    Skip,
    Confirmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SkipReason {
    /// 前面的步骤没通过,这一步没有意义。
    BlockedByEarlierStep,
    /// 会产生费用,调用方没有同意。
    BillableNotConfirmed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum StepFailure {
    ConfigUnreadable,
    NotConnected,
    ConfigOutdated,
    /// 配置里的地址不是本机也不是当前网关,不向它发送令牌。
    ForeignAddress,
    Unreachable,
    Timeout,
    /// 有程序在应答,但不是 MuxLayer。
    NotMuxlayer,
    TokenRejected,
    HttpError,
    /// 状态码成功但内容不是可用的模型响应。
    InvalidResponse,
}

#[derive(Debug, Clone, PartialEq, Serialize, specta::Type)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum StepOutcome {
    Passed,
    Failed {
        reason: StepFailure,
        http_status: Option<u16>,
        /// 网关返回的错误码。
        error_code: Option<String>,
        /// 已脱敏。
        detail: Option<String>,
    },
    Skipped {
        reason: SkipReason,
    },
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct TestStepResult {
    pub step: TestStep,
    pub may_incur_cost: bool,
    pub outcome: StepOutcome,
    pub latency_ms: Option<u32>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum TestVerdict {
    /// 每一步都真的执行并通过。
    Passed,
    Failed,
    /// 执行过的都通过,但有步骤没执行。
    Incomplete,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct ClientTestReport {
    pub client: ClientId,
    pub verdict: TestVerdict,
    pub steps: Vec<TestStepResult>,
    /// 配置里的网关地址(已去掉凭据)。
    pub base_url: Option<String>,
    /// 模型请求实际使用的模型名。
    pub model: String,
    pub tested_at: String,
}

pub fn plan() -> Vec<TestStepPlan> {
    STEPS
        .into_iter()
        .map(|step| TestStepPlan {
            step,
            may_incur_cost: step.may_incur_cost(),
        })
        .collect()
}

impl TestStep {
    fn may_incur_cost(self) -> bool {
        self == Self::ModelRequest
    }
}

fn failed(reason: StepFailure) -> StepOutcome {
    StepOutcome::Failed {
        reason,
        http_status: None,
        error_code: None,
        detail: None,
    }
}

fn failed_with(reason: StepFailure, detail: impl Into<String>) -> StepOutcome {
    StepOutcome::Failed {
        reason,
        http_status: None,
        error_code: None,
        detail: Some(redacted(&detail.into())),
    }
}

fn redacted(text: &str) -> String {
    crate::security::redaction::redact_text(text)
        .chars()
        .take(MAX_DETAIL_CHARS)
        .collect()
}

/// 配置里读出来、后续网络步骤要用的东西。
struct Connection {
    protocol: ClientProtocol,
    base_url: String,
    token: String,
    model: String,
}

struct ConfigCheck {
    read: StepOutcome,
    matches: StepOutcome,
    connection: Option<Connection>,
    base_url: Option<String>,
    model: String,
}

fn check_config(client: ClientId, target: &GatewayTarget) -> ConfigCheck {
    let blocked = StepOutcome::Skipped {
        reason: SkipReason::BlockedByEarlierStep,
    };
    let on_disk = match client.read_connection() {
        Ok(on_disk) => on_disk,
        Err(failure) => {
            return ConfigCheck {
                read: failed_with(StepFailure::ConfigUnreadable, failure.message),
                matches: blocked,
                connection: None,
                base_url: None,
                model: DEFAULT_MODEL.to_string(),
            }
        }
    };
    let assessment = client_status::assess(&on_disk, target);
    let matches = match assessment.state {
        ClientConfigState::Connected => StepOutcome::Passed,
        ClientConfigState::NotConnected => failed(StepFailure::NotConnected),
        _ => failed(StepFailure::ConfigOutdated),
    };
    let model = on_disk
        .model
        .clone()
        .filter(|model| !model.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_MODEL.to_string());
    ConfigCheck {
        read: StepOutcome::Passed,
        connection: usable_connection(client, &on_disk, assessment.state, &model),
        matches,
        base_url: on_disk
            .base_url
            .value
            .as_deref()
            .map(crate::tools::secret_mask::mask_url),
        model,
    }
}

/// 地址或令牌过期时仍继续往下测 —— 那正是用户想知道的「会怎样」。没接入则没有可测的。
fn usable_connection(
    client: ClientId,
    on_disk: &ConnectionOnDisk,
    state: ClientConfigState,
    model: &str,
) -> Option<Connection> {
    if state == ClientConfigState::NotConnected {
        return None;
    }
    Some(Connection {
        protocol: client.protocol(),
        base_url: on_disk.base_url.value.clone()?,
        token: on_disk.token.value.clone().unwrap_or_default(),
        model: model.to_string(),
    })
}

pub async fn run(
    db: &DbPool,
    client: ClientId,
    consent: BillableConsent,
) -> Result<ClientTestReport, AppError> {
    let pool = db.clone();
    let (target, check) = tauri::async_runtime::spawn_blocking(move || {
        let conn = pool
            .get()
            .map_err(|e| AppError::internal(format!("DB pool unavailable: {e}")))?;
        let target = client_status::current_gateway(&conn)?;
        let check = check_config(client, &target);
        Ok::<_, AppError>((target, check))
    })
    .await
    .map_err(|e| AppError::internal(format!("blocking task failed: {e}")))??;

    let mut steps = vec![
        step_result(TestStep::ReadConfig, check.read, None),
        step_result(TestStep::ConfigMatchesGateway, check.matches, None),
    ];
    let mut blocked = check.connection.is_none();
    let http = http_client()?;
    for step in [
        TestStep::GatewayReachable,
        TestStep::GatewayAuth,
        TestStep::ModelRequest,
    ] {
        let Some(connection) = check.connection.as_ref().filter(|_| !blocked) else {
            steps.push(step_result(
                step,
                StepOutcome::Skipped {
                    reason: SkipReason::BlockedByEarlierStep,
                },
                None,
            ));
            continue;
        };
        if step.may_incur_cost() && consent != BillableConsent::Confirmed {
            steps.push(step_result(
                step,
                StepOutcome::Skipped {
                    reason: SkipReason::BillableNotConfirmed,
                },
                None,
            ));
            continue;
        }
        let started = Instant::now();
        let outcome = match step {
            TestStep::GatewayReachable => check_reachable(&http, connection, &target).await,
            TestStep::GatewayAuth => check_auth(&http, connection).await,
            _ => check_model(&http, connection).await,
        };
        blocked = outcome != StepOutcome::Passed;
        let latency = u32::try_from(started.elapsed().as_millis()).unwrap_or(u32::MAX);
        steps.push(step_result(step, outcome, Some(latency)));
    }
    Ok(ClientTestReport {
        client,
        verdict: verdict(&steps),
        steps,
        base_url: check.base_url,
        model: check.model,
        tested_at: chrono::Utc::now().to_rfc3339(),
    })
}

fn step_result(step: TestStep, outcome: StepOutcome, latency_ms: Option<u32>) -> TestStepResult {
    TestStepResult {
        step,
        may_incur_cost: step.may_incur_cost(),
        outcome,
        latency_ms,
    }
}

fn verdict(steps: &[TestStepResult]) -> TestVerdict {
    let is_failed = |s: &TestStepResult| matches!(s.outcome, StepOutcome::Failed { .. });
    if steps.iter().any(is_failed) {
        TestVerdict::Failed
    } else if steps.iter().all(|s| s.outcome == StepOutcome::Passed) {
        TestVerdict::Passed
    } else {
        TestVerdict::Incomplete
    }
}

fn http_client() -> Result<reqwest::Client, AppError> {
    reqwest::Client::builder()
        .user_agent(USER_AGENT)
        // 本机网关不走系统代理;不跟随重定向,免得令牌被带到别的主机。
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(5))
        .timeout(Duration::from_secs(60))
        .build()
        .map_err(|e| AppError::internal(format!("HTTP client error: {e}")))
}

impl Connection {
    /// 网关根地址:去掉客户端按协议带上的 `/v1`。
    fn root(&self) -> Result<reqwest::Url, StepOutcome> {
        let mut url = reqwest::Url::parse(self.base_url.trim())
            .map_err(|e| failed_with(StepFailure::Unreachable, format!("invalid URL: {e}")))?;
        url.set_path("/");
        url.set_query(None);
        Ok(url)
    }

    /// 客户端真实会请求的地址 = 配置里的 base_url + 协议路径。
    fn endpoint(&self, path: &str) -> String {
        format!("{}{path}", self.base_url.trim().trim_end_matches('/'))
    }

    /// 按该协议的客户端实际使用的请求头带令牌。
    fn authorize(&self, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
        match self.protocol {
            ClientProtocol::AnthropicMessages => request
                .header("x-api-key", &self.token)
                .header("anthropic-version", "2023-06-01"),
            ClientProtocol::Gemini => request.header("x-goog-api-key", &self.token),
            ClientProtocol::OpenAiResponses | ClientProtocol::OpenAiChatCompletions => {
                request.bearer_auth(&self.token)
            }
        }
    }

    fn models_path(&self) -> &'static str {
        match self.protocol {
            ClientProtocol::Gemini => "/v1beta/models",
            ClientProtocol::AnthropicMessages => "/v1/models",
            _ => "/models",
        }
    }

    fn model_request(&self) -> (String, serde_json::Value) {
        let model = &self.model;
        let message = serde_json::json!([{"role": "user", "content": "hi"}]);
        match self.protocol {
            ClientProtocol::OpenAiResponses => (
                "/responses".to_string(),
                serde_json::json!({
                    "model": model, "input": "hi",
                    "max_output_tokens": MAX_OUTPUT_TOKENS, "stream": false,
                }),
            ),
            ClientProtocol::OpenAiChatCompletions => (
                "/chat/completions".to_string(),
                serde_json::json!({
                    "model": model, "messages": message,
                    "max_tokens": MAX_OUTPUT_TOKENS, "stream": false,
                }),
            ),
            ClientProtocol::AnthropicMessages => (
                "/v1/messages".to_string(),
                serde_json::json!({
                    "model": model, "messages": message, "max_tokens": MAX_OUTPUT_TOKENS,
                }),
            ),
            ClientProtocol::Gemini => (
                format!("/v1beta/models/{model}:generateContent"),
                serde_json::json!({
                    "contents": [{"role": "user", "parts": [{"text": "hi"}]}],
                    "generationConfig": {"maxOutputTokens": MAX_OUTPUT_TOKENS},
                }),
            ),
        }
    }

    /// 响应里是否有该协议的模型输出字段。
    fn is_model_response(&self, body: &serde_json::Value) -> bool {
        let field = match self.protocol {
            ClientProtocol::OpenAiResponses => "output",
            ClientProtocol::OpenAiChatCompletions => "choices",
            ClientProtocol::AnthropicMessages => "content",
            ClientProtocol::Gemini => "candidates",
        };
        body.get(field).is_some_and(serde_json::Value::is_array)
    }
}

async fn check_reachable(
    http: &reqwest::Client,
    connection: &Connection,
    target: &GatewayTarget,
) -> StepOutcome {
    let root = match connection.root() {
        Ok(root) => root,
        Err(outcome) => return outcome,
    };
    let is_local = root.host_str().is_some_and(|host| {
        matches!(
            host,
            "localhost" | "127.0.0.1" | "0.0.0.0" | "[::1]" | "[::]"
        ) || host == target.host
    });
    if !is_local {
        return failed(StepFailure::ForeignAddress);
    }
    let health = match root.join("health") {
        Ok(health) => health,
        Err(e) => return failed_with(StepFailure::Unreachable, e.to_string()),
    };
    let response = match http.get(health).send().await {
        Ok(response) => response,
        Err(e) => return transport_failure(&e),
    };
    let status = response.status();
    let app = response
        .json::<serde_json::Value>()
        .await
        .ok()
        .and_then(|body| body.get("app")?.as_str().map(String::from));
    if status.is_success() && app.as_deref() == Some("MuxLayer") {
        StepOutcome::Passed
    } else {
        StepOutcome::Failed {
            reason: StepFailure::NotMuxlayer,
            http_status: Some(status.as_u16()),
            error_code: None,
            detail: None,
        }
    }
}

async fn check_auth(http: &reqwest::Client, connection: &Connection) -> StepOutcome {
    let request = http.get(connection.endpoint(connection.models_path()));
    match send(connection.authorize(request)).await {
        Ok(_) => StepOutcome::Passed,
        Err(outcome) => outcome,
    }
}

async fn check_model(http: &reqwest::Client, connection: &Connection) -> StepOutcome {
    let (path, body) = connection.model_request();
    let request = http.post(connection.endpoint(&path)).json(&body);
    match send(connection.authorize(request)).await {
        Ok(body) if connection.is_model_response(&body) => StepOutcome::Passed,
        Ok(body) => failed_with(StepFailure::InvalidResponse, body.to_string()),
        Err(outcome) => outcome,
    }
}

async fn send(request: reqwest::RequestBuilder) -> Result<serde_json::Value, StepOutcome> {
    let response = request.send().await.map_err(|e| transport_failure(&e))?;
    let status = response.status();
    let text = response.text().await.map_err(|e| transport_failure(&e))?;
    let body = serde_json::from_str::<serde_json::Value>(&text);
    if status.is_success() {
        return body.map_err(|_| failed_with(StepFailure::InvalidResponse, text));
    }
    let error = body.ok().and_then(|body| body.get("error").cloned());
    let field = |name: &str| {
        error
            .as_ref()
            .and_then(|e| e.get(name)?.as_str().map(String::from))
    };
    Err(StepOutcome::Failed {
        reason: if matches!(status.as_u16(), 401 | 403) && is_gateway_rejection(field("code")) {
            StepFailure::TokenRejected
        } else {
            StepFailure::HttpError
        },
        http_status: Some(status.as_u16()),
        error_code: field("code").or_else(|| field("type")),
        detail: Some(redacted(&field("message").unwrap_or(text))),
    })
}

/// 401 也可能是供应商拒绝了它自己的密钥;只有网关自己的鉴权码才说明客户端令牌不对。
fn is_gateway_rejection(code: Option<String>) -> bool {
    code.is_some_and(|code| code.starts_with("GATEWAY_AUTH"))
}

fn transport_failure(error: &reqwest::Error) -> StepOutcome {
    let reason = if error.is_timeout() {
        StepFailure::Timeout
    } else {
        StepFailure::Unreachable
    };
    failed_with(reason, error.to_string())
}

#[cfg(test)]
mod tests {
    use wiremock::matchers::{header, method, path};
    use wiremock::{Mock, MockServer, ResponseTemplate};

    use super::*;
    use crate::security::local_token;
    use crate::test_utils::{cleanup, setup_temp_home, FS_LOCK};
    use crate::tools::client_registry::ConnectOptions;

    fn block_on<T>(future: impl std::future::Future<Output = T>) -> T {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(future)
    }

    fn database(home: &std::path::Path) -> DbPool {
        let manager = r2d2_sqlite::SqliteConnectionManager::file(home.join("test.db"));
        let pool = r2d2::Pool::builder().max_size(4).build(manager).unwrap();
        crate::storage::migrations::run_migrations(&pool.get().unwrap()).unwrap();
        pool
    }

    fn set_gateway_port(db: &DbPool, port: u16) {
        db.get()
            .unwrap()
            .execute("UPDATE gateway_settings SET port = ?1", [port])
            .unwrap();
    }

    fn connect(client: ClientId, port: u16) {
        let token = local_token::ensure_token().unwrap();
        let target = GatewayTarget::new("127.0.0.1", i64::from(port), &token);
        let options = ConnectOptions {
            default_model: "m".into(),
            ..Default::default()
        };
        client
            .plan_connect(&target, &options)
            .unwrap()
            .commit("X")
            .unwrap();
    }

    fn outcome(report: &ClientTestReport, step: TestStep) -> &StepOutcome {
        &report
            .steps
            .iter()
            .find(|s| s.step == step)
            .unwrap()
            .outcome
    }

    fn add_provider(db: &DbPool, base_url: &str) {
        let conn = db.get().unwrap();
        let provider = crate::storage::providers::create(
            &conn,
            crate::models::provider::CreateProviderInput {
                name: "Upstream".into(),
                provider_type: "openai_compatible".into(),
                base_url: base_url.into(),
                api_key: Some("sk-upstream-key".into()),
                default_model: "up-model".into(),
                reasoning_model: None,
                supported_models: None,
                model_mapping: None,
                extra_headers: None,
                anthropic_base_url: None,
                responses_base_url: None,
                protocol: "openai_chat_completions".into(),
                timeout_seconds: None,
                auto_cache_control: None,
                model_capabilities: None,
                provider_quirks: None,
                body_filter_enabled: None,
                thinking_rectifier_enabled: None,
                error_mapper_enabled: None,
                model_degradation_chain: None,
                model_context_windows: None,
                enabled: Some(true),
                requires_api_key: None,
            },
        )
        .unwrap();
        // 新建供应商不会自动加入线路,这里明确设为每条默认线路的首选。
        for route in crate::storage::route_profiles::list_all(&conn).unwrap() {
            crate::storage::route_primary::set_primary(&conn, &route.id, &provider.id).unwrap();
        }
    }

    /// 真实网关 + 模拟供应商:配置 → 网关 → 供应商整条链路。
    #[test]
    fn walks_the_real_gateway_with_the_credentials_from_the_client_config() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        let db = database(&temp);
        block_on(async {
            let upstream = MockServer::start().await;
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({
                    "id": "c1", "object": "chat.completion", "model": "up-model",
                    "choices": [{"index": 0, "finish_reason": "stop",
                        "message": {"role": "assistant", "content": "ok"}}],
                    "usage": {"prompt_tokens": 1, "completion_tokens": 1, "total_tokens": 2}
                })))
                .mount(&upstream)
                .await;
            add_provider(&db, &upstream.uri());
            local_token::ensure_token().unwrap();
            let (stop, server, _, port) = crate::gateway::server::start(
                "127.0.0.1",
                0,
                db.clone(),
                None,
                crate::wake::WakeManager::new(),
            )
            .await
            .unwrap();
            set_gateway_port(&db, port);

            for client in [
                ClientId::AtomCode,
                ClientId::Codex,
                ClientId::ClaudeCode,
                ClientId::Gemini,
            ] {
                let before = run(&db, client, BillableConsent::Confirmed).await.unwrap();
                assert_eq!(before.verdict, TestVerdict::Failed, "{client:?} 还没接入");
                assert!(matches!(
                    outcome(&before, TestStep::ConfigMatchesGateway),
                    StepOutcome::Failed {
                        reason: StepFailure::NotConnected,
                        ..
                    }
                ));

                connect(client, port);
                let sent = upstream.received_requests().await.unwrap().len();
                let free = run(&db, client, BillableConsent::Skip).await.unwrap();
                assert_eq!(free.verdict, TestVerdict::Incomplete, "{client:?} {free:?}");
                assert_eq!(*outcome(&free, TestStep::GatewayAuth), StepOutcome::Passed);
                assert_eq!(
                    upstream.received_requests().await.unwrap().len(),
                    sent,
                    "没同意就不能碰供应商"
                );

                let full = run(&db, client, BillableConsent::Confirmed).await.unwrap();
                assert_eq!(full.verdict, TestVerdict::Passed, "{client:?} {full:?}");
                assert_eq!(upstream.received_requests().await.unwrap().len(), sent + 1);
            }

            // 测试请求不能冒充客户端的真实请求。
            let status = client_status::status(&db.get().unwrap(), ClientId::Codex).unwrap();
            assert_eq!(
                status.last_success,
                client_status::LastSuccess::NeverObserved
            );

            local_token::regenerate_token().unwrap();
            let stale = run(&db, ClientId::Codex, BillableConsent::Confirmed)
                .await
                .unwrap();
            assert_eq!(stale.verdict, TestVerdict::Failed);
            assert!(
                matches!(
                    outcome(&stale, TestStep::GatewayAuth),
                    StepOutcome::Failed {
                        reason: StepFailure::TokenRejected,
                        ..
                    }
                ),
                "{stale:?}"
            );
            assert!(matches!(
                outcome(&stale, TestStep::ModelRequest),
                StepOutcome::Skipped {
                    reason: SkipReason::BlockedByEarlierStep
                }
            ));
            let _ = stop.send(());
            let _ = server.await;

            let down = run(&db, ClientId::Codex, BillableConsent::Skip)
                .await
                .unwrap();
            assert!(matches!(
                outcome(&down, TestStep::GatewayReachable),
                StepOutcome::Failed {
                    reason: StepFailure::Unreachable,
                    ..
                }
            ));
        });
        cleanup(&temp);
    }

    #[test]
    fn token_is_not_sent_to_other_programs_or_other_hosts() {
        let _guard = FS_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let temp = setup_temp_home();
        let db = database(&temp);
        block_on(async {
            let other = MockServer::start().await;
            let port = other.address().port();
            set_gateway_port(&db, port);
            connect(ClientId::AtomCode, port);
            let report = run(&db, ClientId::AtomCode, BillableConsent::Confirmed)
                .await
                .unwrap();
            assert!(matches!(
                outcome(&report, TestStep::GatewayReachable),
                StepOutcome::Failed {
                    reason: StepFailure::NotMuxlayer,
                    ..
                }
            ));
            for request in other.received_requests().await.unwrap() {
                assert!(request.headers.get("authorization").is_none());
            }

            let config = crate::tools::atomcode::config_path().unwrap();
            let text = std::fs::read_to_string(&config).unwrap();
            std::fs::write(
                &config,
                text.replace("127.0.0.1", "gateway.example.invalid"),
            )
            .unwrap();
            let report = run(&db, ClientId::AtomCode, BillableConsent::Confirmed)
                .await
                .unwrap();
            assert_eq!(
                *outcome(&report, TestStep::GatewayReachable),
                failed(StepFailure::ForeignAddress)
            );
        });
        cleanup(&temp);
    }

    /// 供应商拒绝它自己的密钥,不能说成客户端令牌不对。
    #[test]
    fn provider_rejection_is_not_reported_as_a_client_token_problem() {
        block_on(async {
            let server = MockServer::start().await;
            Mock::given(method("GET"))
                .and(path("/v1beta/models"))
                .and(header("x-goog-api-key", "ag_local_t"))
                .respond_with(ResponseTemplate::new(200).set_body_json(serde_json::json!({})))
                .mount(&server)
                .await;
            Mock::given(method("POST"))
                .respond_with(ResponseTemplate::new(401).set_body_json(serde_json::json!({
                    "error": {"code": "PROVIDER_AUTH_FAILED", "message": "bad key"}
                })))
                .mount(&server)
                .await;
            let connection = Connection {
                protocol: ClientProtocol::Gemini,
                base_url: server.uri(),
                token: "ag_local_t".into(),
                model: "m".into(),
            };
            let http = http_client().unwrap();
            assert_eq!(check_auth(&http, &connection).await, StepOutcome::Passed);
            match check_model(&http, &connection).await {
                StepOutcome::Failed {
                    reason, error_code, ..
                } => {
                    assert_eq!(reason, StepFailure::HttpError);
                    assert_eq!(error_code.as_deref(), Some("PROVIDER_AUTH_FAILED"));
                }
                other => panic!("{other:?}"),
            }
        });
    }
}
