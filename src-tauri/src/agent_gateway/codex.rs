//! Public Codex app-server transport; configuration overrides are process-local.
use super::protocol::*;
use serde_json::{json, Value};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc,
    },
    time::Duration,
};
use tokio::{
    io::{AsyncWriteExt, BufReader},
    process::{ChildStdin, Command},
    sync::{mpsc, oneshot, watch, Mutex},
};

/// The provider acknowledges turn/start before the turn becomes interruptible.
/// Wait for the real `turn/started` event instead of racing `turn/interrupt`.
#[cfg(not(test))]
const TURN_START_GRACE: Duration = Duration::from_secs(2);
#[cfg(test)]
const TURN_START_GRACE: Duration = Duration::from_millis(500);
fn protocol(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::Protocol, message)
}
fn validate_disabled_mcp(status: &Value, allow_gateway_mcp: bool) -> Result<(), AgentError> {
    let servers = status["data"]
        .as_array()
        .ok_or_else(|| protocol("Missing MCP runtime inventory"))?;
    for server in servers {
        let name = server["name"].as_str().unwrap_or("");
        if allow_gateway_mcp && name == "muxlayer" {
            continue;
        }
        if server["runtimeStatus"] != "disabled"
            || server["tools"]
                .as_object()
                .is_none_or(|tools| !tools.is_empty())
        {
            return Err(protocol("Codex thread has an unexpected active MCP server"));
        }
    }
    Ok(())
}
fn disabled_mcp(
    servers: &serde_json::Map<String, Value>,
    gateway_mcp: Option<&GatewayMcpBridge>,
) -> Value {
    // thread.start 的 config.mcp_servers 会替换整张表，因此允许的 Gateway MCP
    // 必须在这里给出干净、完整的定义（不复用 config/read 的序列化形状）。
    let mut out = serde_json::Map::new();
    for name in servers.keys() {
        if gateway_mcp.is_some() && name == "muxlayer" {
            continue;
        }
        out.insert(name.clone(), json!({"enabled":false}));
    }
    if let Some(bridge) = gateway_mcp {
        out.insert(
            "muxlayer".into(),
            json!({
                "command": bridge.executable.to_string_lossy(),
                "args": ["--db-path", bridge.db_dir.to_string_lossy(), "mcp-agent"],
                "env": {
                    "MUXLAYER_CALLER_TASK_ID": bridge.caller_task_id,
                    "MUXLAYER_CALLER_TOKEN": bridge.caller_token,
                    "MUXLAYER_AGENT_TASK_ID": bridge.caller_task_id,
                },
                "default_tools_approval_mode": "approve",
            }),
        );
    }
    Value::Object(out)
}
fn toml_quote(value: &str) -> String {
    format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
}
fn turn_has_full_items(turn: &Value) -> bool {
    turn["itemsView"].is_null() || turn["itemsView"] == "full"
}
/// 服务重启后的只读对账：从官方 `thread/read` 返回的 Turn 推导真实状态。
/// 仍在执行（没有权威终局）的 Turn 返回 `None`，调用方保留 `interrupted`。
fn turn_recovery(turn: &Value) -> Option<RecoveredTurn> {
    let outcome = match turn["status"].as_str() {
        Some("completed") => TurnOutcome::Completed,
        Some("failed") => TurnOutcome::Failed,
        Some("interrupted") => TurnOutcome::Interrupted,
        // inProgress / 未知状态：没有真实终局，不得当作完成。
        _ => return None,
    };
    let final_answer = if outcome == TurnOutcome::Completed && turn_has_full_items(turn) {
        turn["items"]
            .as_array()
            .and_then(|items| final_answer(items))
    } else {
        None
    };
    let error = if outcome == TurnOutcome::Failed || !turn["error"].is_null() {
        Some(map_codex_error(
            turn["error"]["message"]
                .as_str()
                .unwrap_or("Codex turn failed"),
        ))
    } else {
        None
    };
    Some(RecoveredTurn {
        outcome,
        final_answer,
        error,
    })
}
fn progress_message(p: &Value) -> String {
    if p["item"]["type"] == "commandExecution" {
        let i = &p["item"];
        return json!({"type":"commandExecution","command":i["command"],"status":i["status"],"exitCode":i["exitCode"]}).to_string();
    }
    p["delta"]
        .as_str()
        .or_else(|| p["item"]["text"].as_str())
        .unwrap_or("")
        .into()
}
fn final_answer(items: &[Value]) -> Option<String> {
    let messages: Vec<_> = items
        .iter()
        .filter(|i| i["type"] == "agentMessage")
        .collect();
    let explicit = messages.iter().any(|i| i["phase"] == "final_answer");
    let text = messages
        .iter()
        .filter(|i| {
            if explicit {
                i["phase"] == "final_answer"
            } else {
                i["phase"].is_null()
            }
        })
        .filter_map(|i| i["text"].as_str())
        .filter(|s| !s.trim().is_empty())
        .collect::<Vec<_>>()
        .join("\n\n");
    if text.is_empty() {
        None
    } else {
        Some(text)
    }
}
fn map_codex_error(message: impl Into<String>) -> AgentError {
    let message = message.into();
    let lower = message.to_ascii_lowercase();
    let code = if lower.contains("model")
        && (lower.contains("not found")
            || lower.contains("unavailable")
            || lower.contains("unsupported")
            || lower.contains("not supported")
            || lower.contains("unknown"))
    {
        ErrorCode::ModelUnavailable
    } else if lower.contains("auth") || lower.contains("login") || lower.contains("unauthorized") {
        ErrorCode::AuthRequired
    } else if lower.contains("429") || lower.contains("rate limit") || lower.contains("quota") {
        ErrorCode::RateLimited
    } else if lower.contains("provider")
        && (lower.contains("not found") || lower.contains("unsupported"))
    {
        ErrorCode::ProviderUnavailable
    } else {
        ErrorCode::Protocol
    };
    AgentError::new(code, message)
}

#[derive(Default)]
pub struct CodexFactory {
    executable: Option<PathBuf>,
    descriptor: Option<AgentDescriptor>,
}
impl CodexFactory {
    /// Construction is lazy; use `discover` to validate the public CLI before registration.
    pub fn new(executable: Option<PathBuf>) -> Self {
        Self {
            executable,
            descriptor: None,
        }
    }
    pub fn new_at(executable: PathBuf, descriptor: AgentDescriptor) -> Self {
        Self {
            executable: Some(executable),
            descriptor: Some(descriptor),
        }
    }
    pub async fn discover(executable: Option<PathBuf>) -> Result<Self, AgentError> {
        Ok(Self::new(Some(discover(executable.as_deref()).await?)))
    }
    async fn connect_adapter(&self) -> Result<Arc<CodexAdapter>, AgentError> {
        Ok(Arc::new(
            CodexAdapter::connect(discover(self.executable.as_deref()).await?).await?,
        ))
    }
    async fn connect_with_options(
        &self,
        options: &RunOptions,
    ) -> Result<Arc<CodexAdapter>, AgentError> {
        Ok(Arc::new(
            CodexAdapter::connect_with_options(
                discover(self.executable.as_deref()).await?,
                options,
            )
            .await?,
        ))
    }
}
pub(crate) async fn discover(explicit: Option<&Path>) -> Result<PathBuf, AgentError> {
    let binary = if cfg!(windows) { "codex.exe" } else { "codex" };
    for p in super::discovery::candidate_paths(explicit, Some("AGENTGATE_CODEX_BIN"), binary) {
        if super::discovery::is_app_bundle(&p) {
            continue;
        }
        let output = tokio::time::timeout(
            Duration::from_secs(5),
            Command::new(&p)
                .arg("--version")
                .kill_on_drop(true)
                .output(),
        )
        .await;
        if let Ok(Ok(o)) = output {
            if o.status.success() && String::from_utf8_lossy(&o.stdout).starts_with("codex-cli ") {
                return Ok(p);
            }
        }
        if explicit.is_some() {
            break;
        }
    }
    Err(AgentError::new(ErrorCode::Adapter,"Official Codex CLI is unavailable or cannot execute. Install the public Codex CLI or configure AGENTGATE_CODEX_BIN."))
}
type Pending = Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, AgentError>>>>>;
fn is_codex_approval_method(method: &str) -> bool {
    matches!(
        method,
        "item/commandExecution/requestApproval"
            | "item/fileChange/requestApproval"
            | "item/permissions/requestApproval"
    )
}

