//! Pi Coding Agent 原生 RPC Adapter（`pi --mode rpc`，JSONL stdin/stdout）。
//!
//! 只读边界（由 Pi 自身 CLI 参数强制，不是提示词约束）：
//! - `--tools read,ls,grep,find`：只保留只读内置工具，bash/edit/write 不存在；
//! - `--no-extensions --no-mcp --no-skills --no-prompt-templates --no-context-files`：
//!   不加载用户/项目扩展、MCP、Skill 与上下文文件；
//! - `--no-approve`：忽略项目本地文件。
//!
//! 复用 Pi 自己的认证 / Provider / 模型配置：默认不传 `--provider/--model`，
//! 由 Pi 的原生配置（settings.json / models.json / auth.json）决定。显式指定时
//! 通过命令行传入并在 `get_state` 中校验真实生效值，不静默替换。
//!
//! 会话：每次连接使用隔离的 `--session-dir`（不写用户目录），首次由 Pi 生成
//! 原生 sessionId；续跑用 `--session-id <thread>`。若 Pi 无法加载原会话
//! （返回新的空会话 / 不存在），明确返回 `session_not_found`，绝不静默新建冒充续跑。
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

const MAX_LINE_BYTES: usize = 16 * 1024 * 1024;
const RPC_TIMEOUT: Duration = Duration::from_secs(20);
const SHUTDOWN_WAIT: Duration = Duration::from_secs(5);
const STDERR_TAIL_BYTES: usize = 4096;
const PI_MAX_OUTPUT_BYTES: usize = 16 * 1024 * 1024;
const READ_ONLY_TOOLS: &str = "read,ls,grep,find";
const WORKSPACE_WRITE_TOOLS: &str = "read,ls,grep,find,bash,edit,write";
const THINKING_LEVELS: [&str; 7] = ["off", "minimal", "low", "medium", "high", "xhigh", "max"];
const PROGRESS_CHARS: usize = 4000;

fn adapter_error(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::Adapter, message)
}
fn protocol_error(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::Protocol, message)
}

fn map_pi_error(message: &str) -> AgentError {
    let lower = message.to_ascii_lowercase();
    let code = if lower.contains("429") || lower.contains("rate limit") || lower.contains("quota") {
        ErrorCode::RateLimited
    } else if lower.contains("auth") || lower.contains("api key") || lower.contains("credential") {
        ErrorCode::AuthRequired
    } else if lower.contains("model")
        && (lower.contains("not found")
            || lower.contains("unknown")
            || lower.contains("unavailable"))
    {
        ErrorCode::ModelUnavailable
    } else {
        ErrorCode::Adapter
    };
    AgentError::new(code, crate::security::redaction::redact_text(message))
}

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
    fn feed(&mut self, chunk: &[u8]) -> Vec<Result<Vec<u8>, ()>> {
        let mut lines = Vec::new();
        for &b in chunk {
            if b == b'\n' {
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
            self.buffer.push(b);
        }
        lines
    }
}

#[derive(Default)]
struct PiTurnState {
    text: String,
    final_text: Option<String>,
    last_error: Option<AgentError>,
    aborted: bool,
    output_overflow: bool,
    usage: Option<Value>,
}

struct PiRpcAdapter {
    child: AsyncMutex<Option<super::process::OwnedChild>>,
    stdin: Arc<AsyncMutex<Option<ChildStdin>>>,
    pending: Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, AgentError>>>>>,
    events: AsyncMutex<mpsc::UnboundedReceiver<Value>>,
    next_id: AtomicU64,
    reader: Mutex<Option<tokio::task::JoinHandle<()>>>,
    stderr_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    stderr_tail: Arc<Mutex<Vec<u8>>>,
    session_id: Mutex<String>,
    session_file: Mutex<Option<String>>,
    cwd: Mutex<Option<PathBuf>>,
    turn: Mutex<Option<String>>,
    state: Mutex<PiTurnState>,
    interrupt_requested: Mutex<Option<String>>,
    identity: Mutex<Option<IdentityReport>>,
}

