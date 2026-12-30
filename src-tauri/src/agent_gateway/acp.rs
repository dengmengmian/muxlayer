//! Rust 原生 ACP v1 客户端（stdio + newline-delimited JSON-RPC 2.0）。
//!
//! 覆盖 R0 只读执行链路：initialize 能力协商、session/new、
//! session/prompt、session/update 流式事件、session/cancel、
//! session/load（仅当 Agent 声明 loadSession）。
//!
//! 安全边界：
//! - clientCapabilities 关闭 fs / terminal；Agent 发起的客户端请求一律拒绝；
//! - `session/request_permission` 在 R0 只读模式下**永远拒绝**（返回 cancelled），
//!   绝不自动批准任何扩权工具调用；
//! - stderr 单独采集、截断、脱敏，不进入错误消息或 stdout。
//!
//! 协议鲁棒性：按字节 LF 分帧（处理粘包/拆包），单行上限 16 MiB，
//! 非法 UTF-8/JSON 只结束当前 turn，不让 Gateway 崩溃。
use super::manifest::{self, AgentManifest, TemplateValues};
use super::protocol::*;
use serde_json::{json, Value};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc, Mutex,
};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::ChildStdin,
    sync::{mpsc, oneshot, Mutex as AsyncMutex},
};

pub type CapsSink = Arc<dyn Fn(NegotiatedCaps) + Send + Sync>;

const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
const CONTROL_RPC_TIMEOUT: Duration = Duration::from_secs(30);
const STDERR_TAIL_BYTES: usize = 4096;
const SHUTDOWN_WAIT: Duration = Duration::from_secs(5);

fn protocol_error(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::Protocol, message)
}
fn adapter_error(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::Adapter, message)
}

/// 按字节 LF 分帧（允许行尾 CR，不按 Unicode 分隔符切分）。
struct LineFramer {
    buffer: Vec<u8>,
    overflow: bool,
}

impl LineFramer {
    fn new() -> Self {
        Self {
            buffer: Vec::new(),
            overflow: false,
        }
    }

    /// 返回本次 feed 产生的完整行。`Err(())` 表示超长行被丢弃。
    fn feed(&mut self, chunk: &[u8]) -> Vec<Result<Vec<u8>, ()>> {
        let mut lines = Vec::new();
        for &byte in chunk {
            if byte == b'\n' {
                let mut line = std::mem::take(&mut self.buffer);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if self.overflow {
                    self.overflow = false;
                    lines.push(Err(()));
                } else {
                    lines.push(Ok(line));
                }
                continue;
            }
            if self.overflow {
                continue;
            }
            if self.buffer.len() >= MAX_LINE_BYTES {
                self.buffer.clear();
                self.overflow = true;
                continue;
            }
            self.buffer.push(byte);
        }
        lines
    }

    fn flush_partial(&mut self) {
        self.buffer.clear();
        self.overflow = false;
    }
}

fn map_acp_error(message: &str) -> AgentError {
    let lower = message.to_ascii_lowercase();
    let code = if lower.contains("auth") && (lower.contains("required") || lower.contains("login"))
    {
        ErrorCode::AuthRequired
    } else if lower.contains("session")
        && (lower.contains("not found") || lower.contains("unknown"))
    {
        ErrorCode::SessionNotFound
    } else if lower.contains("model")
        && (lower.contains("not found")
            || lower.contains("unavailable")
            || lower.contains("not available"))
    {
        ErrorCode::ModelUnavailable
    } else if lower.contains("429") || lower.contains("rate limit") || lower.contains("quota") {
        ErrorCode::RateLimited
    } else {
        ErrorCode::Protocol
    };
    AgentError::new(code, message)
}

fn turn_outcome(stop_reason: &str) -> TurnOutcome {
    match stop_reason {
        "end_turn" | "max_tokens" | "max_turn_requests" => TurnOutcome::Completed,
        "cancelled" => TurnOutcome::Interrupted,
        "refusal" => TurnOutcome::Failed,
        _ => TurnOutcome::Unknown,
    }
}

struct StderrTail {
    bytes: Vec<u8>,
}

impl StderrTail {
    fn push(&mut self, chunk: &[u8]) {
        self.bytes.extend_from_slice(chunk);
        if self.bytes.len() > STDERR_TAIL_BYTES {
            let excess = self.bytes.len() - STDERR_TAIL_BYTES;
            self.bytes.drain(..excess);
        }
    }
    fn text(&self) -> String {
        let raw = String::from_utf8_lossy(&self.bytes).trim().to_string();
        crate::security::redaction::redact_text(&raw)
    }
}