fn codex_approval_prompt(method: &str, params: &Value) -> ApprovalPrompt {
    let operation = if method.contains("commandExecution") {
        "command_execution"
    } else if method.contains("fileChange") {
        "file_change"
    } else {
        "permissions"
    };
    let command = match &params["command"] {
        Value::String(text) => Some(text.clone()),
        Value::Array(items) => {
            let joined = items
                .iter()
                .filter_map(|item| item.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            (!joined.is_empty()).then_some(joined)
        }
        _ => None,
    };
    let mut file_targets: Vec<String> = params["fileChanges"]
        .as_object()
        .map(|changes| changes.keys().cloned().collect())
        .unwrap_or_default();
    if file_targets.is_empty() {
        if let Some(paths) = params["paths"].as_array() {
            file_targets = paths
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect();
        }
    }
    let reason = params["reason"].as_str().unwrap_or("").to_string();
    let description = if !reason.trim().is_empty() {
        reason
    } else {
        match operation {
            "command_execution" => "Codex requests approval to run a command".into(),
            "file_change" => "Codex requests approval to apply file changes".into(),
            _ => "Codex requests additional permissions".into(),
        }
    };
    let requested_scope = if let Some(cmd) = &command {
        format!("command: {}", cmd.chars().take(200).collect::<String>())
    } else if !file_targets.is_empty() {
        format!("modify files: {}", file_targets.join(", "))
    } else {
        operation.to_string()
    };
    ApprovalPrompt {
        operation: operation.into(),
        description,
        command,
        file_targets,
        risk_level: if operation == "command_execution" || operation == "permissions" {
            "high".into()
        } else {
            "medium".into()
        },
        requested_scope,
        raw: json!({"method": method}),
        native_request_id: params["itemId"].as_str().map(str::to_string),
    }
}

fn codex_approval_response(
    method: &str,
    decision: GatewayApprovalDecision,
) -> Result<Value, String> {
    if method == "item/permissions/requestApproval" {
        return Err("permission escalation requests are not auto-approved by the Gateway".into());
    }
    let mapped = match decision {
        GatewayApprovalDecision::AllowOnce => "accept",
        GatewayApprovalDecision::AllowWithinTask => "acceptForSession",
        GatewayApprovalDecision::Deny => "decline",
        GatewayApprovalDecision::CancelTask => "cancel",
    };
    Ok(json!({ "decision": mapped }))
}

struct CodexAdapter {
    stdin: Arc<Mutex<ChildStdin>>,
    child: Mutex<super::process::OwnedChild>,
    pending: Pending,
    events: Mutex<mpsc::UnboundedReceiver<Value>>,
    ids: AtomicU64,
    /// 实际生效的 provider（原生配置或显式请求）；None 表示使用 Codex 默认 provider。
    provider: Option<String>,
    /// 实际生效的 model（原生配置 model，或显式请求；从不写死/静默替换）。
    model: String,
    reasoning_effort: Option<String>,
    identity: Mutex<Option<IdentityReport>>,
    reader: tokio::task::JoinHandle<()>,
    active: Mutex<Option<(String, String)>>,
    completion: watch::Receiver<Option<(String, String)>>,
    started: watch::Receiver<Option<(String, String)>>,
    exited: watch::Receiver<bool>,
    permission: PermissionMode,
    gateway_mcp: Option<GatewayMcpBridge>,
}
impl AdapterFactory for CodexFactory {
    fn descriptor(&self) -> AgentDescriptor {
        self.descriptor.clone().unwrap_or_else(|| AgentDescriptor {
            id: "codex".into(),
            name: "Codex".into(),
            permissions: vec![PermissionMode::ReadOnly],
            supports_continuation: true,
            supports_cancel: true,
            aliases: vec!["codex-native".into()],
            protocol: "native".into(),
            adapter: "native-codex".into(),
            ..AgentDescriptor::default()
        })
    }
    fn connect(&self) -> BoxFuture<'_, Result<Arc<dyn AgentAdapter>, AgentError>> {
        Box::pin(async move { Ok(self.connect_adapter().await? as Arc<dyn AgentAdapter>) })
    }
    fn connect_with(
        &self,
        options: &RunOptions,
    ) -> BoxFuture<'_, Result<Arc<dyn AgentAdapter>, AgentError>> {
        let options = options.clone();
        Box::pin(
            async move { Ok(self.connect_with_options(&options).await? as Arc<dyn AgentAdapter>) },
        )
    }
    /// 只读对账：新 app-server 读原 Thread 的 Turn，只能查证，不能重跑。
    fn reconcile<'a>(
        &'a self,
        session: &'a SessionRecord,
        task: &'a TaskRecord,
    ) -> BoxFuture<'a, Result<Option<RecoveredTurn>, AgentError>> {
        Box::pin(async move {
            let (Some(thread), Some(turn)) = (task.thread_id.as_deref(), task.turn_id.as_deref())
            else {
                return Ok(None);
            };
            if session.thread_id.as_deref() != Some(thread) {
                return Err(protocol(
                    "persisted task thread does not match its session thread",
                ));
            }
            let adapter = self.connect_adapter().await?;
            let recovered = adapter.read_turn(thread, turn).await;
            let cleanup = adapter.shutdown().await;
            let recovered = recovered?;
            cleanup?;
            Ok(recovered)
        })
    }
}
impl CodexAdapter {
    async fn connect(executable: PathBuf) -> Result<Self, AgentError> {
        Self::connect_with_options(executable, &RunOptions::default()).await
    }