impl Drop for PiRpcAdapter {
    fn drop(&mut self) {
        if let Ok(mut reader) = self.reader.try_lock() {
            if let Some(task) = reader.take() {
                task.abort();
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

pub struct PiRpcFactory {
    executable: PathBuf,
    descriptor: AgentDescriptor,
}

impl PiRpcFactory {
    pub fn new_at(executable: PathBuf, descriptor: AgentDescriptor) -> Self {
        Self {
            executable,
            descriptor,
        }
    }

    async fn connect_impl(
        &self,
        options: &RunOptions,
    ) -> Result<Arc<dyn AgentAdapter>, AgentError> {
        let resume = options.thread_id.clone();
        if options.provider.is_some() && options.model.is_none() {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "Pi requires a model when a provider is specified; pass both provider and model, or omit both so Pi resolves its native default",
            ));
        }
        if let Some(level) = &options.reasoning_effort {
            if !THINKING_LEVELS.contains(&level.as_str()) {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    format!(
                        "unsupported Pi thinking level `{level}` (expected one of {THINKING_LEVELS:?})"
                    ),
                ));
            }
        }
        let session_dir = options.session_dir.clone();
        std::fs::create_dir_all(&session_dir)
            .map_err(|e| adapter_error(format!("cannot create Pi session dir: {e}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&session_dir, std::fs::Permissions::from_mode(0o700));
        }
        let cwd = std::fs::canonicalize(&options.cwd)
            .map_err(|e| AgentError::new(ErrorCode::InvalidRequest, format!("invalid cwd: {e}")))?;
        let workspace_write = options.permission == PermissionMode::WorkspaceWrite;
        if workspace_write && !super::workspace::sandbox_supported() {
            return Err(AgentError::new(
                ErrorCode::UnsupportedPermission,
                "Pi workspace_write requires the OS write sandbox, which is unavailable on this platform",
            ));
        }
        let mut args: Vec<String> = vec![
            "--mode".into(),
            "rpc".into(),
            "--session-dir".into(),
            session_dir.to_string_lossy().to_string(),
            "--tools".into(),
            if workspace_write {
                WORKSPACE_WRITE_TOOLS.into()
            } else {
                READ_ONLY_TOOLS.into()
            },
            "--no-extensions".into(),
            "--no-mcp".into(),
            "--no-skills".into(),
            "--no-prompt-templates".into(),
            "--no-context-files".into(),
            "--no-approve".into(),
        ];
        if let Some(thread) = &resume {
            args.push("--session-id".into());
            args.push(thread.clone());
        }
        if let Some(provider) = &options.provider {
            args.push("--provider".into());
            args.push(provider.clone());
        }
        if let Some(model) = &options.model {
            args.push("--model".into());
            args.push(model.clone());
        }
        if let Some(level) = &options.reasoning_effort {
            args.push("--thinking".into());
            args.push(level.clone());
        }
        let sandbox_profile = if workspace_write {
            let mut roots = vec![cwd.clone(), session_dir.clone()];
            roots.extend(super::workspace::default_agent_state_roots("pi"));
            Some(super::workspace::write_macos_sandbox_profile(
                &session_dir,
                &roots,
            )?)
        } else {
            None
        };
        let mut cmd = if let Some(profile) = &sandbox_profile {
            let mut cmd = tokio::process::Command::new("/usr/bin/sandbox-exec");
            cmd.args(super::workspace::sandbox_prefix(profile));
            cmd.arg(&self.executable);
            cmd
        } else {
            tokio::process::Command::new(&self.executable)
        };
        cmd.args(&args)
            .current_dir(&cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        // Pi 认证沿用用户配置（HOME 下 auth.json/models.json）；只透传 Pi/Provider 相关环境变量。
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
        let mut child = super::process::spawn(&mut cmd)
            .map_err(|e| adapter_error(format!("could not launch Pi: {e}")))?;
        let stdin = child
            .stdin
            .take()
            .ok_or_else(|| protocol_error("missing Pi stdin"))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| protocol_error("missing Pi stdout"))?;
        // macOS process owner 将子进程 stderr 固定到 /dev/null；可用时采集截断脱敏。
        let stderr = child.stderr.take();
        let (sender, events) = mpsc::unbounded_channel();
        let pending: Arc<Mutex<HashMap<String, oneshot::Sender<Result<Value, AgentError>>>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let stdin_shared: Arc<AsyncMutex<Option<ChildStdin>>> =
            Arc::new(AsyncMutex::new(Some(stdin)));
        let stderr_tail = Arc::new(Mutex::new(Vec::new()));
        let stderr_task = stderr.map(|mut stderr| {
            let tail = stderr_tail.clone();
            tokio::spawn(async move {
                let mut buf = [0u8; 2048];
                loop {
                    match stderr.read(&mut buf).await {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let mut tail = tail.lock().unwrap();
                            tail.extend_from_slice(&buf[..n]);
                            if tail.len() > STDERR_TAIL_BYTES {
                                let excess = tail.len() - STDERR_TAIL_BYTES;
                                tail.drain(..excess);
                            }
                        }
                    }
                }
            })
        });
        let reader = {
            let sender = sender.clone();
            let pending = pending.clone();
            tokio::spawn(async move {
                let mut stdout = stdout;
                let mut framer = LineFramer::new();
                let mut chunk = [0u8; 8192];
                let mut eof = false;
                loop {
                    let n = match stdout.read(&mut chunk).await {
                        Ok(0) | Err(_) => {
                            eof = true;
                            0
                        }
                        Ok(n) => n,
                    };
                    for line in framer.feed(&chunk[..n]) {
                        match line {
                            Err(()) => {
                                let _ = sender.send(json!({"type": "_protocol_error", "reason": "Pi line exceeded size limit"}));
                            }
                            Ok(bytes) => {
                                if bytes.iter().all(|b| b.is_ascii_whitespace()) {
                                    continue;
                                }
                                match serde_json::from_slice::<Value>(&bytes) {
                                    Ok(message) => {
                                        if message["type"] == "response" {
                                            let id =
                                                message["id"].as_str().unwrap_or("").to_string();
                                            if let Some(waiter) =
                                                pending.lock().unwrap().remove(&id)
                                            {
                                                let result = if message["success"] == json!(true) {
                                                    Ok(message["data"].clone())
                                                } else {
                                                    Err(map_pi_error(
                                                        message["error"]
                                                            .as_str()
                                                            .unwrap_or("Pi command failed"),
                                                    ))
                                                };
                                                let _ = waiter.send(result);
                                            }
                                        } else if sender.send(message).is_err() {
                                            break;
                                        }
                                    }
                                    Err(_) => {
                                        let _ = sender.send(json!({"type": "_protocol_error", "reason": "Pi emitted malformed JSON"}));
                                    }
                                }
                            }
                        }
                    }
                    if eof {
                        break;
                    }
                }
                for (_, waiter) in pending.lock().unwrap().drain() {
                    let _ = waiter.send(Err(AgentError::new(
                        ErrorCode::ProcessExited,
                        "Pi closed its output",
                    )));
                }
                let _ = sender.send(json!({"type": "_exit"}));
            })
        };

        // 探测真实初始状态（模型/Provider/sessionId）。
        let adapter_placeholder = Arc::new(PiRpcAdapter {
            child: AsyncMutex::new(Some(child)),
            stdin: stdin_shared,
            pending,
            events: AsyncMutex::new(events),
            next_id: AtomicU64::new(1),
            reader: Mutex::new(Some(reader)),
            stderr_task: Mutex::new(stderr_task),
            stderr_tail,
            session_id: Mutex::new(String::new()),
            session_file: Mutex::new(None),
            cwd: Mutex::new(Some(cwd)),
            turn: Mutex::new(None),
            state: Mutex::new(PiTurnState::default()),
            interrupt_requested: Mutex::new(None),
            identity: Mutex::new(None),
        });
        let state = match adapter_placeholder.rpc("get_state", json!({})).await {
            Ok(state) => state,
            Err(error) => {
                let _ = adapter_placeholder.shutdown().await;
                return Err(error);
            }
        };
        let session_id = state["sessionId"].as_str().unwrap_or("").to_string();
        if session_id.is_empty() {
            let _ = adapter_placeholder.shutdown().await;
            return Err(protocol_error("Pi get_state returned no sessionId"));
        }
        let model = state["model"]["id"].as_str().map(str::to_string);
        let provider = state["model"]["provider"].as_str().map(str::to_string);
        let thinking = state["thinkingLevel"].as_str().map(str::to_string);
        let message_count = state["messageCount"].as_u64().unwrap_or(0);
        // 显式请求必须真实生效，不静默替换。
        if let Some(requested) = &options.model {
            let combined = format!(
                "{}/{}",
                provider.as_deref().unwrap_or(""),
                model.as_deref().unwrap_or("")
            );
            let matches = model.as_deref() == Some(requested.as_str()) || combined == *requested;
            if !matches {
                let _ = adapter_placeholder.shutdown().await;
                return Err(AgentError::new(
                    ErrorCode::ModelUnavailable,
                    format!(
                        "Pi did not apply the requested model `{requested}` (effective: {combined})"
                    ),
                ));
            }
        }
        if let Some(requested) = &options.provider {
            if provider.as_deref() != Some(requested.as_str()) {
                let _ = adapter_placeholder.shutdown().await;
                return Err(AgentError::new(
                    ErrorCode::ProviderUnavailable,
                    format!(
                        "Pi did not apply the requested provider `{requested}` (effective: {})",
                        provider.as_deref().unwrap_or("none")
                    ),
                ));
            }
        }
        if let Some(requested) = &options.reasoning_effort {
            if thinking.as_deref() != Some(requested.as_str()) {
                let _ = adapter_placeholder.shutdown().await;
                return Err(AgentError::new(
                    ErrorCode::UnsupportedCapability,
                    format!(
                        "Pi did not apply the requested thinking level `{requested}` (effective: {})",
                        thinking.as_deref().unwrap_or("none")
                    ),
                ));
            }
        }
        if let Some(requested_thread) = &resume {
            if session_id != *requested_thread {
                let _ = adapter_placeholder.shutdown().await;
                return Err(AgentError::new(
                    ErrorCode::SessionNotFound,
                    format!(
                        "Pi returned session {session_id} instead of the requested session {requested_thread}; refusing to start a fresh session"
                    ),
                ));
            }
            if message_count == 0 {
                let _ = adapter_placeholder.shutdown().await;
                return Err(AgentError::new(
                    ErrorCode::SessionNotFound,
                    format!(
                        "Pi could not load the persisted session {requested_thread} (messageCount=0); refusing to start a fresh session with the same id"
                    ),
                ));
            }
        }
        *adapter_placeholder.session_id.lock().unwrap() = session_id;
        *adapter_placeholder.session_file.lock().unwrap() =
            state["sessionFile"].as_str().map(str::to_string);
        adapter_placeholder.apply_identity(model, provider, thinking, "pi.get_state");
        Ok(adapter_placeholder as Arc<dyn AgentAdapter>)
    }
}

impl PiRpcAdapter {
    fn apply_identity(
        &self,
        model: Option<String>,
        provider: Option<String>,
        thinking: Option<String>,
        source: &str,
    ) {
        if model.is_some() || provider.is_some() || thinking.is_some() {
            *self.identity.lock().unwrap() = Some(IdentityReport {
                model,
                provider,
                reasoning_effort: thinking,
                source: source.into(),
            });
        }
    }