struct AcpAdapter {
    child: AsyncMutex<Option<super::process::OwnedChild>>,
    stdin: Arc<AsyncMutex<Option<ChildStdin>>>,
    pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, AgentError>>>>>,
    events: AsyncMutex<mpsc::UnboundedReceiver<Value>>,
    sender: mpsc::UnboundedSender<Value>,
    next_id: AtomicU64,
    reader: Mutex<Option<tokio::task::JoinHandle<()>>>,
    stderr_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    stderr_tail: Arc<Mutex<StderrTail>>,
    session_id: Mutex<Option<String>>,
    cwd: Mutex<Option<PathBuf>>,
    turn: Mutex<Option<String>>,
    turn_text: Mutex<String>,
    replaying: Mutex<bool>,
    interrupt_requested: Mutex<Option<String>>,
    negotiated: Mutex<NegotiatedCaps>,
    caps_sink: Option<CapsSink>,
    identity: Mutex<Option<IdentityReport>>,
    prompt_limit: usize,
    output_limit: usize,
}

impl Drop for AcpAdapter {
    fn drop(&mut self) {
        if let Ok(mut reader) = self.reader.try_lock() {
            if let Some(reader) = reader.take() {
                reader.abort();
            }
        }
        if let Ok(mut stderr) = self.stderr_task.try_lock() {
            if let Some(task) = stderr.take() {
                task.abort();
            }
        }
        if let Ok(mut child) = self.child.try_lock() {
            if let Some(child) = child.as_mut() {
                let _ = child.start_kill();
            }
        }
    }
}

impl AcpAdapter {
    fn negotiated_snapshot(&self) -> NegotiatedCaps {
        self.negotiated.lock().unwrap().clone()
    }

    async fn write_line(&self, message: &Value) -> Result<(), AgentError> {
        let mut guard = self.stdin.lock().await;
        let Some(stdin) = guard.as_mut() else {
            return Err(AgentError::new(ErrorCode::Closed, "ACP stdin is closed"));
        };
        let mut encoded = message.to_string();
        encoded.push('\n');
        stdin.write_all(encoded.as_bytes()).await.map_err(|e| {
            AgentError::new(ErrorCode::ProcessExited, format!("ACP write failed: {e}"))
        })?;
        stdin.flush().await.map_err(|e| {
            AgentError::new(ErrorCode::ProcessExited, format!("ACP flush failed: {e}"))
        })
    }

    async fn notify(&self, method: &str, params: Value) -> Result<(), AgentError> {
        self.write_line(&json!({"jsonrpc": "2.0", "method": method, "params": params}))
            .await
    }

    async fn send_request(
        &self,
        method: &str,
        params: Value,
    ) -> oneshot::Receiver<Result<Value, AgentError>> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id, tx);
        let message = json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params});
        if let Err(error) = self.write_line(&message).await {
            if let Some(waiter) = self.pending.lock().unwrap().remove(&id) {
                let _ = waiter.send(Err(error));
            }
        }
        rx
    }

    async fn rpc_with_timeout(
        &self,
        method: &str,
        params: Value,
        timeout: Duration,
    ) -> Result<Value, AgentError> {
        let rx = self.send_request(method, params).await;
        match tokio::time::timeout(timeout, rx).await {
            Ok(Ok(result)) => {
                result.map_err(|e| AgentError::new(e.code, format!("{method}: {}", e.message)))
            }
            Ok(Err(_)) => Err(protocol_error(format!(
                "{method}: ACP request channel closed"
            ))),
            Err(_) => Err(AgentError::timeout(format!("ACP {method} timed out"))),
        }
    }
}

pub struct AcpFactory {
    manifest: AgentManifest,
    executable: PathBuf,
    descriptor: AgentDescriptor,
    caps_sink: Option<CapsSink>,
}

impl AcpFactory {
    pub fn new(
        manifest: AgentManifest,
        executable: PathBuf,
        descriptor: AgentDescriptor,
        caps_sink: Option<CapsSink>,
    ) -> Self {
        Self {
            manifest,
            executable,
            descriptor,
            caps_sink,
        }
    }