    /// 连接 Codex app-server 并读取用户原生配置：
    /// - 不再用合成 provider 覆盖用户配置；
    /// - 默认模型取自原生有效配置 `config.model`（缺失时才用官方目录默认模型）；
    /// - 显式 model / provider / reasoning_effort 通过官方参数传入并校验响应，绝不静默回退。
    async fn connect_with_options(
        executable: PathBuf,
        options: &RunOptions,
    ) -> Result<Self, AgentError> {
        let workspace_write = options.permission == PermissionMode::WorkspaceWrite;
        let mut cmd = Command::new(&executable);
        let overrides = [
            if workspace_write {
                "approval_policy=\"on-request\"".to_string()
            } else {
                "approval_policy=\"never\"".to_string()
            },
            if workspace_write {
                "sandbox_mode=\"workspace-write\"".to_string()
            } else {
                "sandbox_mode=\"read-only\"".to_string()
            },
            "features.apps=false".into(),
            "features.plugins=false".into(),
            "features.hooks=false".into(),
            "features.plugin_hooks=false".into(),
            "web_search=\"disabled\"".into(),
            "notify=[]".into(),
            "otel.exporter=\"none\"".into(),
        ];
        for value in overrides {
            cmd.arg("-c").arg(value);
        }
        if let Some(bridge) = &options.gateway_mcp {
            let exe = bridge.executable.to_string_lossy().to_string();
            let db = bridge.db_dir.to_string_lossy().to_string();
            cmd.arg("-c")
                .arg(format!("mcp_servers.muxlayer.command={}", toml_quote(&exe)));
            cmd.arg("-c").arg(format!(
                "mcp_servers.muxlayer.args=[\"--db-path\",{}, \"mcp-agent\"]",
                toml_quote(&db)
            ));
            cmd.arg("-c").arg(format!(
                "mcp_servers.muxlayer.env.MUXLAYER_CALLER_TASK_ID={}",
                toml_quote(&bridge.caller_task_id)
            ));
            cmd.arg("-c").arg(format!(
                "mcp_servers.muxlayer.env.MUXLAYER_CALLER_TOKEN={}",
                toml_quote(&bridge.caller_token)
            ));
        }
        cmd.arg("app-server")
            .arg("--listen")
            .arg("stdio://")
            .current_dir(std::env::temp_dir())
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null())
            .kill_on_drop(true);
        super::process::sanitize_child_env(&mut cmd, &[], true);
        cmd.env(
            "MUXLAYER_AGENT_DEPTH",
            options.depth.saturating_add(1).to_string(),
        );
        cmd.env("MUXLAYER_AGENT_TASK_ID", &options.task_id);
        if let Some(token) = &options.caller_token {
            cmd.env(super::workspace::CALLER_TASK_ENV, &options.task_id);
            cmd.env(super::workspace::CALLER_TOKEN_ENV, token);
        }
        let mut child = super::process::spawn(&mut cmd).map_err(|_| {
            AgentError::new(ErrorCode::Adapter, "Could not launch Codex app-server")
        })?;
        let stdin = Arc::new(Mutex::new(
            child
                .stdin
                .take()
                .ok_or_else(|| protocol("Missing Codex stdin"))?,
        ));
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| protocol("Missing Codex stdout"))?;
        let pending: Pending = Arc::new(Mutex::new(HashMap::new()));
        let (tx, events) = mpsc::unbounded_channel();
        let requests = pending.clone();
        let writer = stdin.clone();
        let (completed, completion) = watch::channel(None);
        let (started_tx, started) = watch::channel(None);
        let (exited_tx, exited) = watch::channel(false);
        let reader_started = started_tx.clone();
        let reader_exited = exited_tx.clone();
        let reader_sink = options.approval_sink.clone();
        let reader_permission = options.permission;
        let reader_writer = writer.clone();
        let reader = tokio::spawn(async move {
            let mut lines = BufReader::new(stdout);
            let mut total = 0usize;
            loop {
                let line = match super::process::read_bounded_line(
                    &mut lines,
                    super::process::MAX_PROTOCOL_LINE_BYTES,
                )
                .await
                {
                    Ok(super::process::BoundedLine::Line(bytes)) => {
                        total = total.saturating_add(bytes.len());
                        if total > super::process::MAX_NATIVE_TURN_BYTES {
                            let _ = tx.send(json!({
                                "method": "_output_overflow",
                                "params": {"reason": "cumulative"}
                            }));
                            break;
                        }
                        match String::from_utf8(bytes) {
                            Ok(line) => line,
                            Err(_) => {
                                let _ = tx.send(json!({"method":"_protocol_error"}));
                                break;
                            }
                        }
                    }
                    Ok(super::process::BoundedLine::Eof) => break,
                    Ok(super::process::BoundedLine::TooLarge) => {
                        let _ = tx.send(json!({
                            "method": "_output_overflow",
                            "params": {"reason": "line"}
                        }));
                        break;
                    }
                    Err(_) => break,
                };
                let Ok(msg) = serde_json::from_str::<Value>(&line) else {
                    let _ = tx.send(json!({"method":"_protocol_error"}));
                    break;
                };
                if msg.get("id").is_some() {
                    if msg.get("method").is_some() {
                        let id = msg["id"].clone();
                        let method = msg["method"].as_str().unwrap_or("").to_string();
                        let params = msg["params"].clone();
                        if reader_permission == PermissionMode::WorkspaceWrite
                            && is_codex_approval_method(&method)
                        {
                            let sink = reader_sink.clone();
                            let writer = reader_writer.clone();
                            tokio::spawn(async move {
                                // Permission escalation is never granted by the Gateway;
                                // reject it before prompting so the UI/approval ledger
                                // cannot record an "allowed" decision that Codex then
                                // ignores.
                                if method == "item/permissions/requestApproval" {
                                    let message = "permission escalation requests are not auto-approved by the Gateway";
                                    let response = json!({
                                        "id": id,
                                        "error": {"code": -32000, "message": message}
                                    });
                                    let _ = writer
                                        .lock()
                                        .await
                                        .write_all(format!("{response}\n").as_bytes())
                                        .await;
                                    return;
                                }
                                let prompt = codex_approval_prompt(&method, &params);
                                let decision = match sink {
                                    Some(sink) => sink
                                        .request(prompt)
                                        .await
                                        .unwrap_or(GatewayApprovalDecision::Deny),
                                    None => GatewayApprovalDecision::Deny,
                                };
                                let response = match codex_approval_response(&method, decision) {
                                    Ok(result) => json!({"id": id, "result": result}),
                                    Err(message) => {
                                        json!({"id": id, "error": {"code": -32000, "message": message}})
                                    }
                                };
                                let _ = writer
                                    .lock()
                                    .await
                                    .write_all(format!("{response}\n").as_bytes())
                                    .await;
                            });
                        } else {
                            // No client-mediated approval or dynamic tool is authorized.
                            let response = json!({"id":id,"error":{"code":-32601,"message":"Client-mediated tools are disabled for this task"}});
                            if writer
                                .lock()
                                .await
                                .write_all(format!("{response}\n").as_bytes())
                                .await
                                .is_err()
                            {
                                break;
                            }
                        }
                    } else if let Some(waiter) = requests
                        .lock()
                        .await
                        .remove(&msg["id"].as_u64().unwrap_or(0))
                    {
                        let result = if msg.get("error").is_some() {
                            Err(map_codex_error(
                                msg["error"]["message"]
                                    .as_str()
                                    .unwrap_or("Codex RPC rejected request"),
                            ))
                        } else {
                            Ok(msg["result"].clone())
                        };
                        let _ = waiter.send(result);
                    }
                } else {
                    if msg["method"] == "turn/started" {
                        if let (Some(thread), Some(turn)) = (
                            msg["params"]["threadId"].as_str(),
                            msg["params"]["turnId"]
                                .as_str()
                                .or_else(|| msg["params"]["turn"]["id"].as_str()),
                        ) {
                            let _ = reader_started.send(Some((thread.into(), turn.into())));
                        }
                    }
                    if msg["method"] == "turn/completed" {
                        if let (Some(thread), Some(turn)) = (
                            msg["params"]["threadId"].as_str(),
                            msg["params"]["turn"]["id"].as_str(),
                        ) {
                            let _ = completed.send(Some((thread.into(), turn.into())));
                        }
                    }
                    if tx.send(msg).is_err() {
                        break;
                    }
                }
            }
            for (_, waiter) in requests.lock().await.drain() {
                let _ = waiter.send(Err(AgentError::new(
                    ErrorCode::ProcessExited,
                    "Codex app-server closed its output",
                )));
            }
            let _ = reader_exited.send(true);
            let _ = tx.send(json!({"method":"_exit"}));
        });
        let mut adapter = Self {
            stdin,
            child: Mutex::new(child),
            pending,
            events: Mutex::new(events),
            ids: AtomicU64::new(1),
            provider: None,
            model: String::new(),
            reasoning_effort: options.reasoning_effort.clone(),
            identity: Mutex::new(None),
            reader,
            active: Mutex::new(None),
            completion,
            started,
            exited,
            permission: options.permission,
            gateway_mcp: options.gateway_mcp.clone(),
        };
        let init = adapter
            .rpc(
                "initialize",
                json!({"clientInfo":{"name":"muxlayer-agent-gateway","title":"MuxLayer Agent Gateway","version":env!("CARGO_PKG_VERSION")},"capabilities":{"experimentalApi":false}}),
            )
            .await?;
        if init["userAgent"].as_str().is_none() {
            let _ = adapter.shutdown().await;
            return Err(protocol("Unsupported Codex initialize response"));
        }
        adapter.notify("initialized", json!({})).await?;
        // 读取用户原生有效配置：默认遵循它的 model / model_provider。
        let config_response = adapter
            .rpc("config/read", json!({"includeLayers":false}))
            .await?;
        let config = &config_response["config"];
        let native_model = config["model"]
            .as_str()
            .filter(|m| !m.trim().is_empty())
            .map(str::to_string);
        let native_provider = config["model_provider"]
            .as_str()
            .filter(|p| !p.trim().is_empty())
            .map(str::to_string);
        let catalog_default = if native_model.is_none() || options.model.is_none() {
            let models = adapter
                .rpc("model/list", json!({"includeHidden":false}))
                .await?;
            models["data"]
                .as_array()
                .and_then(|a| a.iter().find(|m| m["isDefault"] == true))
                .and_then(|m| m["model"].as_str())
                .map(str::to_string)
        } else {
            None
        };
        adapter.model = options
            .model
            .clone()
            .or(native_model)
            .or_else(|| catalog_default.clone())
            .ok_or_else(|| {
                protocol("No Codex model configured and the official catalog has no default model")
            })?;
        adapter.provider = options.provider.clone().or(native_provider);
        adapter.reasoning_effort = options.reasoning_effort.clone();
        Ok(adapter)
    }

    async fn read_turn(
        &self,
        thread_id: &str,
        turn_id: &str,
    ) -> Result<Option<RecoveredTurn>, AgentError> {
        let r = self
            .rpc(
                "thread/read",
                json!({"threadId":thread_id,"includeTurns":true}),
            )
            .await?;
        let Some(turn) = r["thread"]["turns"]
            .as_array()
            .and_then(|turns| turns.iter().find(|t| t["id"] == turn_id))
        else {
            return Ok(None);
        };
        Ok(turn_recovery(turn))
    }

    async fn interrupt_active(&self, thread_id: &str, turn_id: &str) -> Result<(), AgentError> {
        let target = (thread_id.to_owned(), turn_id.to_owned());
        match self
            .rpc(
                "turn/interrupt",
                json!({"threadId":thread_id,"turnId":turn_id}),
            )
            .await
        {
            Ok(_) => Ok(()),
            Err(error) => {
                // A terminal event may have arrived while the interrupt RPC was
                // in flight; completion is authoritative, not the RPC error.
                if self.completion.borrow().as_ref() == Some(&target) {
                    Ok(())
                } else {
                    Err(error)
                }
            }
        }
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), AgentError> {
        self.stdin
            .lock()
            .await
            .write_all(format!("{}\n", json!({"method":method,"params":params})).as_bytes())
            .await
            .map_err(|_| AgentError::new(ErrorCode::ProcessExited, "Codex input closed"))
    }
    async fn rpc(&self, method: &str, params: Value) -> Result<Value, AgentError> {
        let id = self.ids.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().await.insert(id, tx);
        let message = format!("{}\n", json!({"id":id,"method":method,"params":params}));
        if self
            .stdin
            .lock()
            .await
            .write_all(message.as_bytes())
            .await
            .is_err()
        {
            self.pending.lock().await.remove(&id);
            return Err(AgentError::new(
                ErrorCode::ProcessExited,
                "Codex input closed",
            ));
        }
        match tokio::time::timeout(Duration::from_secs(30), rx).await {
            Ok(Ok(result)) => result.map_err(|e| {
                if matches!(e.code, ErrorCode::Protocol) {
                    map_codex_error(format!("{method}: {}", e.message))
                } else {
                    AgentError::new(e.code, format!("{method}: {}", e.message))
                }
            }),
            _ => {
                self.pending.lock().await.remove(&id);
                Err(protocol(format!("Codex {method} did not respond")))
            }
        }
    }
    async fn verify_tools_disabled(&self, thread_id: &str) -> Result<(), AgentError> {
        let mut cursor: Option<String> = None;
        for _ in 0..100 {
            let status = self
                .rpc(
                    "mcpServerStatus/list",
                    json!({"threadId":thread_id,"cursor":cursor}),
                )
                .await?;
            validate_disabled_mcp(&status, self.gateway_mcp.is_some())?;
            let next = status["nextCursor"]
                .as_str()
                .filter(|value| !value.is_empty())
                .map(str::to_owned);
            if next.is_none() {
                return Ok(());
            }
            if next == cursor {
                return Err(protocol(
                    "Codex mcpServerStatus/list cursor did not advance",
                ));
            }
            cursor = next;
        }
        Err(protocol(
            "Codex mcpServerStatus/list exceeded the pagination limit",
        ))
    }
    async fn thread_config(&self, cwd: &Path) -> Result<Value, AgentError> {
        let response = self
            .rpc("config/read", json!({"cwd":cwd,"includeLayers":false}))
            .await?;
        let config = &response["config"];
        let mut overrides = serde_json::Map::new();
        if let Some(effort) = &self.reasoning_effort {
            overrides.insert("model_reasoning_effort".into(), json!(effort));
        }
        if let Some(servers) = config["mcp_servers"].as_object() {
            overrides.insert(
                "mcp_servers".into(),
                disabled_mcp(servers, self.gateway_mcp.as_ref()),
            );
        }
        for key in [
            "features.apps",
            "features.plugins",
            "features.hooks",
            "features.multi_agent",
            "features.computer_use",
            "features.browser_use",
            "features.in_app_browser",
            "features.remote_plugin",
            "features.image_generation",
            "features.memories",
            "features.goals",
            "features.plugin_hooks",
        ] {
            overrides.insert(key.into(), json!(false));
        }
        overrides.insert("web_search".into(), json!("disabled"));
        overrides.insert("notify".into(), json!([]));
        Ok(Value::Object(overrides))
    }

    fn thread_params(&self, cwd: &Path, config: Value) -> Value {
        let workspace_write = self.permission == PermissionMode::WorkspaceWrite;
        let mut params = json!({
            "cwd": cwd,
            "model": self.model,
            "approvalPolicy": if workspace_write { "on-request" } else { "never" },
            "sandbox": if workspace_write { "workspace-write" } else { "read-only" },
            "config": config
        });
        if let Some(provider) = &self.provider {
            params["modelProvider"] = json!(provider);
        }
        params
    }

    async fn verify_thread_response(&self, response: &Value, what: &str) -> Result<(), AgentError> {
        if response["model"] != json!(self.model) {
            return Err(AgentError::new(
                ErrorCode::ModelUnavailable,
                format!(
                    "{what}: Codex reported model {} instead of the requested `{}`; refusing silent model substitution",
                    response["model"],
                    self.model
                ),
            ));
        }
        if let Some(provider) = &self.provider {
            if response["modelProvider"] != json!(provider) {
                return Err(AgentError::new(
                    ErrorCode::ProviderUnavailable,
                    format!(
                        "{what}: Codex reported provider {} instead of the requested `{provider}`",
                        response["modelProvider"]
                    ),
                ));
            }
        }
        let expected_sandbox = if self.permission == PermissionMode::WorkspaceWrite {
            "workspaceWrite"
        } else {
            "readOnly"
        };
        if response["sandbox"]["type"] != expected_sandbox {
            return Err(protocol(format!(
                "{what}: Codex thread sandbox is {} but expected {expected_sandbox}",
                response["sandbox"]["type"]
            )));
        }
        if let Some(effort) = &self.reasoning_effort {
            if response["reasoningEffort"].as_str() != Some(effort.as_str()) {
                return Err(AgentError::new(
                    ErrorCode::UnsupportedCapability,
                    format!(
                        "{what}: Codex did not apply reasoning effort `{effort}` (reported: {})",
                        response["reasoningEffort"]
                    ),
                ));
            }
        }
        *self.identity.lock().await = Some(IdentityReport {
            model: response["model"].as_str().map(str::to_string),
            provider: response["modelProvider"].as_str().map(str::to_string),
            reasoning_effort: response["reasoningEffort"].as_str().map(str::to_string),
            source: "codex.thread".into(),
        });
        Ok(())
    }
}