    async fn rpc(&self, command: &str, mut extra: Value) -> Result<Value, AgentError> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed).to_string();
        if let Some(map) = extra.as_object_mut() {
            map.insert("id".into(), id.clone().into());
            map.insert("type".into(), command.into());
        }
        let (tx, rx) = oneshot::channel();
        self.pending.lock().unwrap().insert(id.clone(), tx);
        let write = {
            let mut guard = self.stdin.lock().await;
            let Some(stdin) = guard.as_mut() else {
                return Err(AgentError::new(ErrorCode::Closed, "Pi stdin is closed"));
            };
            let mut encoded = extra.to_string();
            encoded.push('\n');
            stdin
                .write_all(encoded.as_bytes())
                .await
                .map(|_| ())
                .map_err(|e| {
                    AgentError::new(ErrorCode::ProcessExited, format!("Pi write failed: {e}"))
                })
        };
        if let Err(error) = write {
            self.pending.lock().unwrap().remove(&id);
            return Err(error);
        }
        match tokio::time::timeout(RPC_TIMEOUT, rx).await {
            Ok(Ok(result)) => {
                result.map_err(|e| AgentError::new(e.code, format!("Pi {command}: {}", e.message)))
            }
            Ok(Err(_)) => Err(protocol_error(format!(
                "Pi {command}: response channel closed"
            ))),
            Err(_) => {
                self.pending.lock().unwrap().remove(&id);
                Err(AgentError::timeout(format!("Pi {command} did not respond")))
            }
        }
    }
}