    fn resolved_args(&self, options: &RunOptions) -> Result<Vec<String>, AgentError> {
        let values = TemplateValues {
            cwd: options.cwd.to_string_lossy().to_string(),
            session_dir: options.session_dir.to_string_lossy().to_string(),
            agent_id: self.manifest.id.clone(),
            ..TemplateValues::default()
        };
        manifest::render_args(&self.manifest.args, &["cwd"], &values)
            .map_err(|e| protocol_error(format!("invalid ACP args: {e}")))
    }

    async fn connect_impl(
        &self,
        options: &RunOptions,
    ) -> Result<Arc<dyn AgentAdapter>, AgentError> {
        let args = self.resolved_args(options)?;
        let cwd = if options.cwd.is_dir() {
            options.cwd.clone()
        } else {
            std::env::temp_dir()
        };
        let mut cmd = tokio::process::Command::new(&self.executable);
        cmd.args(&args)
            .current_dir(&cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let mut allow: Vec<String> = self
            .manifest
            .env
            .as_ref()
            .map(|env| env.allow.clone())
            .unwrap_or_default();
        if let Some(acp) = &self.manifest.acp {
            if let Some(env) = &acp.env {
                allow.extend(env.iter().cloned());
            }
        }
        super::process::sanitize_child_env(&mut cmd, &allow, false);
        // 递归深度给子进程读取。
        cmd.env(
            "MUXLAYER_AGENT_DEPTH",
            options.depth.saturating_add(1).to_string(),
        );
        cmd.env("MUXLAYER_AGENT_TASK_ID", &options.task_id);
        let mut child = super::process::spawn(&mut cmd).map_err(|e| {
            adapter_error(format!(
                "could not launch ACP agent `{}`: {e}",
                self.manifest.id
            ))
        })?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| protocol_error("missing ACP stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| protocol_error("missing ACP stdout"))?;
        // macOS process owner 将子进程 stderr 固定到 /dev/null（不泄露诊断/凭据），
        // 因此 stderr 可能不可用；可用时单独采集、截断、脱敏。
        let stderr = child.stderr.take();
        let (sender, events) = mpsc::unbounded_channel();
        let pending: Arc<Mutex<HashMap<u64, oneshot::Sender<Result<Value, AgentError>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let stdin_shared: Arc<AsyncMutex<Option<ChildStdin>>> =
            Arc::new(AsyncMutex::new(Some(stdin)));
        let stderr_tail = Arc::new(Mutex::new(StderrTail { bytes: Vec::new() }));
        let stderr_task = stderr.map(|mut stderr| {
            let tail = stderr_tail.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                loop {
                    match stderr.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => tail.lock().unwrap().push(&buf[..n]),
                    }
                }
            })
        });
        let reader = {
            let sender = sender.clone();
            let pending = pending.clone();
            let writer = stdin_shared.clone();
            tokio::spawn(async move {
                let mut stdout = stdout;
                let mut framer = LineFramer::new();
                let mut chunk = [0u8; 8192];
                let mut eof = false;
                loop {
                    let n = match stdout.read(&mut chunk).await {
                        Ok(0) => {
                            eof = true;
                            0
                        }
                        Ok(n) => n,
                        Err(_) => {
                            eof = true;
                            0
                        }
                    };
                    for line in framer.feed(&chunk[..n]) {
                        match line {
                            Err(()) => {
                                let _ = sender.send(json!({"method": "_protocol_error", "params": {"reason": "ACP line exceeded size limit"}}));
                            }
                            Ok(bytes) => {
                                if bytes.iter().all(|b| b.is_ascii_whitespace()) {
                                    continue;
                                }
                                match serde_json::from_slice::<Value>(&bytes) {
                                    Ok(message) => {
                                        if let Some(id) = message.get("id") {
                                            if let Some(method) =
                                                message.get("method").and_then(Value::as_str)
                                            {
                                                // Agent 发起的客户端请求：只读模式下受控响应。
                                                let response = if method
                                                    == "session/request_permission"
                                                {
                                                    let _ = sender.send(json!({
                                                        "method": "_permission_denied",
                                                        "params": {
                                                            "sessionId": message["params"]["sessionId"],
                                                            "toolCall": message["params"]["toolCall"],
                                                        }
                                                    }));
                                                    json!({"jsonrpc": "2.0", "id": id, "result": {"outcome": {"outcome": "cancelled"}}})
                                                } else if method.starts_with("fs/")
                                                    || method.starts_with("terminal/")
                                                    || method == "elicitation/create"
                                                {
                                                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("Client does not support `{method}` (read-only mode)")}})
                                                } else {
                                                    json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32601, "message": format!("Method not supported by client: {method}")}})
                                                };
                                                let mut guard = writer.lock().await;
                                                if let Some(stdin) = guard.as_mut() {
                                                    let mut encoded = response.to_string();
                                                    encoded.push('\n');
                                                    if stdin
                                                        .write_all(encoded.as_bytes())
                                                        .await
                                                        .is_err()
                                                        || stdin.flush().await.is_err()
                                                    {
                                                        drop(guard);
                                                        break;
                                                    }
                                                }
                                            } else if let Some(waiter) = pending
                                                .lock()
                                                .unwrap()
                                                .remove(&id.as_u64().unwrap_or(u64::MAX))
                                            {
                                                let result =
                                                    if let Some(error) = message.get("error") {
                                                        let text = error["message"]
                                                            .as_str()
                                                            .unwrap_or("ACP request failed")
                                                            .to_string();
                                                        Err(map_acp_error(&text))
                                                    } else {
                                                        Ok(message["result"].clone())
                                                    };
                                                let _ = waiter.send(result);
                                            }
                                        } else if let Some(method) =
                                            message.get("method").and_then(Value::as_str)
                                        {
                                            if method == "session/update" {
                                                let _ = sender.send(message);
                                            } else {
                                                let _ = sender.send(json!({
                                                    "method": "_notification",
                                                    "params": {"method": method, "params": message["params"]}
                                                }));
                                            }
                                        }
                                    }
                                    Err(_) => {
                                        let _ = sender
                                            .send(json!({"method": "_protocol_error", "params": {"reason": "ACP emitted malformed JSON"}}));
                                    }
                                }
                            }
                        }
                    }
                    if eof {
                        break;
                    }
                }
                framer.flush_partial();
                for (_, waiter) in pending.lock().unwrap().drain() {
                    let _ = waiter.send(Err(AgentError::new(
                        ErrorCode::ProcessExited,
                        "ACP agent closed its output",
                    )));
                }
                let _ = sender.send(json!({"method": "_exit"}));
            })
        };
        let adapter = Arc::new(AcpAdapter {
            child: AsyncMutex::new(Some(child)),
            stdin: stdin_shared,
            pending,
            events: AsyncMutex::new(events),
            sender,
            next_id: AtomicU64::new(1),
            reader: Mutex::new(Some(reader)),
            stderr_task: Mutex::new(stderr_task),
            stderr_tail,
            session_id: Mutex::new(None),
            cwd: Mutex::new(Some(cwd)),
            turn: Mutex::new(None),
            turn_text: Mutex::new(String::new()),
            replaying: Mutex::new(false),
            interrupt_requested: Mutex::new(None),
            negotiated: Mutex::new(NegotiatedCaps::default()),
            caps_sink: self.caps_sink.clone(),
            identity: Mutex::new(None),
            prompt_limit: self.manifest.limits.prompt_bytes(),
            output_limit: self.manifest.limits.output_bytes(),
        });
        let init = adapter
            .rpc_with_timeout(
                "initialize",
                json!({
                    "protocolVersion": 1,
                    "clientCapabilities": {
                        "fs": {"readTextFile": false, "writeTextFile": false},
                        "terminal": false
                    },
                    "clientInfo": {
                        "name": "muxlayer-agent-gateway",
                        "version": env!("CARGO_PKG_VERSION")
                    }
                }),
                CONTROL_RPC_TIMEOUT,
            )
            .await;
        let init = match init {
            Ok(init) => init,
            Err(error) => {
                let _ = adapter.shutdown().await;
                return Err(error);
            }
        };
        let version = init["protocolVersion"].as_u64().unwrap_or(0) as u32;
        if version != 1 {
            let _ = adapter.shutdown().await;
            return Err(AgentError::new(
                ErrorCode::UnsupportedProtocol,
                format!(
                    "ACP agent `{}` negotiated protocol version {version}; only version 1 is supported",
                    self.manifest.id
                ),
            ));
        }
        // ACP v1 `sessionCapabilities.resume` (an object) means session/resume,
        // not session/load. R0 only resumes through the negotiated `loadSession`
        // capability and `session/load`; never claim resume from another flag.
        let load_session = init["agentCapabilities"]["loadSession"]
            .as_bool()
            .unwrap_or(false);
        let negotiated = NegotiatedCaps {
            protocol_version: Some(version),
            load_session,
            agent_name: init["agentInfo"]["name"].as_str().map(str::to_string),
            agent_version: init["agentInfo"]["version"].as_str().map(str::to_string),
            auth_required: false,
        };
        *adapter.negotiated.lock().unwrap() = negotiated.clone();
        if let Some(sink) = &adapter.caps_sink {
            sink(negotiated);
        }
        Ok(adapter as Arc<dyn AgentAdapter>)
    }
}