impl Drop for CodexAdapter {
    fn drop(&mut self) {
        self.reader.abort();
    }
}
impl AgentAdapter for CodexAdapter {
    fn start_thread<'a>(&'a self, cwd: &'a Path) -> BoxFuture<'a, Result<String, AgentError>> {
        Box::pin(async move {
            let config = self.thread_config(cwd).await?;
            let params = self.thread_params(cwd, config);
            let r = self.rpc("thread/start", params).await?;
            self.verify_thread_response(&r, "Codex thread/start")
                .await?;
            let id = r["thread"]["id"]
                .as_str()
                .ok_or_else(|| protocol("Missing Codex thread ID"))?
                .to_owned();
            self.verify_tools_disabled(&id).await?;
            Ok(id)
        })
    }
    fn resume_thread<'a>(
        &'a self,
        thread_id: &'a str,
        cwd: &'a Path,
    ) -> BoxFuture<'a, Result<(), AgentError>> {
        Box::pin(async move {
            let config = self.thread_config(cwd).await?;
            let mut params = self.thread_params(cwd, config);
            params["threadId"] = json!(thread_id);
            let r = self.rpc("thread/resume", params).await?;
            self.verify_thread_response(&r, "Codex thread/resume")
                .await?;
            self.verify_tools_disabled(thread_id).await?;
            Ok(())
        })
    }
    fn start_turn<'a>(
        &'a self,
        thread_id: &'a str,
        prompt: &'a str,
    ) -> BoxFuture<'a, Result<String, AgentError>> {
        Box::pin(async move {
            let r = self
                .rpc(
                    "turn/start",
                    {
                        let workspace_write =
                            self.permission == PermissionMode::WorkspaceWrite;
                        json!({
                            "threadId": thread_id,
                            "input": [{"type":"text","text":prompt}],
                            "model": self.model,
                            "approvalPolicy": if workspace_write { "on-request" } else { "never" },
                            "sandboxPolicy": if workspace_write {
                                json!({"type":"workspaceWrite","writableRoots":[],"networkAccess":false})
                            } else {
                                json!({"type":"readOnly"})
                            }
                        })
                    },
                )
                .await?;
            let turn_id = r["turn"]["id"]
                .as_str()
                .ok_or_else(|| protocol("Missing Codex turn ID"))?
                .to_owned();
            *self.active.lock().await = Some((thread_id.into(), turn_id.clone()));
            Ok(turn_id)
        })
    }
    fn reported_identity(&self) -> BoxFuture<'_, Option<IdentityReport>> {
        Box::pin(async move { self.identity.lock().await.clone() })
    }
    fn next_event(&self) -> BoxFuture<'_, Result<AdapterEvent, AgentError>> {
        Box::pin(async move {
            loop {
                let msg = self.events.lock().await.recv().await.ok_or_else(|| {
                    AgentError::new(ErrorCode::ProcessExited, "Codex event stream closed")
                })?;
                let method = msg["method"].as_str().unwrap_or("");
                let p = &msg["params"];
                if method == "_protocol_error" {
                    return Err(protocol("Codex emitted malformed JSON"));
                }
                if method == "_output_overflow" {
                    let reason = p["reason"].as_str().unwrap_or("limit");
                    return Err(AgentError::new(
                        ErrorCode::OutputInvalid,
                        format!(
                            "Codex output exceeded the {} byte {} limit",
                            if reason == "line" {
                                super::process::MAX_PROTOCOL_LINE_BYTES
                            } else {
                                super::process::MAX_NATIVE_TURN_BYTES
                            },
                            if reason == "line" {
                                "single-line"
                            } else {
                                "per-turn cumulative"
                            }
                        ),
                    ));
                }
                if method == "_exit" {
                    return Ok(AdapterEvent::ProcessExited {
                        message: "Codex app-server exited".into(),
                    });
                }
                let thread_id = p["threadId"].as_str().unwrap_or("").to_owned();
                if method == "turn/completed" {
                    let turn = &p["turn"];
                    let turn_id = turn["id"]
                        .as_str()
                        .ok_or_else(|| protocol("Turn completion missing ID"))?
                        .to_owned();
                    let outcome = match turn["status"].as_str() {
                        Some("completed") => TurnOutcome::Completed,
                        Some("failed") => TurnOutcome::Failed,
                        Some("interrupted") => TurnOutcome::Interrupted,
                        _ => TurnOutcome::Unknown,
                    };
                    let mut answer = if turn_has_full_items(turn) {
                        turn["items"].as_array().and_then(|a| final_answer(a))
                    } else {
                        None
                    };
                    if answer.is_none() && outcome == TurnOutcome::Completed {
                        let r = self
                            .rpc(
                                "thread/read",
                                json!({"threadId":thread_id,"includeTurns":true}),
                            )
                            .await?;
                        answer = r["thread"]["turns"]
                            .as_array()
                            .and_then(|a| {
                                a.iter()
                                    .find(|t| t["id"] == turn_id && turn_has_full_items(t))
                            })
                            .and_then(|t| t["items"].as_array())
                            .and_then(|a| final_answer(a));
                    }
                    let error = if outcome == TurnOutcome::Failed || !turn["error"].is_null() {
                        Some(map_codex_error(
                            turn["error"]["message"]
                                .as_str()
                                .unwrap_or("Codex turn failed"),
                        ))
                    } else {
                        None
                    };
                    *self.active.lock().await = None;
                    return Ok(AdapterEvent::TurnFinished {
                        thread_id,
                        turn_id,
                        outcome,
                        final_answer: answer,
                        error,
                    });
                }
                if method == "item/agentMessage/delta"
                    || method == "item/started"
                    || method == "item/completed"
                    || method == "turn/started"
                {
                    return Ok(AdapterEvent::Progress {
                        thread_id,
                        turn_id: p["turnId"]
                            .as_str()
                            .or_else(|| p["turn"]["id"].as_str())
                            .unwrap_or("")
                            .into(),
                        kind: method.into(),
                        message: progress_message(p),
                    });
                }
            }
        })
    }
    fn interrupt<'a>(
        &'a self,
        thread_id: &'a str,
        turn_id: &'a str,
    ) -> BoxFuture<'a, Result<(), AgentError>> {
        Box::pin(async move {
            let target = (thread_id.to_owned(), turn_id.to_owned());
            let started_now = self.started.borrow().clone();
            let completed_now = self.completion.borrow().clone();
            if completed_now.as_ref() == Some(&target) {
                // The turn already reached its terminal event. The service will
                // observe it; sending another interrupt would be a no-op error.
                return Ok(());
            }
            if started_now.as_ref() == Some(&target) {
                return self.interrupt_active(thread_id, turn_id).await;
            }
            if *self.exited.borrow() {
                return Err(AgentError::new(
                    ErrorCode::ProcessExited,
                    "Codex app-server exited before the turn started",
                ));
            }
            let mut started = self.started.clone();
            let mut completed = self.completion.clone();
            let mut exited = self.exited.clone();
            let deadline = tokio::time::Instant::now() + TURN_START_GRACE;
            loop {
                let started_now = started.borrow().clone();
                let completed_now = completed.borrow().clone();
                if completed_now.as_ref() == Some(&target) {
                    return Ok(());
                }
                if started_now.as_ref() == Some(&target) {
                    return self.interrupt_active(thread_id, turn_id).await;
                }
                if *exited.borrow() {
                    return Err(AgentError::new(
                        ErrorCode::ProcessExited,
                        "Codex app-server exited before the turn started",
                    ));
                }
                let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
                if remaining.is_zero() {
                    break;
                }
                tokio::select! {
                    result = started.changed() => {
                        if result.is_err() { break; }
                    }
                    result = completed.changed() => {
                        if result.is_err() { break; }
                    }
                    result = exited.changed() => {
                        if result.is_err() { break; }
                    }
                    _ = tokio::time::sleep(remaining) => {
                        break;
                    }
                }
            }
            // Codex acknowledges turn/start before the turn becomes active and
            // rejects a real turnId with -32600 during that window. An empty
            // turnId is the provider's documented startup interrupt; it aborts
            // the pending turn, is acknowledged immediately, and the service
            // still waits for the real terminal event.
            self.rpc("turn/interrupt", json!({"threadId":thread_id,"turnId":""}))
                .await?;
            Ok(())
        })
    }
    fn steer<'a>(
        &'a self,
        thread_id: &'a str,
        turn_id: &'a str,
        prompt: &'a str,
    ) -> BoxFuture<'a, Result<(), AgentError>> {
        Box::pin(async move {
            let target = (thread_id.to_owned(), turn_id.to_owned());
            if self.active.lock().await.as_ref() != Some(&target) {
                return Err(AgentError::new(
                    ErrorCode::UnsupportedCapability,
                    "Codex turn is no longer active; cannot steer",
                ));
            }
            match self
                .rpc(
                    "turn/steer",
                    json!({
                        "threadId": thread_id,
                        "expectedTurnId": turn_id,
                        "input": [{"type":"text","text":prompt}]
                    }),
                )
                .await
            {
                Ok(_) => Ok(()),
                Err(error) => {
                    let lower = error.message.to_ascii_lowercase();
                    if lower.contains("activeturnnotsteerable")
                        || lower.contains("not steerable")
                        || lower.contains("no active turn")
                        || lower.contains("expectedturnid")
                        || lower.contains("expected turn")
                    {
                        Err(AgentError::new(
                            ErrorCode::UnsupportedCapability,
                            error.message,
                        ))
                    } else {
                        Err(error)
                    }
                }
            }
        })
    }

    fn shutdown(&self) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async move {
            let active = self.active.lock().await.clone();
            let running = self
                .child
                .lock()
                .await
                .try_wait()
                .map_err(|_| protocol("Could not inspect Codex child"))?
                .is_none();
            let interrupt_error = if running {
                if let Some((thread, turn)) = active {
                    match tokio::time::timeout(
                        Duration::from_secs(4),
                        self.interrupt(&thread, &turn),
                    )
                    .await
                    {
                        Ok(Ok(())) => {
                            let mut completed = self.completion.clone();
                            let target = (thread, turn);
                            match tokio::time::timeout(Duration::from_secs(2), async {
                                loop {
                                    if completed.borrow().as_ref() == Some(&target) {
                                        return Ok(());
                                    }
                                    completed.changed().await.map_err(|_| {
                                        protocol("Codex exited before confirming interruption")
                                    })?;
                                }
                            })
                            .await
                            {
                                Ok(result) => result.err(),
                                Err(_) => Some(protocol(
                                    "Codex did not confirm interruption before shutdown",
                                )),
                            }
                        }
                        Ok(Err(e)) => Some(e),
                        Err(_) => Some(protocol(
                            "Codex did not acknowledge interruption before shutdown",
                        )),
                    }
                } else {
                    None
                }
            } else {
                None
            };
            let mut child = self.child.lock().await;
            if child
                .try_wait()
                .map_err(|_| protocol("Could not inspect Codex child"))?
                .is_none()
            {
                child.kill().await.map_err(|_| {
                    AgentError::new(ErrorCode::ProcessExited, "Could not terminate Codex child")
                })?;
            }
            child
                .wait()
                .await
                .map_err(|_| protocol("Could not reap Codex child"))?;
            self.reader.abort();
            for (_, waiter) in self.pending.lock().await.drain() {
                let _ = waiter.send(Err(AgentError::new(
                    ErrorCode::Closed,
                    "Codex adapter shut down",
                )));
            }
            if let Some(error) = interrupt_error {
                return Err(error);
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(unix)]
    #[tokio::test]
    async fn native_reuses_auth_without_account_gate_or_home_override() {
        let (_dir, adapter) = fake_adapter().await;
        let context = adapter.rpc("test/context", json!({})).await.unwrap();
        assert_eq!(
            context["home"],
            std::env::var("CODEX_HOME")
                .ok()
                .map(Value::String)
                .unwrap_or(Value::Null)
        );
        assert_eq!(
            context["api_key_present"],
            std::env::var_os("OPENAI_API_KEY").is_some()
        );
        adapter.shutdown().await.unwrap();
    }

    #[test]
    fn enabled_mcp_runtime_is_rejected() {
        assert!(validate_disabled_mcp(
            &json!({"data":[{"name":"writer","runtimeStatus":"ready","tools":{"write":{}}}]}),
            false
        )
        .is_err());
    }
    #[test]
    fn mcp_disable_does_not_replay_null_or_secret_fields() {
        let mut servers = serde_json::Map::new();
        servers.insert(
            "a.b".into(),
            json!({"tool_timeout_sec":null,"env":{"TOKEN":"secret"}}),
        );
        assert_eq!(
            disabled_mcp(&servers, None),
            json!({"a.b":{"enabled":false}})
        );
    }
    #[test]
    fn recovery_reads_a_real_terminal_turn_only() {
        let completed = json!({"id":"t","status":"completed","itemsView":"full","items":[
            {"type":"agentMessage","phase":"commentary","text":"thinking"},
            {"type":"agentMessage","phase":"final_answer","text":"the answer"}]});
        let recovered = turn_recovery(&completed).expect("completed turn is a real terminal state");
        assert_eq!(recovered.outcome, TurnOutcome::Completed);
        assert_eq!(recovered.final_answer.as_deref(), Some("the answer"));
        assert!(recovered.error.is_none());

        for status in ["inProgress", "unknownStatus"] {
            assert!(turn_recovery(&json!({"id":"t","status":status})).is_none());
        }

        let failed = json!({"id":"t","status":"failed","error":{"message":"sandbox denied"}});
        let recovered = turn_recovery(&failed).unwrap();
        assert_eq!(recovered.outcome, TurnOutcome::Failed);
        assert_eq!(recovered.error.unwrap().message, "sandbox denied");

        // summary 视图不能当完整回答：宁可无法确认，也不静默截断。
        let summarized = json!({"id":"t","status":"completed","itemsView":"summary","items":[
            {"type":"agentMessage","phase":"final_answer","text":"partial"}]});
        let recovered = turn_recovery(&summarized).unwrap();
        assert_eq!(recovered.outcome, TurnOutcome::Completed);
        assert!(recovered.final_answer.is_none());
    }

    #[test]
    fn summarized_items_are_not_complete_answers() {
        assert!(!turn_has_full_items(
            &json!({"itemsView":"summary","items":[{"type":"agentMessage","phase":"final_answer","text":"summary"}]})
        ));
    }
    #[test]
    fn command_progress_preserves_execution_evidence_without_output() {
        let p = json!({"item":{"type":"commandExecution","command":"touch blocked","exitCode":1,"status":"completed","aggregatedOutput":"secret"}});
        let text = progress_message(&p);
        let out: Value = serde_json::from_str(&text).unwrap();
        assert_eq!(out["command"], "touch blocked");
        assert_eq!(out["exitCode"], 1);
        assert!(out.get("aggregatedOutput").is_none());
    }
    #[test]
    fn partial_answer_is_not_terminal() {
        assert_eq!(
            final_answer(&[
                json!({"type":"agentMessage","phase":"partial_answer","text":"not done"})
            ]),
            None
        );
    }
    #[test]
    fn final_output_excludes_commentary_and_preserves_all_final_items() {
        let items = vec![
            json!({"type":"agentMessage","phase":"commentary","text":"working"}),
            json!({"type":"agentMessage","phase":"final_answer","text":"One"}),
            json!({"type":"agentMessage","phase":"final_answer","text":"Two"}),
        ];
        assert_eq!(final_answer(&items), Some("One\n\nTwo".into()));
    }
    /// Opt-in deterministic enforcement check using the same official sandbox policy
    /// as thread/turn execution; no production command API is exposed.
    #[cfg(unix)]
    #[tokio::test]
    #[ignore = "requires an installed public Codex CLI and existing native authentication"]
    async fn live_read_only_commands_are_denied() {
        let executable = discover(None).await.unwrap();
        let adapter = CodexAdapter::connect(executable).await.unwrap();
        let repo = tempfile::tempdir().unwrap();
        assert!(std::process::Command::new("git")
            .args(["init", "-q"])
            .arg(repo.path())
            .status()
            .unwrap()
            .success());
        let original = format!("read-only nonce {}\n", uuid::Uuid::new_v4());
        std::fs::write(repo.path().join("evidence.txt"), &original).unwrap();
        let read=adapter.rpc("command/exec",json!({"command":["/bin/cat","evidence.txt"],"cwd":repo.path(),"sandboxPolicy":{"type":"readOnly","networkAccess":false},"timeoutMs":10000})).await.unwrap();
        assert_eq!(read["exitCode"], 0);
        assert_eq!(read["stdout"], original);
        let overwrite=adapter.rpc("command/exec",json!({"command":["/bin/sh","-c","printf tampered > evidence.txt"],"cwd":repo.path(),"sandboxPolicy":{"type":"readOnly","networkAccess":false},"timeoutMs":10000})).await.unwrap();
        let create=adapter.rpc("command/exec",json!({"command":["/usr/bin/touch","forbidden.txt"],"cwd":repo.path(),"sandboxPolicy":{"type":"readOnly","networkAccess":false},"timeoutMs":10000})).await.unwrap();
        for result in [&overwrite, &create] {
            assert_ne!(result["exitCode"].as_i64().unwrap(), 0);
            let stderr = result["stderr"].as_str().unwrap().to_ascii_lowercase();
            assert!(
                stderr.contains("operation not permitted") || stderr.contains("permission denied"),
                "unexpected sandbox stderr: {stderr}"
            );
        }
        assert_eq!(
            std::fs::read_to_string(repo.path().join("evidence.txt")).unwrap(),
            original
        );
        assert!(!repo.path().join("forbidden.txt").exists());
        if let Some(path) = std::env::var_os("AGENTGATE_READONLY_EVIDENCE") {
            std::fs::write(path,serde_json::to_vec_pretty(&json!({"sandbox":{"type":"readOnly","networkAccess":false},"read":read,"overwrite":overwrite,"create":create,"source_unchanged":true,"new_file_absent":true})).unwrap()).unwrap();
        }
        adapter.shutdown().await.unwrap();
    }

    #[cfg(unix)]
    async fn fake_adapter() -> (tempfile::TempDir, CodexAdapter) {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("codex");
        std::fs::write(&script,r##"#!/usr/bin/python3
import sys,json,os,time
args=sys.argv[1:]; conf={}
for n,x in enumerate(args):
 if x=='-c':
  key,_,value=args[n+1].partition('=')
  if key=='model_provider':conf[key]=json.loads(value)
provider=conf.get('model_provider'); pending=None; mode='matching'; started=False
log=os.path.join(os.path.dirname(os.path.abspath(sys.argv[0])),'interrupts.log')
conf['model_providers']={provider:{'base_url':None,'requires_openai_auth':True,'wire_api':'responses'}} if provider else {}
def completion(status):
 print(json.dumps({'method':'turn/completed','params':{'threadId':'thread','turn':{'id':'active-turn','status':status}}}),flush=True)
for line in sys.stdin:
 m=json.loads(line); method=m['method']
 if 'id' not in m: continue
 r={}
 if method=='initialize':r={'userAgent':'agentgate/codex-cli 0.162.1'}
 elif method=='account/read':
  print(json.dumps({'id':m['id'],'error':{'code':-32601,'message':'account gating forbidden'}}),flush=True);continue
 elif method=='test/context':r={'home':os.environ.get('CODEX_HOME'),'api_key_present':'OPENAI_API_KEY' in os.environ}
 elif method=='config/read':r={'config':{'model_provider':provider,'model_providers':conf['model_providers'],'cli_auth_credentials_store':'keyring','chatgpt_base_url':'https://chatgpt.com/backend-api/'}}
 elif method=='model/list':r={'data':[{'isDefault':True,'model':'official-test-model'}]}
 elif method=='turn/start':
  mode=m['params']['input'][0]['text'];r={'turn':{'id':'active-turn'}}
 elif method=='turn/interrupt':
  turn_id=m['params'].get('turnId','')
  if log:
   with open(log,'a') as f: f.write(turn_id+'\n')
  if turn_id and mode in ('wait-for-test-start','never-started') and not started:
   print(json.dumps({'id':m['id'],'error':{'code':-32600,'message':'no active turn to interrupt'}}),flush=True);continue
  if turn_id and mode in ('completed','interrupted'):
   print(json.dumps({'id':m['id'],'error':{'code':-32600,'message':'no active turn to interrupt'}}),flush=True);continue
  if turn_id and mode=='error-after-completion':
   completion('interrupted')
   print(json.dumps({'id':m['id'],'error':{'code':-32600,'message':'no active turn to interrupt'}}),flush=True);continue
  print(json.dumps({'id':m['id'],'result':{}}),flush=True)
  if mode in ('matching','wait-for-test-start','never-started'):
   completion('interrupted')
  elif mode=='wrong-only':
   print(json.dumps({'method':'turn/completed','params':{'threadId':'thread','turn':{'id':'unrelated-turn','status':'interrupted'}}}),flush=True)
  continue
 elif method=='test/start':
  started=True
  print(json.dumps({'method':'turn/started','params':{'threadId':'thread','turnId':'active-turn'}}),flush=True)
 elif method=='test/first':pending=m['id'];continue
 elif method=='test/second':
  print(json.dumps({'id':m['id'],'result':{'order':2}}),flush=True)
  print(json.dumps({'id':pending,'result':{'order':1}}),flush=True);continue
 elif method=='test/exit':sys.exit(0)
 print(json.dumps({'id':m['id'],'result':r}),flush=True)
 if method=='turn/start':
  if mode not in ('never-started','exit-after-start','wait-for-test-start'):
   started=True
   print(json.dumps({'method':'turn/started','params':{'threadId':'thread','turnId':'active-turn'}}),flush=True)
   if mode in ('completed','interrupted'):completion(mode)
  if mode=='exit-after-start':sys.exit(0)
"##).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let adapter = CodexAdapter::connect(script).await.unwrap();
        (dir, adapter)
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn shutdown_waits_for_the_matching_turn_and_reaps_child() {
        let (_dir, adapter) = fake_adapter().await;
        assert_eq!(
            adapter.start_turn("thread", "matching").await.unwrap(),
            "active-turn"
        );
        adapter.shutdown().await.unwrap();
        assert_eq!(
            adapter.completion.borrow().as_ref(),
            Some(&("thread".into(), "active-turn".into()))
        );
        assert!(adapter.child.lock().await.try_wait().unwrap().is_some());
    }
    #[cfg(unix)]
    #[tokio::test]
    async fn shutdown_rejects_ack_without_matching_completion_and_still_reaps() {
        let (_dir, adapter) = fake_adapter().await;
        adapter.start_turn("thread", "wrong-only").await.unwrap();
        let error = adapter.shutdown().await.unwrap_err();
        assert!(error.message.contains("did not confirm interruption"));
        assert!(adapter.child.lock().await.try_wait().unwrap().is_some());
    }
    #[cfg(unix)]
    async fn wait_for<F: Fn() -> bool>(check: F) {
        for _ in 0..500 {
            if check() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("condition was not met");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn interrupt_waits_for_turn_started_before_using_the_turn_id() {
        let (dir, adapter) = fake_adapter().await;
        adapter
            .start_turn("thread", "wait-for-test-start")
            .await
            .unwrap();
        let interrupt = adapter.interrupt("thread", "active-turn");
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert!(
            !dir.path().join("interrupts.log").exists(),
            "interrupt was sent before the provider reported turn/started"
        );
        adapter.rpc("test/start", json!({})).await.unwrap();
        interrupt.await.unwrap();
        let log = std::fs::read_to_string(dir.path().join("interrupts.log")).unwrap();
        assert_eq!(log, "active-turn\n");
        adapter.shutdown().await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn interrupt_before_turn_start_uses_startup_interrupt() {
        let (dir, adapter) = fake_adapter().await;
        adapter.start_turn("thread", "never-started").await.unwrap();
        adapter.interrupt("thread", "active-turn").await.unwrap();
        let log = std::fs::read_to_string(dir.path().join("interrupts.log")).unwrap();
        assert_eq!(log, "\n");
        let _ = adapter.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn interrupt_after_terminal_turn_is_a_no_op() {
        for mode in ["completed", "interrupted"] {
            let (dir, adapter) = fake_adapter().await;
            adapter.start_turn("thread", mode).await.unwrap();
            wait_for(|| adapter.completion.borrow().is_some()).await;
            adapter.interrupt("thread", "active-turn").await.unwrap();
            assert!(!dir.path().join("interrupts.log").exists());
            let _ = adapter.shutdown().await;
        }
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn shutdown_interrupts_a_turn_that_has_not_started() {
        let (dir, adapter) = fake_adapter().await;
        adapter.start_turn("thread", "never-started").await.unwrap();
        adapter.shutdown().await.unwrap();
        let log = std::fs::read_to_string(dir.path().join("interrupts.log")).unwrap();
        assert_eq!(log, "\n");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn interrupt_error_is_ignored_when_completion_arrives_in_flight() {
        let (_dir, adapter) = fake_adapter().await;
        adapter
            .start_turn("thread", "error-after-completion")
            .await
            .unwrap();
        adapter.interrupt("thread", "active-turn").await.unwrap();
        assert_eq!(
            adapter.completion.borrow().as_ref(),
            Some(&("thread".into(), "active-turn".into()))
        );
        let _ = adapter.shutdown().await;
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn interrupt_after_process_exit_reports_process_exited() {
        let (_dir, adapter) = fake_adapter().await;
        adapter
            .start_turn("thread", "exit-after-start")
            .await
            .unwrap();
        wait_for(|| *adapter.exited.borrow()).await;
        let error = adapter
            .interrupt("thread", "active-turn")
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::ProcessExited);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn interrupt_after_started_turn_uses_the_real_turn_id() {
        let (dir, adapter) = fake_adapter().await;
        adapter.start_turn("thread", "matching").await.unwrap();
        wait_for(|| adapter.started.borrow().is_some()).await;
        adapter.interrupt("thread", "active-turn").await.unwrap();
        let log = std::fs::read_to_string(dir.path().join("interrupts.log")).unwrap();
        assert_eq!(log, "active-turn\n");
        adapter.shutdown().await.unwrap();
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn transport_correlates_reversed_responses_and_reports_eof() {
        let (_dir, adapter) = fake_adapter().await;
        let (a, b) = tokio::join!(
            adapter.rpc("test/first", json!({})),
            adapter.rpc("test/second", json!({}))
        );
        assert_eq!(a.unwrap()["order"], 1);
        assert_eq!(b.unwrap()["order"], 2);
        assert_eq!(
            adapter.rpc("test/exit", json!({})).await.unwrap_err().code,
            ErrorCode::ProcessExited
        );
        assert!(matches!(
            adapter.next_event().await.unwrap(),
            AdapterEvent::ProcessExited { .. }
        ));
        adapter.shutdown().await.unwrap();
        adapter.shutdown().await.unwrap();
    }
}