impl AdapterFactory for PiRpcFactory {
    fn descriptor(&self) -> AgentDescriptor {
        self.descriptor.clone()
    }
    fn connect(&self) -> BoxFuture<'_, Result<Arc<dyn AgentAdapter>, AgentError>> {
        Box::pin(async move {
            let options = RunOptions {
                agent_id: "pi".into(),
                cwd: std::env::current_dir().unwrap_or_else(|_| std::env::temp_dir()),
                session_dir: std::env::temp_dir().join("muxlayer-pi"),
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

impl AgentAdapter for PiRpcAdapter {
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
            *self.cwd.lock().unwrap() = Some(cwd);
            let session_id = self.session_id.lock().unwrap().clone();
            Ok(session_id)
        })
    }

    fn resume_thread<'a>(
        &'a self,
        thread_id: &'a str,
        cwd: &'a Path,
    ) -> BoxFuture<'a, Result<(), AgentError>> {
        Box::pin(async move {
            let current = self.session_id.lock().unwrap().clone();
            if current != thread_id || thread_id.is_empty() {
                return Err(AgentError::new(
                    ErrorCode::SessionNotFound,
                    "Pi did not load the requested session; refusing to start a fresh session",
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
            if self.session_id.lock().unwrap().as_str() != thread_id {
                return Err(AgentError::new(
                    ErrorCode::SessionMismatch,
                    "turn does not belong to the current Pi session",
                ));
            }
            if prompt.trim().is_empty() {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    "prompt must not be empty",
                ));
            }
            *self.state.lock().unwrap() = PiTurnState::default();
            let turn_id = uuid::Uuid::new_v4().to_string();
            *self.turn.lock().unwrap() = Some(turn_id.clone());
            self.rpc("prompt", json!({"message": prompt})).await?;
            Ok(turn_id)
        })
    }