impl AdapterFactory for AcpFactory {
    fn descriptor(&self) -> AgentDescriptor {
        self.descriptor.clone()
    }

    fn connect(&self) -> BoxFuture<'_, Result<Arc<dyn AgentAdapter>, AgentError>> {
        Box::pin(async move {
            let options = RunOptions {
                agent_id: self.manifest.id.clone(),
                cwd: std::env::temp_dir(),
                session_dir: std::env::temp_dir().join("muxlayer-acp"),
                ..RunOptions::default()
            };
            self.connect_impl(&options).await
        })
    }

    fn connect_with(
        &self,
        options: &RunOptions,
    ) -> BoxFuture<'_, Result<Arc<dyn AgentAdapter>, AgentError>> {
        let options = options.clone();
        Box::pin(async move { self.connect_impl(&options).await })
    }
}

impl AgentAdapter for AcpAdapter {
    fn start_thread<'a>(&'a self, cwd: &'a Path) -> BoxFuture<'a, Result<String, AgentError>> {
        Box::pin(async move {
            let cwd = std::fs::canonicalize(cwd).map_err(|e| {
                AgentError::new(ErrorCode::InvalidRequest, format!("invalid cwd: {e}"))
            })?;
            if !cwd.is_dir() {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    "cwd must be a directory",
                ));
            }
            let response = self
                .rpc_with_timeout(
                    "session/new",
                    json!({"cwd": cwd.to_string_lossy(), "mcpServers": []}),
                    CONTROL_RPC_TIMEOUT,
                )
                .await?;
            let session_id = response["sessionId"]
                .as_str()
                .ok_or_else(|| protocol_error("ACP session/new returned no sessionId"))?
                .to_string();
            *self.session_id.lock().unwrap() = Some(session_id.clone());
            *self.cwd.lock().unwrap() = Some(cwd);
            if let Some(model) = response["models"]["currentModelId"].as_str() {
                *self.identity.lock().unwrap() = Some(IdentityReport {
                    model: Some(model.to_string()),
                    provider: None,
                    reasoning_effort: None,
                    source: "acp.session/new".into(),
                });
            }
            Ok(session_id)
        })
    }

    fn resume_thread<'a>(
        &'a self,
        thread_id: &'a str,
        cwd: &'a Path,
    ) -> BoxFuture<'a, Result<(), AgentError>> {
        Box::pin(async move {
            let negotiated = self.negotiated_snapshot();
            if !negotiated.load_session {
                return Err(AgentError::new(
                    ErrorCode::UnsupportedCapability,
                    "ACP agent did not negotiate session/load; cannot resume this session",
                ));
            }
            let cwd = std::fs::canonicalize(cwd).map_err(|e| {
                AgentError::new(ErrorCode::InvalidRequest, format!("invalid cwd: {e}"))
            })?;
            if !cwd.is_dir() {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    "cwd must be a directory",
                ));
            }
            // 重放历史标记：load 期间 agent 推送的历史 update 不计入本轮回答。
            let _ = self.sender.send(json!({"method": "_replay_start"}));
            let result = self
                .rpc_with_timeout(
                    "session/load",
                    json!({"sessionId": thread_id, "cwd": cwd.to_string_lossy(), "mcpServers": []}),
                    CONTROL_RPC_TIMEOUT,
                )
                .await;
            let _ = self.sender.send(json!({"method": "_replay_end"}));
            result?;
            *self.session_id.lock().unwrap() = Some(thread_id.to_string());
            *self.cwd.lock().unwrap() = Some(cwd);
            Ok(())
        })
    }

    fn start_turn<'a>(
        &'a self,
        thread_id: &'a str,
        prompt: &'a str,
    ) -> BoxFuture<'a, Result<String, AgentError>> {
        Box::pin(async move {
            if prompt.len() > self.prompt_limit {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    format!("prompt exceeds {} bytes", self.prompt_limit),
                ));
            }
            let session_id = self
                .session_id
                .lock()
                .unwrap()
                .clone()
                .ok_or_else(|| protocol_error("ACP session is not initialized"))?;
            if session_id != thread_id {
                return Err(AgentError::new(
                    ErrorCode::SessionMismatch,
                    "turn does not belong to the current ACP session",
                ));
            }
            let turn_id = uuid::Uuid::new_v4().to_string();
            *self.turn.lock().unwrap() = Some(turn_id.clone());
            *self.turn_text.lock().unwrap() = String::new();
            let waiter = self
                .send_request(
                    "session/prompt",
                    json!({
                        "sessionId": session_id,
                        "prompt": [{"type": "text", "text": prompt}]
                    }),
                )
                .await;
            let sender = self.sender.clone();
            let turn_for_task = turn_id.clone();
            tokio::spawn(async move {
                let message = match waiter.await {
                    Ok(Ok(value)) => {
                        json!({"method": "_turn_done", "params": {"turn": turn_for_task, "ok": true, "value": value}})
                    }
                    Ok(Err(error)) => {
                        json!({"method": "_turn_done", "params": {"turn": turn_for_task, "ok": false, "error": error}})
                    }
                    Err(_) => {
                        json!({"method": "_turn_done", "params": {"turn": turn_for_task, "ok": false, "error": {"code": "process_exited", "message": "ACP request channel closed"}}})
                    }
                };
                let _ = sender.send(message);
            });
            Ok(turn_id)
        })
    }

    fn next_event(&self) -> BoxFuture<'_, Result<AdapterEvent, AgentError>> {
        Box::pin(async move {
            loop {
                let message = self.events.lock().await.recv().await.ok_or_else(|| {
                    AgentError::new(ErrorCode::ProcessExited, "ACP event stream closed")
                })?;
                let method = message["method"].as_str().unwrap_or("");
                match method {
                    "_replay_start" => {
                        *self.replaying.lock().unwrap() = true;
                        continue;
                    }
                    "_replay_end" => {
                        *self.replaying.lock().unwrap() = false;
                        continue;
                    }
                    "_protocol_error" => {
                        let reason = message["params"]["reason"]
                            .as_str()
                            .unwrap_or("ACP protocol error");
                        return Err(protocol_error(reason));
                    }
                    "_exit" => {
                        let interrupted = self.interrupt_requested.lock().unwrap().is_some();
                        let current_turn = self.turn.lock().unwrap().clone();
                        if interrupted {
                            if let Some(turn_id) = current_turn {
                                let thread_id =
                                    self.session_id.lock().unwrap().clone().unwrap_or_default();
                                self.interrupt_requested.lock().unwrap().take();
                                *self.turn.lock().unwrap() = None;
                                return Ok(AdapterEvent::TurnFinished {
                                    thread_id,
                                    turn_id,
                                    outcome: TurnOutcome::Interrupted,
                                    final_answer: None,
                                    error: Some(adapter_error("ACP agent exited after cancel")),
                                });
                            }
                        }
                        let tail = self.stderr_tail.lock().unwrap().text();
                        let text = if tail.is_empty() {
                            "ACP agent process exited".to_string()
                        } else {
                            format!(
                                "ACP agent process exited: {}",
                                tail.chars().take(300).collect::<String>()
                            )
                        };
                        return Ok(AdapterEvent::ProcessExited { message: text });
                    }
                    "_permission_denied" => {
                        let tool = message["params"]["toolCall"]["title"]
                            .as_str()
                            .or_else(|| message["params"]["toolCall"]["kind"].as_str())
                            .unwrap_or("tool call");
                        return Ok(AdapterEvent::Progress {
                            thread_id: self.session_id.lock().unwrap().clone().unwrap_or_default(),
                            turn_id: self.turn.lock().unwrap().clone().unwrap_or_default(),
                            kind: "permission_request".into(),
                            message: format!(
                                "Denied permission request from ACP agent for `{tool}` (read-only mode)"
                            ),
                        });
                    }
                    "_notification" => {
                        let inner = message["params"]["method"]
                            .as_str()
                            .unwrap_or("notification");
                        return Ok(AdapterEvent::Progress {
                            thread_id: self.session_id.lock().unwrap().clone().unwrap_or_default(),
                            turn_id: self.turn.lock().unwrap().clone().unwrap_or_default(),
                            kind: inner.to_string(),
                            message: message["params"]["params"].to_string(),
                        });
                    }
                    "_turn_done" => {
                        let turn_id = message["params"]["turn"].as_str().unwrap_or("").to_string();
                        if self.turn.lock().unwrap().as_deref() != Some(turn_id.as_str()) {
                            continue;
                        }
                        let thread_id = self.session_id.lock().unwrap().clone().unwrap_or_default();
                        if message["params"]["ok"] != json!(true) {
                            let error = &message["params"]["error"];
                            let text = error["message"]
                                .as_str()
                                .unwrap_or("ACP session/prompt failed");
                            *self.turn.lock().unwrap() = None;
                            self.interrupt_requested.lock().unwrap().take();
                            return Ok(AdapterEvent::TurnFinished {
                                thread_id,
                                turn_id,
                                outcome: TurnOutcome::Failed,
                                final_answer: None,
                                error: Some(map_acp_error(text)),
                            });
                        }
                        let value = &message["params"]["value"];
                        let stop_reason = value["stopReason"].as_str().unwrap_or("unknown");
                        let outcome = turn_outcome(stop_reason);
                        let text = std::mem::take(&mut *self.turn_text.lock().unwrap());
                        let answer = if text.trim().is_empty() {
                            None
                        } else {
                            Some(text)
                        };
                        let error = if outcome == TurnOutcome::Failed {
                            Some(adapter_error(format!(
                                "ACP agent refused the prompt ({stop_reason})"
                            )))
                        } else {
                            None
                        };
                        self.interrupt_requested.lock().unwrap().take();
                        *self.turn.lock().unwrap() = None;
                        return Ok(AdapterEvent::TurnFinished {
                            thread_id,
                            turn_id,
                            outcome,
                            final_answer: answer,
                            error,
                        });
                    }
                    "session/update" => {
                        if *self.replaying.lock().unwrap() {
                            continue;
                        }
                        let session_id = message["params"]["sessionId"].as_str().unwrap_or("");
                        let current = self.session_id.lock().unwrap().clone().unwrap_or_default();
                        if session_id != current {
                            continue;
                        }
                        let turn_id = self.turn.lock().unwrap().clone().unwrap_or_default();
                        let update = &message["params"]["update"];
                        let kind = update["sessionUpdate"].as_str().unwrap_or("session_update");
                        match kind {
                            "agent_message_chunk" => {
                                let text = update["content"]["text"]
                                    .as_str()
                                    .or_else(|| update["content"]["content"]["text"].as_str())
                                    .unwrap_or("");
                                if text.is_empty() {
                                    continue;
                                }
                                {
                                    let mut buf = self.turn_text.lock().unwrap();
                                    if buf.len().saturating_add(text.len()) > self.output_limit {
                                        *self.turn.lock().unwrap() = None;
                                        *buf = String::new();
                                        return Err(AgentError::new(
                                            ErrorCode::OutputInvalid,
                                            format!(
                                                "ACP agent output exceeded the {} byte limit",
                                                self.output_limit
                                            ),
                                        ));
                                    }
                                    buf.push_str(text);
                                }
                                return Ok(AdapterEvent::Progress {
                                    thread_id: session_id.to_string(),
                                    turn_id,
                                    kind: "message.delta".into(),
                                    message: text.to_string(),
                                });
                            }
                            "agent_thought_chunk" => {
                                let text = update["content"]["text"].as_str().unwrap_or("");
                                return Ok(AdapterEvent::Progress {
                                    thread_id: session_id.to_string(),
                                    turn_id,
                                    kind: "agent.thought".into(),
                                    message: text.to_string(),
                                });
                            }
                            _ => {
                                return Ok(AdapterEvent::Progress {
                                    thread_id: session_id.to_string(),
                                    turn_id,
                                    kind: kind.to_string(),
                                    message: serde_json::to_string(update).unwrap_or_default(),
                                });
                            }
                        }
                    }
                    _ => continue,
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
            if self.session_id.lock().unwrap().as_deref() != Some(thread_id) {
                return Err(AgentError::new(
                    ErrorCode::SessionMismatch,
                    "interrupt does not belong to the current ACP session",
                ));
            }
            if self.turn.lock().unwrap().as_deref() != Some(turn_id) {
                // 已完成/已取消的 turn 是幂等 no-op。
                return Ok(());
            }
            *self.interrupt_requested.lock().unwrap() = Some(turn_id.to_string());
            self.notify("session/cancel", json!({"sessionId": thread_id}))
                .await
        })
    }

    fn shutdown(&self) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async move {
            if let Some(turn) = self.turn.lock().unwrap().clone() {
                *self.interrupt_requested.lock().unwrap() = Some(turn);
            }
            if let Some(mut stdin) = self.stdin.lock().await.take() {
                let _ = stdin.shutdown().await;
            }
            {
                let mut child = self.child.lock().await;
                if let Some(owned) = child.as_mut() {
                    let _ = owned.start_kill();
                    match tokio::time::timeout(SHUTDOWN_WAIT, owned.wait()).await {
                        Ok(Ok(_)) => {}
                        Ok(Err(error)) => {
                            return Err(protocol_error(format!(
                                "ACP process cleanup failed: {error}"
                            )));
                        }
                        Err(_) => {
                            return Err(protocol_error("ACP agent did not exit after termination"));
                        }
                    }
                    child.take();
                }
            }
            if let Some(reader) = self.reader.lock().unwrap().take() {
                reader.abort();
            }
            if let Some(task) = self.stderr_task.lock().unwrap().take() {
                task.abort();
            }
            for (_, waiter) in self.pending.lock().unwrap().drain() {
                let _ = waiter.send(Err(AgentError::new(
                    ErrorCode::Closed,
                    "ACP adapter shut down",
                )));
            }
            Ok(())
        })
    }

    fn reported_identity(&self) -> BoxFuture<'_, Option<IdentityReport>> {
        Box::pin(async move { self.identity.lock().unwrap().clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn framer_handles_split_coalesced_and_crlf_lines() {
        let mut framer = LineFramer::new();
        let mut out = Vec::new();
        out.extend(framer.feed(b"{\"a\":1}\n{\"b\""));
        out.extend(framer.feed(b":2}\r\n"));
        let lines: Vec<String> = out
            .into_iter()
            .map(|line| String::from_utf8(line.unwrap()).unwrap())
            .collect();
        assert_eq!(lines, vec!["{\"a\":1}", "{\"b\":2}"]);
        // Unicode line separators inside JSON strings are not line breaks.
        let mut again = LineFramer::new();
        let lines = again.feed("{\"t\":\"a\u{2028}b\"}\n".as_bytes());
        assert_eq!(lines.len(), 1);
        assert!(String::from_utf8(lines[0].clone().unwrap())
            .unwrap()
            .contains('\u{2028}'));
    }

    #[test]
    fn framer_rejects_oversized_line_without_unbounded_buffer() {
        let mut framer = LineFramer::new();
        let chunk = vec![b'x'; 1024 * 1024];
        let mut overflow_seen = false;
        for _ in 0..20 {
            for line in framer.feed(&chunk) {
                if line.is_err() {
                    overflow_seen = true;
                }
            }
            assert!(framer.buffer.len() <= MAX_LINE_BYTES);
        }
        // 补一个换行让超长行被丢弃。
        let lines = framer.feed(b"\n");
        assert!(lines.iter().any(|l| l.is_err()));
        assert!(overflow_seen || framer.buffer.is_empty());
    }

    #[test]
    fn error_mapping_is_specific() {
        assert_eq!(
            map_acp_error("Authentication required").code,
            ErrorCode::AuthRequired
        );
        assert_eq!(
            map_acp_error("session not found").code,
            ErrorCode::SessionNotFound
        );
        assert_eq!(
            map_acp_error("model gpt-x not found").code,
            ErrorCode::ModelUnavailable
        );
        assert_eq!(
            map_acp_error("HTTP 429 rate limit").code,
            ErrorCode::RateLimited
        );
        assert_eq!(map_acp_error("boom").code, ErrorCode::Protocol);
    }

    #[test]
    fn stop_reasons_map_to_turn_outcomes() {
        assert_eq!(turn_outcome("end_turn"), TurnOutcome::Completed);
        assert_eq!(turn_outcome("cancelled"), TurnOutcome::Interrupted);
        assert_eq!(turn_outcome("refusal"), TurnOutcome::Failed);
        assert_eq!(turn_outcome("weird"), TurnOutcome::Unknown);
    }
}