    fn next_event(&self) -> BoxFuture<'_, Result<AdapterEvent, AgentError>> {
        Box::pin(async move {
            loop {
                let message = self.events.lock().await.recv().await.ok_or_else(|| {
                    AgentError::new(ErrorCode::ProcessExited, "Pi event stream closed")
                })?;
                let kind = message["type"].as_str().unwrap_or("");
                let thread_id = self.session_id.lock().unwrap().clone();
                let turn_id = self.turn.lock().unwrap().clone().unwrap_or_default();
                match kind {
                    "_protocol_error" => {
                        let reason = message["reason"].as_str().unwrap_or("Pi protocol error");
                        return Err(protocol_error(reason));
                    }
                    "_exit" => {
                        let interrupted = self.interrupt_requested.lock().unwrap().is_some();
                        if interrupted && self.turn.lock().unwrap().is_some() {
                            self.interrupt_requested.lock().unwrap().take();
                            *self.turn.lock().unwrap() = None;
                            return Ok(AdapterEvent::TurnFinished {
                                thread_id,
                                turn_id,
                                outcome: TurnOutcome::Interrupted,
                                final_answer: None,
                                error: Some(adapter_error("Pi exited after cancel")),
                            });
                        }
                        let tail = {
                            let raw = String::from_utf8_lossy(&self.stderr_tail.lock().unwrap())
                                .trim()
                                .to_string();
                            crate::security::redaction::redact_text(&raw)
                                .chars()
                                .take(300)
                                .collect::<String>()
                        };
                        let detail = if tail.is_empty() {
                            "Pi process exited".to_string()
                        } else {
                            format!("Pi process exited: {tail}")
                        };
                        return Ok(AdapterEvent::ProcessExited { message: detail });
                    }
                    "message_update" => {
                        let update = &message["assistantMessageEvent"];
                        let update_type = update["type"].as_str().unwrap_or("");
                        match update_type {
                            "text_delta" => {
                                let delta = update["delta"].as_str().unwrap_or("");
                                if delta.is_empty() {
                                    continue;
                                }
                                {
                                    let mut state = self.state.lock().unwrap();
                                    if state.text.len().saturating_add(delta.len())
                                        > PI_MAX_OUTPUT_BYTES
                                    {
                                        state.output_overflow = true;
                                        return Err(AgentError::new(
                                            ErrorCode::OutputInvalid,
                                            format!(
                                                "Pi output exceeded the {} byte limit",
                                                PI_MAX_OUTPUT_BYTES
                                            ),
                                        ));
                                    }
                                    state.text.push_str(delta);
                                }
                                return Ok(AdapterEvent::Progress {
                                    thread_id,
                                    turn_id,
                                    kind: "message.delta".into(),
                                    message: delta.to_string(),
                                });
                            }
                            "thinking_delta" => {
                                let delta = update["delta"].as_str().unwrap_or("");
                                if delta.is_empty() {
                                    continue;
                                }
                                return Ok(AdapterEvent::Progress {
                                    thread_id,
                                    turn_id,
                                    kind: "agent.thought".into(),
                                    message: delta.chars().take(PROGRESS_CHARS).collect(),
                                });
                            }
                            "toolcall_start" | "toolcall_delta" | "toolcall_end" => {
                                let name = update["toolName"]
                                    .as_str()
                                    .or_else(|| update["toolCall"]["name"].as_str())
                                    .unwrap_or("tool");
                                return Ok(AdapterEvent::Progress {
                                    thread_id,
                                    turn_id,
                                    kind: "tool_call".into(),
                                    message: format!("[tool {name}]"),
                                });
                            }
                            _ => continue,
                        }
                    }
                    "message_end" => {
                        let msg = &message["message"];
                        if msg["role"] == "assistant" {
                            let mut text = String::new();
                            if let Some(blocks) = msg["content"].as_array() {
                                for block in blocks {
                                    if block["type"] == "text" {
                                        text.push_str(block["text"].as_str().unwrap_or(""));
                                    }
                                }
                            }
                            if text.len() > PI_MAX_OUTPUT_BYTES {
                                self.state.lock().unwrap().output_overflow = true;
                                return Err(AgentError::new(
                                    ErrorCode::OutputInvalid,
                                    format!(
                                        "Pi output exceeded the {} byte limit",
                                        PI_MAX_OUTPUT_BYTES
                                    ),
                                ));
                            }
                            let stop_reason = msg["stopReason"].as_str().unwrap_or("");
                            let model = msg["responseModel"]
                                .as_str()
                                .or_else(|| msg["model"].as_str())
                                .map(str::to_string);
                            let provider = msg["provider"].as_str().map(str::to_string);
                            let thinking = msg["thinkingLevel"].as_str().map(str::to_string);
                            let error_message = msg["errorMessage"].as_str().map(str::to_string);
                            let mut state = self.state.lock().unwrap();
                            if !text.trim().is_empty() {
                                state.final_text = Some(text);
                            }
                            state.usage = (!msg["usage"].is_null()).then(|| msg["usage"].clone());
                            if stop_reason == "error" || stop_reason == "aborted" {
                                if stop_reason == "aborted" {
                                    state.aborted = true;
                                } else {
                                    state.last_error = Some(map_pi_error(
                                        error_message
                                            .as_deref()
                                            .unwrap_or("Pi model request failed"),
                                    ));
                                }
                            }
                            drop(state);
                            if model.is_some() || provider.is_some() || thinking.is_some() {
                                self.apply_identity(model, provider, thinking, "pi.message_end");
                            }
                        }
                    }
                    "tool_execution_start" => {
                        let name = message["toolName"].as_str().unwrap_or("tool");
                        let args = message["args"]
                            .as_object()
                            .and_then(|map| map.get("command").or_else(|| map.get("path")))
                            .and_then(|value| value.as_str())
                            .map(|value| {
                                format!(": {}", value.chars().take(220).collect::<String>())
                            })
                            .unwrap_or_default();
                        return Ok(AdapterEvent::Progress {
                            thread_id,
                            turn_id,
                            kind: "tool_call".into(),
                            message: format!("[tool {name}{args}]"),
                        });
                    }
                    "tool_execution_end" => {
                        let name = message["toolName"].as_str().unwrap_or("tool");
                        let failed = message["isError"] == json!(true);
                        return Ok(AdapterEvent::Progress {
                            thread_id,
                            turn_id,
                            kind: "tool_result".into(),
                            message: format!(
                                "[tool {name} {}]",
                                if failed { "failed" } else { "completed" }
                            ),
                        });
                    }
                    "agent_settled" => {
                        let aborted = message["aborted"] == json!(true);
                        let mut state = std::mem::take(&mut *self.state.lock().unwrap());
                        self.turn.lock().unwrap().take();
                        self.interrupt_requested.lock().unwrap().take();
                        if state.aborted || aborted {
                            return Ok(AdapterEvent::TurnFinished {
                                thread_id,
                                turn_id,
                                outcome: TurnOutcome::Interrupted,
                                final_answer: None,
                                error: Some(adapter_error("Pi turn was aborted")),
                            });
                        }
                        if let Some(error) = state.last_error.take() {
                            return Ok(AdapterEvent::TurnFinished {
                                thread_id,
                                turn_id,
                                outcome: TurnOutcome::Failed,
                                final_answer: None,
                                error: Some(error),
                            });
                        }
                        let text = state
                            .final_text
                            .filter(|t| !t.trim().is_empty())
                            .or_else(|| (!state.text.trim().is_empty()).then_some(state.text));
                        return Ok(AdapterEvent::TurnFinished {
                            thread_id,
                            turn_id,
                            outcome: TurnOutcome::Completed,
                            final_answer: text,
                            error: None,
                        });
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
            if self.session_id.lock().unwrap().as_str() != thread_id {
                return Err(AgentError::new(
                    ErrorCode::SessionMismatch,
                    "interrupt does not belong to the current Pi session",
                ));
            }
            if self.turn.lock().unwrap().as_deref() != Some(turn_id) {
                return Ok(());
            }
            *self.interrupt_requested.lock().unwrap() = Some(turn_id.to_string());
            // Pi 的 abort 是命令；真实终局由 agent_settled 决定，不把 ack 当终态。
            match self.rpc("abort", json!({})).await {
                Ok(_) => Ok(()),
                Err(error) => {
                    self.interrupt_requested.lock().unwrap().take();
                    Err(error)
                }
            }
        })
    }

    fn steer<'a>(
        &'a self,
        thread_id: &'a str,
        turn_id: &'a str,
        prompt: &'a str,
    ) -> BoxFuture<'a, Result<(), AgentError>> {
        Box::pin(async move {
            if self.session_id.lock().unwrap().as_str() != thread_id {
                return Err(AgentError::new(
                    ErrorCode::SessionMismatch,
                    "steer does not belong to the current Pi session",
                ));
            }
            if self.turn.lock().unwrap().as_deref() != Some(turn_id) {
                return Err(AgentError::new(
                    ErrorCode::UnsupportedCapability,
                    "Pi turn is no longer active; cannot steer",
                ));
            }
            if prompt.trim().is_empty() {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    "prompt must not be empty",
                ));
            }
            match self.rpc("steer", json!({"message": prompt})).await {
                Ok(_) => Ok(()),
                Err(error) => {
                    let lower = error.message.to_ascii_lowercase();
                    if lower.contains("streaming")
                        || lower.contains("not running")
                        || lower.contains("no active")
                        || lower.contains("idle")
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
                                "Pi process cleanup failed: {error}"
                            )));
                        }
                        Err(_) => {
                            return Err(protocol_error("Pi did not exit after termination"));
                        }
                    }
                    child.take();
                }
            }
            if let Some(task) = self.reader.lock().unwrap().take() {
                task.abort();
            }
            if let Some(task) = self.stderr_task.lock().unwrap().take() {
                task.abort();
            }
            for (_, waiter) in self.pending.lock().unwrap().drain() {
                let _ = waiter.send(Err(AgentError::new(
                    ErrorCode::Closed,
                    "Pi adapter shut down",
                )));
            }
            Ok(())
        })
    }

    fn reported_identity(&self) -> BoxFuture<'_, Option<IdentityReport>> {
        Box::pin(async move { self.identity.lock().unwrap().clone() })
    }

    fn native_session_id(&self) -> BoxFuture<'_, Option<String>> {
        Box::pin(async move {
            let id = self.session_id.lock().unwrap().clone();
            (!id.is_empty()).then_some(id)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn provider_without_model_is_rejected_before_spawn() {
        let factory = PiRpcFactory::new_at(
            PathBuf::from("/nonexistent/pi-for-validation-test"),
            AgentDescriptor::default(),
        );
        let options = RunOptions {
            agent_id: "pi".into(),
            task_id: "provider-without-model".into(),
            thread_id: None,
            cwd: std::env::temp_dir(),
            model: None,
            provider: Some("deepseek".into()),
            reasoning_effort: Some("high".into()),
            session_dir: std::env::temp_dir()
                .join(format!("pi-provider-without-model-{}", std::process::id())),
            depth: 0,
            permission: PermissionMode::ReadOnly,
            approval_sink: None,
            caller_token: None,
            gateway_mcp: None,
        };
        let error = match factory.connect_impl(&options).await {
            Ok(_) => panic!("provider without model must be rejected before spawning Pi"),
            Err(error) => error,
        };
        assert_eq!(error.code, ErrorCode::InvalidRequest);
        assert!(error.message.contains("requires a model"));
        assert!(!options.session_dir.exists());
    }
}
