//! 声明式 CLI Runner：仅凭 Manifest 接入常规 CLI Agent。
//!
//! - 输入：stdin（默认）/ arg（受控 {{prompt}} + `--` 分隔）；大 Prompt 可走
//!   {{prompt_file}}（0600 临时文件，任务结束删除）。
//! - 输出：text 或 jsonl（按字节 LF 分帧 + 受限 JSON Pointer 字段提取）。
//! - 退出码映射 + error_event 优先；仅 exit 0 但有 error_event 仍算失败。
//! - 取消/超时真正终止进程树；不经过 shell，不做表达式求值。
use super::manifest::{self, AgentManifest, RunSection, TemplateValues};
use super::protocol::*;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::ChildStdin,
    sync::{mpsc, oneshot, Mutex as AsyncMutex, Notify},
};

const STDERR_TAIL_BYTES: usize = 4096;
const STEER_ACK_WAIT: Duration = Duration::from_secs(10);
// The process owner allows itself 8s to clean up the tree; wait with margin
// so a clean cleanup is not reported as a failed one.
const SHUTDOWN_WAIT: Duration = Duration::from_secs(10);

fn protocol_error(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::Protocol, message)
}
fn adapter_error(message: impl Into<String>) -> AgentError {
    AgentError::new(ErrorCode::Adapter, message)
}

fn map_exit_code_name(name: &str) -> (Option<ErrorCode>, Option<TurnOutcome>, bool) {
    // (error_code, outcome_override, is_ok)
    match name {
        "ok" => (None, None, true),
        "session_not_found" => (Some(ErrorCode::SessionNotFound), None, false),
        "agent_error" => (Some(ErrorCode::Adapter), None, false),
        "timeout" => (Some(ErrorCode::TaskTimeout), None, false),
        "cancelled" => (None, Some(TurnOutcome::Cancelled), false),
        "rate_limited" => (Some(ErrorCode::RateLimited), None, false),
        "auth_required" => (Some(ErrorCode::AuthRequired), None, false),
        "model_unavailable" => (Some(ErrorCode::ModelUnavailable), None, false),
        "provider_unavailable" => (Some(ErrorCode::ProviderUnavailable), None, false),
        "output_invalid" => (Some(ErrorCode::OutputInvalid), None, false),
        "protocol_error" => (Some(ErrorCode::Protocol), None, false),
        "process_exited" => (Some(ErrorCode::ProcessExited), None, false),
        "invalid_request" => (Some(ErrorCode::InvalidRequest), None, false),
        "permission_denied" => (Some(ErrorCode::PermissionDenied), None, false),
        "not_completed" => (Some(ErrorCode::Adapter), None, false),
        _ => (Some(ErrorCode::Adapter), None, false),
    }
}

fn map_error_code_text(text: &str) -> ErrorCode {
    let trimmed = text.trim();
    if trimmed == "cancelled" {
        return ErrorCode::TaskCancelled;
    }
    let (code, _, _) = map_exit_code_name(trimmed);
    code.unwrap_or(ErrorCode::Adapter)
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
    fn tail(&self) -> String {
        crate::security::redaction::redact_text(String::from_utf8_lossy(&self.bytes).trim())
            .chars()
            .take(300)
            .collect()
    }
}

/// 按字节 LF 切分（行尾可选 CR），半行缓冲；单行上限 `max_line`。
struct ByteLines {
    buffer: Vec<u8>,
    overflow: bool,
    max_line: usize,
}

impl ByteLines {
    fn new(max_line: usize) -> Self {
        Self {
            buffer: Vec::new(),
            overflow: false,
            max_line: max_line.max(4096),
        }
    }
    fn feed(&mut self, chunk: &[u8]) -> Vec<Result<Vec<u8>, ()>> {
        let mut out = Vec::new();
        for &b in chunk {
            if b == b'\n' {
                let mut line = std::mem::take(&mut self.buffer);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                if self.overflow {
                    self.overflow = false;
                    out.push(Err(()));
                } else {
                    out.push(Ok(line));
                }
                continue;
            }
            if self.overflow {
                continue;
            }
            if self.buffer.len() >= self.max_line {
                self.buffer.clear();
                self.overflow = true;
                continue;
            }
            self.buffer.push(b);
        }
        out
    }
    fn take_partial(&mut self) -> Vec<u8> {
        let mut line = std::mem::take(&mut self.buffer);
        if line.last() == Some(&b'\r') {
            line.pop();
        }
        self.overflow = false;
        line
    }
}

struct CliProgress {
    kind: String,
    message: String,
}

#[derive(Default)]
struct CliTurnState {
    text: String,
    native_session_id: Option<String>,
    requested_thread: Option<String>,
    error: Option<AgentError>,
    error_seen: bool,
    truncated: bool,
    parse_errors: u32,
    event_count: usize,
    lines: usize,
    model: Option<String>,
    provider: Option<String>,
}

struct CliAdapter {
    manifest: AgentManifest,
    executable: PathBuf,
    options: RunOptions,
    child: AsyncMutex<Option<super::process::OwnedChild>>,
    events: AsyncMutex<mpsc::UnboundedReceiver<Value>>,
    sender: mpsc::UnboundedSender<Value>,
    reader: Mutex<Option<tokio::task::JoinHandle<()>>>,
    stderr_task: Mutex<Option<tokio::task::JoinHandle<()>>>,
    stderr_tail: std::sync::Arc<Mutex<StderrTail>>,
    thread: Mutex<Option<String>>,
    cwd: Mutex<Option<PathBuf>>,
    turn: Mutex<Option<String>>,
    resume_next: Mutex<bool>,
    interrupt_requested: Mutex<Option<String>>,
    interrupt_graceful: Mutex<bool>,
    interrupt_deadline: Mutex<Option<Instant>>,
    cancel_notify: std::sync::Arc<Notify>,
    active_cancel_signal: Mutex<Option<String>>,
    state: Mutex<CliTurnState>,
    prompt_file: Mutex<Option<PathBuf>>,
    exit_status_file: Mutex<Option<PathBuf>>,
    session_dir: PathBuf,
    /// 保持打开的 stdin（仅在 manifest 声明 [approvals] 时用于写回审批决定）。
    stdin: Arc<AsyncMutex<Option<ChildStdin>>>,
    approvals: Option<manifest::ApprovalsSection>,
    control: Option<manifest::ControlSection>,
    steer_waiters: Arc<Mutex<Vec<(String, oneshot::Sender<Result<(), AgentError>>)>>>,
}

impl Drop for CliAdapter {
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
        if let Ok(mut file) = self.prompt_file.try_lock() {
            if let Some(path) = file.take() {
                let _ = std::fs::remove_file(path);
            }
        }
        if let Ok(mut file) = self.exit_status_file.try_lock() {
            if let Some(path) = file.take() {
                let _ = std::fs::remove_file(path);
            }
        }
    }
}

pub struct CliRunnerFactory {
    manifest: AgentManifest,
    executable: PathBuf,
    descriptor: AgentDescriptor,
}

impl CliRunnerFactory {
    pub fn new(manifest: AgentManifest, executable: PathBuf, descriptor: AgentDescriptor) -> Self {
        Self {
            manifest,
            executable,
            descriptor,
        }
    }

    fn connect_impl(
        &self,
        options: &RunOptions,
    ) -> Result<std::sync::Arc<dyn AgentAdapter>, AgentError> {
        let (sender, events) = mpsc::unbounded_channel();
        Ok(std::sync::Arc::new(CliAdapter {
            manifest: self.manifest.clone(),
            executable: self.executable.clone(),
            options: options.clone(),
            child: AsyncMutex::new(None),
            events: AsyncMutex::new(events),
            sender,
            reader: Mutex::new(None),
            stderr_task: Mutex::new(None),
            stderr_tail: std::sync::Arc::new(Mutex::new(StderrTail { bytes: Vec::new() })),
            thread: Mutex::new(None),
            cwd: Mutex::new(None),
            turn: Mutex::new(None),
            resume_next: Mutex::new(false),
            interrupt_requested: Mutex::new(None),
            interrupt_graceful: Mutex::new(false),
            interrupt_deadline: Mutex::new(None),
            cancel_notify: std::sync::Arc::new(Notify::new()),
            active_cancel_signal: Mutex::new(None),
            state: Mutex::new(CliTurnState::default()),
            prompt_file: Mutex::new(None),
            exit_status_file: Mutex::new(None),
            session_dir: options.session_dir.clone(),
            stdin: Arc::new(AsyncMutex::new(None)),
            approvals: self.manifest.approvals.clone(),
            control: self.manifest.control.clone(),
            steer_waiters: Arc::new(Mutex::new(Vec::new())),
        }))
    }
}

impl AdapterFactory for CliRunnerFactory {
    fn descriptor(&self) -> AgentDescriptor {
        self.descriptor.clone()
    }
    fn connect(&self) -> BoxFuture<'_, Result<std::sync::Arc<dyn AgentAdapter>, AgentError>> {
        Box::pin(async move {
            let options = RunOptions {
                agent_id: self.manifest.id.clone(),
                cwd: std::env::temp_dir(),
                session_dir: std::env::temp_dir().join("muxlayer-cli"),
                ..RunOptions::default()
            };
            self.connect_impl(&options)
        })
    }
    fn connect_with(
        &self,
        options: &RunOptions,
    ) -> BoxFuture<'_, Result<std::sync::Arc<dyn AgentAdapter>, AgentError>> {
        let result = self.connect_impl(options);
        Box::pin(async move { result })
    }
}

impl CliAdapter {
    fn section(&self, resume: bool) -> Result<&RunSection, AgentError> {
        let result = if resume {
            self.manifest.resume.as_ref()
        } else {
            self.manifest.run.as_ref()
        };
        result.ok_or_else(|| protocol_error("CLI manifest section is missing"))
    }

    fn input_mode(section: &RunSection) -> &str {
        section.input.as_deref().unwrap_or("stdin")
    }

    fn render_values(&self, prompt: &str, prompt_file: &str, resume: bool) -> TemplateValues {
        TemplateValues {
            cwd: self
                .cwd
                .lock()
                .unwrap()
                .clone()
                .unwrap_or_default()
                .to_string_lossy()
                .to_string(),
            session_id: if resume {
                self.thread.lock().unwrap().clone().unwrap_or_default()
            } else {
                String::new()
            },
            session_dir: self.session_dir.to_string_lossy().to_string(),
            model: self.options.model.clone().unwrap_or_default(),
            provider: self.options.provider.clone().unwrap_or_default(),
            agent_id: self.manifest.id.clone(),
            prompt: prompt.to_string(),
            prompt_file: prompt_file.to_string(),
            reasoning_effort: self.options.reasoning_effort.clone().unwrap_or_default(),
            add_dirs: Vec::new(),
        }
    }

    fn cleanup_prompt_file(&self) {
        if let Some(path) = self.prompt_file.lock().unwrap().take() {
            let _ = std::fs::remove_file(path);
        }
    }

    async fn spawn_turn(&self, thread_id: &str, prompt: &str) -> Result<String, AgentError> {
        let resume = std::mem::take(&mut *self.resume_next.lock().unwrap());
        let section = self.section(resume)?;
        let cwd = self
            .cwd
            .lock()
            .unwrap()
            .clone()
            .ok_or_else(|| AgentError::new(ErrorCode::InvalidRequest, "cwd is not set"))?;
        let input = Self::input_mode(section);
        let prompt_limit = self.manifest.limits.prompt_bytes();
        if prompt.len() > prompt_limit {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                format!("prompt exceeds {prompt_limit} bytes"),
            ));
        }
        if prompt.contains('\0') {
            return Err(AgentError::new(
                ErrorCode::InvalidRequest,
                "prompt must not contain NUL",
            ));
        }
        let uses_prompt_file = section.args.iter().any(|a| a.contains("{{prompt_file}}"));
        let prompt_file_path = if uses_prompt_file {
            std::fs::create_dir_all(&self.session_dir)
                .map_err(|e| adapter_error(format!("cannot create session dir: {e}")))?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(
                    &self.session_dir,
                    std::fs::Permissions::from_mode(0o700),
                );
            }
            let path = self
                .session_dir
                .join(format!("prompt-{}.txt", uuid::Uuid::new_v4().simple()));
            let mut options = std::fs::OpenOptions::new();
            options.create_new(true).write(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            let mut file = options
                .open(&path)
                .map_err(|e| adapter_error(format!("cannot create prompt file: {e}")))?;
            use std::io::Write;
            file.write_all(prompt.as_bytes())
                .map_err(|e| adapter_error(format!("cannot write prompt file: {e}")))?;
            *self.prompt_file.lock().unwrap() = Some(path.clone());
            Some(path)
        } else {
            None
        };
        let prompt_file_str = prompt_file_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        let values = self.render_values(prompt, &prompt_file_str, resume);
        let mut allowed = vec![
            "cwd",
            "session_dir",
            "model",
            "provider",
            "agent_id",
            "reasoning_effort",
            "add_dir",
        ];
        allowed.push("prompt_file");
        if input == "arg" {
            allowed.push("prompt");
        }
        if resume {
            allowed.push("session_id");
        }
        let mut args = manifest::render_args(&self.manifest.args, &allowed, &values)
            .map_err(|e| protocol_error(format!("invalid manifest args: {e}")))?;
        let mut conditional = Vec::new();
        for (name, conditional_args) in &section.args_when {
            let present = match name.as_str() {
                "model" => !values.model.is_empty(),
                "provider" => !values.provider.is_empty(),
                "reasoning_effort" => !values.reasoning_effort.is_empty(),
                _ => false,
            };
            if present {
                conditional.extend(
                    manifest::render_args(
                        conditional_args,
                        &["model", "provider", "reasoning_effort"],
                        &values,
                    )
                    .map_err(|e| protocol_error(format!("invalid manifest args_when: {e}")))?,
                );
            }
        }
        let permission_args = match section
            .args_by_permission
            .get(self.options.permission.as_str())
        {
            Some(permission_args) => manifest::render_args(permission_args, &allowed, &values)
                .map_err(|e| protocol_error(format!("invalid manifest args_by_permission: {e}")))?,
            None => Vec::new(),
        };
        if input == "arg" && !uses_prompt_file {
            if prompt.starts_with('-') {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    "prompt passed as an argument must not start with `-`",
                ));
            }
            // {{prompt}} 必须是最后一个参数（manifest 校验保证）：前面插入 `--` 防选项注入。
            let last = section.args.last().cloned().unwrap_or_default();
            if last.trim() != "{{prompt}}" {
                return Err(protocol_error(
                    "input = \"arg\" requires {{prompt}} as the last arg",
                ));
            }
            let prefix =
                manifest::render_args(&section.args[..section.args.len() - 1], &allowed, &values)
                    .map_err(|e| protocol_error(format!("invalid manifest args: {e}")))?;
            args.extend(prefix);
            args.extend(conditional);
            args.extend(permission_args);
            args.push("--".into());
            args.push(prompt.to_string());
        } else {
            let rendered = manifest::render_args(&section.args, &allowed, &values)
                .map_err(|e| protocol_error(format!("invalid manifest args: {e}")))?;
            args.extend(rendered);
            args.extend(conditional);
            args.extend(permission_args);
        }
        std::fs::create_dir_all(&self.session_dir)
            .map_err(|e| adapter_error(format!("cannot create session dir: {e}")))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ =
                std::fs::set_permissions(&self.session_dir, std::fs::Permissions::from_mode(0o700));
        }
        let exit_status_path = self
            .session_dir
            .join(format!("exit-{}.status", uuid::Uuid::new_v4().simple()));
        let _ = std::fs::remove_file(&exit_status_path);
        *self.exit_status_file.lock().unwrap() = Some(exit_status_path.clone());
        // 清空上一轮状态；续跑时记录请求的 session id，输出必须与之一致。
        *self.state.lock().unwrap() = CliTurnState {
            requested_thread: if resume {
                Some(thread_id.to_string())
            } else {
                None
            },
            ..Default::default()
        };
        let turn_id = uuid::Uuid::new_v4().to_string();
        *self.turn.lock().unwrap() = Some(turn_id.clone());
        *self.active_cancel_signal.lock().unwrap() = section.cancel_signal.clone();
        *self.interrupt_graceful.lock().unwrap() = false;
        *self.interrupt_deadline.lock().unwrap() = None;

        let mut cmd = tokio::process::Command::new(&self.executable);
        cmd.args(&args)
            .current_dir(&cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        let allow: Vec<String> = self
            .manifest
            .env
            .as_ref()
            .map(|env| env.allow.clone())
            .unwrap_or_default();
        super::process::sanitize_child_env(&mut cmd, &allow, false);
        cmd.env(
            "MUXLAYER_AGENT_DEPTH",
            self.options.depth.saturating_add(1).to_string(),
        );
        cmd.env("MUXLAYER_AGENT_TASK_ID", &self.options.task_id);
        cmd.env("MUXLAYER_EXIT_STATUS_FILE", &exit_status_path);
        if let Some(token) = &self.options.caller_token {
            cmd.env(super::workspace::CALLER_TASK_ENV, &self.options.task_id);
            cmd.env(super::workspace::CALLER_TOKEN_ENV, token);
        }
        let mut child = super::process::spawn(&mut cmd).map_err(|e| {
            adapter_error(format!(
                "could not launch CLI agent `{}`: {e}",
                self.manifest.id
            ))
        })?;
        let stdin = child.stdin.take();
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| protocol_error("missing CLI stdout"))?;
        // macOS process owner 将子进程 stderr 固定到 /dev/null；可用时采集截断脱敏。
        let stderr = child.stderr.take();
        let sender = self.sender.clone();
        let keep_stdin = self.approvals.is_some() || self.control.is_some();
        {
            let mut guard = self.stdin.lock().await;
            *guard = stdin;
        }
        let send_stdin = !uses_prompt_file && input == "stdin";
        if !keep_stdin {
            let stdin_slot = self.stdin.clone();
            let prompt_bytes = prompt.as_bytes().to_vec();
            tokio::spawn(async move {
                let mut guard = stdin_slot.lock().await;
                if let Some(stdin) = guard.as_mut() {
                    if send_stdin {
                        let _ = stdin.write_all(&prompt_bytes).await;
                        let _ = stdin.flush().await;
                    }
                    let _ = stdin.shutdown().await;
                }
                *guard = None;
            });
        }
        let tail = self.stderr_tail.clone();
        let stderr_task = stderr.map(|mut stderr| {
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
        let max_output = self.manifest.limits.output_bytes();
        let max_line = max_output;
        let steer_waiters = self.steer_waiters.clone();
        let reader = tokio::spawn(async move {
            let mut stdout = stdout;
            let mut lines = ByteLines::new(max_line);
            let mut chunk = [0u8; 8192];
            let mut total = 0usize;
            loop {
                let n = match stdout.read(&mut chunk).await {
                    Ok(0) | Err(_) => break,
                    Ok(n) => n,
                };
                total += n;
                let chunk_data = &chunk[..n];
                if total > max_output {
                    let _ = sender.send(serde_json::json!({"kind": "_truncated"}));
                    // 截断后继续排空 stdout 以免子进程阻塞，但不再累积。
                    let mut sink = [0u8; 8192];
                    while let Ok(more) = stdout.read(&mut sink).await {
                        if more == 0 {
                            break;
                        }
                    }
                    break;
                }
                for line in lines.feed(chunk_data) {
                    let ok = line.is_ok();
                    if let Ok(bytes) = &line {
                        Self::resolve_steer_ack(&steer_waiters, bytes);
                    }
                    let _ = sender.send(serde_json::json!({
                        "kind": if ok { "_line" } else { "_line_overflow" },
                        "bytes": line.ok().map(base64_encode),
                    }));
                }
            }
            let partial = lines.take_partial();
            if !partial.is_empty() {
                let _ = sender.send(serde_json::json!({
                    "kind": "_partial",
                    "bytes": base64_encode(partial),
                }));
            }
            {
                let mut guard = steer_waiters.lock().unwrap();
                for (_, waiter) in guard.drain(..) {
                    let _ = waiter.send(Err(AgentError::new(
                        ErrorCode::Closed,
                        "CLI agent exited before acknowledging steer",
                    )));
                }
            }
            let _ = sender.send(serde_json::json!({"kind": "_stdout_done"}));
        });
        *self.reader.lock().unwrap() = Some(reader);
        *self.stderr_task.lock().unwrap() = stderr_task;
        *self.child.lock().await = Some(child);
        Ok(turn_id)
    }

    fn resolve_steer_ack(
        waiters: &Mutex<Vec<(String, oneshot::Sender<Result<(), AgentError>>)>>,
        line: &[u8],
    ) {
        let Ok(value) = serde_json::from_slice::<Value>(line) else {
            return;
        };
        let kind = value["type"].as_str().unwrap_or("");
        if !matches!(
            kind,
            "steer_queued" | "steer_delivered" | "steer_rejected" | "control_error"
        ) {
            return;
        }
        let id = value["id"].as_str().unwrap_or("");
        let reason = value["reason"]
            .as_str()
            .or_else(|| value["message"].as_str())
            .or_else(|| value["error"].as_str())
            .unwrap_or(kind);
        let mut guard = waiters.lock().unwrap();
        if guard.is_empty() {
            return;
        }
        let position = if !id.is_empty() {
            guard.iter().position(|(pending, _)| pending == id)
        } else if matches!(kind, "steer_queued" | "steer_delivered") {
            // Older control-channel peers omitted `id` on the accepted ack; only
            // match when a single steer is pending to avoid resolving the wrong one.
            (guard.len() == 1).then_some(0)
        } else {
            Some(0)
        };
        let Some(position) = position else {
            return;
        };
        let (_, sender) = guard.remove(position);
        let outcome = match kind {
            "steer_queued" | "steer_delivered" => Ok(()),
            "steer_rejected" => Err(AgentError::new(
                ErrorCode::InvalidRequest,
                format!("CLI agent rejected steer: {reason}"),
            )),
            _ => Err(AgentError::new(
                ErrorCode::Adapter,
                format!("CLI control channel error: {reason}"),
            )),
        };
        let _ = sender.send(outcome);
    }

    fn handle_line(&self, line: &[u8], state: &mut CliTurnState) -> Option<CliProgress> {
        let output = self.manifest.output.as_ref()?;
        let raw = String::from_utf8_lossy(line).trim().to_string();
        if raw.is_empty() {
            return None;
        }
        if output.format == "text" {
            if !state.text.is_empty() {
                state.text.push('\n');
            }
            state.text.push_str(&raw);
            return Some(CliProgress {
                kind: "message.delta".into(),
                message: raw,
            });
        }
        let Ok(value) = serde_json::from_str::<Value>(&raw) else {
            state.parse_errors = state.parse_errors.saturating_add(1);
            return Some(CliProgress {
                kind: "parse_error".into(),
                message: format!(
                    "[parse_error] {}",
                    raw.chars().take(200).collect::<String>()
                ),
            });
        };
        if let Some(session_id) = output
            .session_id
            .as_deref()
            .and_then(|p| manifest::pointer_string(&value, p))
            .filter(|s| !s.trim().is_empty())
        {
            if let Some(requested) = &state.requested_thread {
                if requested != &session_id {
                    state.error_seen = true;
                    state.error = Some(AgentError::new(
                        ErrorCode::SessionMismatch,
                        format!(
                            "CLI resume reported session id {session_id} but {requested} was requested"
                        ),
                    ));
                } else {
                    state.native_session_id = Some(session_id);
                }
            } else {
                match &state.native_session_id {
                    Some(previous) if previous != &session_id => {
                        state.error_seen = true;
                        state.error = Some(protocol_error(format!(
                            "CLI output reported session id {session_id} but {previous} was requested"
                        )));
                    }
                    None => state.native_session_id = Some(session_id),
                    _ => {}
                }
            }
        }
        if let Some(model) = output
            .model
            .as_deref()
            .and_then(|p| manifest::pointer_string(&value, p))
        {
            state.model = Some(model);
        }
        if let Some(provider) = output
            .provider
            .as_deref()
            .and_then(|p| manifest::pointer_string(&value, p))
        {
            state.provider = Some(provider);
        }
        let event_name = output
            .event
            .as_deref()
            .and_then(|p| manifest::pointer_string(&value, p))
            .unwrap_or_default();
        let structured_events = output.message_event.is_some() || output.progress_events.is_some();
        if let Some(error_event) = output.error_event.as_deref() {
            if event_name == error_event {
                let text = output
                    .error_message
                    .as_deref()
                    .and_then(|p| manifest::pointer_string(&value, p))
                    .unwrap_or_else(|| "CLI agent reported an error event".to_string());
                let code = output
                    .error_code
                    .as_deref()
                    .and_then(|p| manifest::pointer_string(&value, p))
                    .map(|c| {
                        let trimmed = c.trim();
                        self.manifest
                            .error_codes
                            .get(trimmed)
                            .map(String::as_str)
                            .unwrap_or(trimmed)
                            .to_string()
                    })
                    .map(|c| map_error_code_text(&c))
                    .unwrap_or(ErrorCode::Adapter);
                if !state.error_seen {
                    state.error_seen = true;
                    state.error = Some(AgentError::new(code, text.clone()));
                }
                let kind = if structured_events && !event_name.is_empty() {
                    format!("cli.{event_name}")
                } else {
                    "message.delta".into()
                };
                return Some(CliProgress {
                    kind,
                    message: text,
                });
            }
        }
        let in_progress_list = output
            .progress_events
            .as_ref()
            .map(|events| events.iter().any(|name| name == &event_name));
        let message_matches = match output.message_event.as_deref() {
            Some(want) => want == event_name,
            // With no explicit message_event, old manifests accept any line
            // that carries the message pointer; a manifest that narrows
            // progress_events must not leak unlisted events into the answer.
            None => in_progress_list.unwrap_or(true),
        };
        let mut extracted = None;
        if message_matches {
            if let Some(message) = output
                .message
                .as_deref()
                .and_then(|p| manifest::pointer_string(&value, p))
            {
                state.text.push_str(&message);
                extracted = Some(message);
            }
        }
        if let Some(events) = &output.progress_events {
            if !events.iter().any(|name| name == &event_name) && extracted.is_none() {
                return None;
            }
        }
        if let Some(message) = extracted {
            let kind = if structured_events && !event_name.is_empty() {
                if output
                    .message_event
                    .as_deref()
                    .is_some_and(|want| want == event_name)
                {
                    "message.delta".into()
                } else {
                    format!("cli.{event_name}")
                }
            } else {
                "message.delta".into()
            };
            return Some(CliProgress { kind, message });
        }
        if !event_name.is_empty() {
            let kind = if structured_events {
                format!("cli.{event_name}")
            } else {
                "message.delta".into()
            };
            return Some(CliProgress {
                kind,
                message: format!("[{event_name}]"),
            });
        }
        None
    }

    /// 若该行是 manifest 声明的审批请求事件，返回解析后的 JSON。
    fn approval_request_event(&self, line: &[u8]) -> Option<Value> {
        let config = self.approvals.as_ref()?;
        let output = self.manifest.output.as_ref()?;
        let raw = String::from_utf8_lossy(line);
        let value: Value = serde_json::from_str(raw.trim()).ok()?;
        let event_name = output
            .event
            .as_deref()
            .and_then(|pointer| manifest::pointer_string(&value, pointer))?;
        if event_name != config.request_event {
            return None;
        }
        Some(value)
    }

    /// 把 Agent 的审批请求转发给 Gateway ApprovalSink，并把决定写回 stdin。
    fn bridge_approval(&self, value: Value) {
        let approval_id = value["id"]
            .as_str()
            .or_else(|| value["approval_id"].as_str())
            .unwrap_or("")
            .to_string();
        let operation = value["tool"]
            .as_str()
            .or_else(|| value["operation"].as_str())
            .unwrap_or("other")
            .to_string();
        let description = value["description"].as_str().unwrap_or("").to_string();
        let command = value["command"].as_str().map(str::to_string);
        let file_targets = value["paths"]
            .as_array()
            .or_else(|| value["file_targets"].as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        let risk_level = value["risk"].as_str().unwrap_or("").to_string();
        let prompt = ApprovalPrompt {
            operation,
            description: description.clone(),
            command,
            file_targets,
            risk_level,
            requested_scope: description,
            raw: serde_json::json!({}),
            native_request_id: Some(approval_id.clone()),
        };
        let sink = self.options.approval_sink.clone();
        let stdin_slot = self.stdin.clone();
        let response_event = self
            .approvals
            .as_ref()
            .and_then(|config| config.response_event.clone())
            .unwrap_or_else(|| "approval_response".into());
        tokio::spawn(async move {
            let decision = match sink {
                Some(sink) => sink
                    .request(prompt)
                    .await
                    .unwrap_or(GatewayApprovalDecision::Deny),
                None => GatewayApprovalDecision::Deny,
            };
            let payload = serde_json::json!({
                "type": response_event,
                "approval_id": approval_id,
                "decision": decision.as_str(),
            });
            let mut guard = stdin_slot.lock().await;
            if let Some(stdin) = guard.as_mut() {
                let mut line = payload.to_string();
                line.push('\n');
                let _ = stdin.write_all(line.as_bytes()).await;
                let _ = stdin.flush().await;
            }
        });
    }

    fn finish(&self, exit_code: i32, state: &mut CliTurnState) -> AdapterEvent {
        let thread_id = self.thread.lock().unwrap().clone().unwrap_or_default();
        let turn_id = self.turn.lock().unwrap().clone().unwrap_or_default();
        let interrupted = self.interrupt_requested.lock().unwrap().take().is_some();
        *self.turn.lock().unwrap() = None;
        if interrupted {
            let graceful = std::mem::take(&mut *self.interrupt_graceful.lock().unwrap());
            self.cleanup_prompt_file();
            let cancel_exit = exit_code == 130
                || self
                    .manifest
                    .exit_codes
                    .get(&exit_code.to_string())
                    .is_some_and(|kind| kind == "cancelled");
            let error = if graceful && cancel_exit {
                None
            } else {
                Some(AgentError::new(
                    ErrorCode::TaskCancelled,
                    "CLI process was terminated by the cancel request",
                ))
            };
            return AdapterEvent::TurnFinished {
                thread_id,
                turn_id,
                outcome: TurnOutcome::Interrupted,
                final_answer: None,
                error,
            };
        }
        if state.error_seen {
            self.cleanup_prompt_file();
            let error = state
                .error
                .clone()
                .unwrap_or_else(|| adapter_error("CLI agent failed"));
            if error.code == ErrorCode::TaskCancelled {
                return AdapterEvent::TurnFinished {
                    thread_id,
                    turn_id,
                    outcome: TurnOutcome::Cancelled,
                    final_answer: None,
                    error: None,
                };
            }
            return AdapterEvent::TurnFinished {
                thread_id,
                turn_id,
                outcome: TurnOutcome::Failed,
                final_answer: None,
                error: Some(error),
            };
        }
        let code = exit_code;
        let mapped = self
            .manifest
            .exit_codes
            .get(&code.to_string())
            .map(|s| s.as_str());
        if code != 0 {
            let tail = self.stderr_tail.lock().unwrap().tail();
            let fallback = format!(
                "CLI agent exited with code {code}{}",
                if tail.is_empty() {
                    String::new()
                } else {
                    format!(": {tail}")
                }
            );
            self.cleanup_prompt_file();
            match mapped {
                Some(name) => {
                    let (err_code, outcome, is_ok) = map_exit_code_name(name);
                    if let Some(outcome) = outcome {
                        return AdapterEvent::TurnFinished {
                            thread_id,
                            turn_id,
                            outcome,
                            final_answer: None,
                            error: Some(AgentError::new(
                                ErrorCode::TaskCancelled,
                                format!("CLI agent cancelled ({name})"),
                            )),
                        };
                    }
                    if is_ok {
                        // manifest 明确把该退出码映射为成功：仍要求真实输出。
                    } else {
                        return AdapterEvent::TurnFinished {
                            thread_id,
                            turn_id,
                            outcome: TurnOutcome::Failed,
                            final_answer: None,
                            error: Some(AgentError::new(
                                err_code.unwrap_or(ErrorCode::Adapter),
                                fallback,
                            )),
                        };
                    }
                }
                None => {
                    return AdapterEvent::TurnFinished {
                        thread_id,
                        turn_id,
                        outcome: TurnOutcome::Failed,
                        final_answer: None,
                        error: Some(AgentError::new(ErrorCode::ProcessExited, fallback)),
                    };
                }
            }
        }
        if state.requested_thread.is_some() && state.native_session_id.is_none() {
            self.cleanup_prompt_file();
            return AdapterEvent::TurnFinished {
                thread_id,
                turn_id,
                outcome: TurnOutcome::Failed,
                final_answer: None,
                error: Some(AgentError::new(
                    ErrorCode::SessionMismatch,
                    "CLI resume did not report the requested native session id; refusing to treat it as resumed",
                )),
            };
        }
        let output = self.manifest.output.as_ref();
        if let Some(requested) = self.options.model.as_deref() {
            let declares_model = output.is_some_and(|o| o.model.is_some());
            if declares_model && state.model.as_deref() != Some(requested) {
                self.cleanup_prompt_file();
                return AdapterEvent::TurnFinished {
                    thread_id,
                    turn_id,
                    outcome: TurnOutcome::Failed,
                    final_answer: None,
                    error: Some(AgentError::new(
                        ErrorCode::ModelUnavailable,
                        format!(
                            "CLI agent did not apply requested model `{requested}` (reported: {})",
                            state.model.as_deref().unwrap_or("none")
                        ),
                    )),
                };
            }
        }
        if let Some(requested) = self.options.provider.as_deref() {
            let declares_provider = output.is_some_and(|o| o.provider.is_some());
            if declares_provider && state.provider.as_deref() != Some(requested) {
                self.cleanup_prompt_file();
                return AdapterEvent::TurnFinished {
                    thread_id,
                    turn_id,
                    outcome: TurnOutcome::Failed,
                    final_answer: None,
                    error: Some(AgentError::new(
                        ErrorCode::ProviderUnavailable,
                        format!(
                            "CLI agent did not apply requested provider `{requested}` (reported: {})",
                            state.provider.as_deref().unwrap_or("none")
                        ),
                    )),
                };
            }
        }
        if state.truncated {
            self.cleanup_prompt_file();
            return AdapterEvent::TurnFinished {
                thread_id,
                turn_id,
                outcome: TurnOutcome::Failed,
                final_answer: None,
                error: Some(AgentError::new(
                    ErrorCode::OutputInvalid,
                    "CLI output exceeded the configured output/event limits; the task is marked failed instead of silently truncating",
                )),
            };
        }
        self.cleanup_prompt_file();
        let text = state.text.clone();
        let answer = if text.trim().is_empty() {
            None
        } else {
            Some(text)
        };
        AdapterEvent::TurnFinished {
            thread_id,
            turn_id,
            outcome: TurnOutcome::Completed,
            final_answer: answer,
            error: None,
        }
    }
}

fn base64_decode(text: &str) -> Vec<u8> {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD
        .decode(text)
        .unwrap_or_default()
}

fn base64_encode(bytes: Vec<u8>) -> String {
    use base64::Engine;
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

impl AgentAdapter for CliAdapter {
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
            let thread_id = uuid::Uuid::new_v4().to_string();
            *self.thread.lock().unwrap() = Some(thread_id.clone());
            *self.cwd.lock().unwrap() = Some(cwd);
            *self.resume_next.lock().unwrap() = false;
            Ok(thread_id)
        })
    }

    fn resume_thread<'a>(
        &'a self,
        thread_id: &'a str,
        cwd: &'a Path,
    ) -> BoxFuture<'a, Result<(), AgentError>> {
        Box::pin(async move {
            if !self.manifest.supports_resume() {
                return Err(AgentError::new(
                    ErrorCode::UnsupportedCapability,
                    "this agent manifest does not support session resume",
                ));
            }
            if thread_id.trim().is_empty() {
                return Err(AgentError::new(
                    ErrorCode::SessionNotFound,
                    "session id is empty",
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
            *self.thread.lock().unwrap() = Some(thread_id.to_string());
            *self.cwd.lock().unwrap() = Some(cwd);
            *self.resume_next.lock().unwrap() = true;
            Ok(())
        })
    }

    fn start_turn<'a>(
        &'a self,
        thread_id: &'a str,
        prompt: &'a str,
    ) -> BoxFuture<'a, Result<String, AgentError>> {
        Box::pin(async move {
            if self.thread.lock().unwrap().as_deref() != Some(thread_id) {
                return Err(AgentError::new(
                    ErrorCode::SessionMismatch,
                    "turn does not belong to the current CLI session",
                ));
            }
            self.spawn_turn(thread_id, prompt).await
        })
    }

    fn next_event(&self) -> BoxFuture<'_, Result<AdapterEvent, AgentError>> {
        Box::pin(async move {
            loop {
                let message = loop {
                    let deadline = *self.interrupt_deadline.lock().unwrap();
                    let Some(deadline) = deadline else {
                        // interrupt() may arm the graceful-cancel deadline while
                        // this recv is pending; wake it so the 12s kill watch
                        // actually runs even when the child is silent.
                        let notified = self.cancel_notify.notified();
                        tokio::select! {
                            received = async { self.events.lock().await.recv().await } => {
                                break received.ok_or_else(|| {
                                    AgentError::new(ErrorCode::ProcessExited, "CLI event stream closed")
                                })?;
                            }
                            _ = notified => continue,
                        }
                    };
                    let now = Instant::now();
                    if now >= deadline {
                        *self.interrupt_deadline.lock().unwrap() = None;
                        if let Some(child) = self.child.lock().await.as_mut() {
                            let _ = child.start_kill();
                        }
                        continue;
                    }
                    let wait = deadline.saturating_duration_since(now);
                    let received =
                        tokio::time::timeout(wait, async { self.events.lock().await.recv().await })
                            .await;
                    match received {
                        Ok(Some(message)) => break message,
                        Ok(None) => {
                            return Err(AgentError::new(
                                ErrorCode::ProcessExited,
                                "CLI event stream closed",
                            ))
                        }
                        Err(_) => {
                            *self.interrupt_deadline.lock().unwrap() = None;
                            if let Some(child) = self.child.lock().await.as_mut() {
                                let _ = child.start_kill();
                            }
                        }
                    }
                };
                let kind = message["kind"].as_str().unwrap_or("");
                match kind {
                    "_truncated" => {
                        self.state.lock().unwrap().truncated = true;
                    }
                    "_line_overflow" => {
                        let mut state = self.state.lock().unwrap();
                        state.parse_errors = state.parse_errors.saturating_add(1);
                        state.truncated = true;
                        return Ok(AdapterEvent::Progress {
                            thread_id: self.thread.lock().unwrap().clone().unwrap_or_default(),
                            turn_id: self.turn.lock().unwrap().clone().unwrap_or_default(),
                            kind: "parse_error".into(),
                            message: "CLI output line exceeded the configured limit".into(),
                        });
                    }
                    "_line" | "_partial" => {
                        let bytes = base64_decode(message["bytes"].as_str().unwrap_or(""));
                        if kind == "_line" {
                            if let Some(value) = self.approval_request_event(&bytes) {
                                self.bridge_approval(value);
                                continue;
                            }
                        }
                        let thread_id = self.thread.lock().unwrap().clone().unwrap_or_default();
                        let turn_id = self.turn.lock().unwrap().clone().unwrap_or_default();
                        let progress = {
                            let mut state = self.state.lock().unwrap();
                            state.lines = state.lines.saturating_add(1);
                            if state.lines > self.manifest.limits.events() {
                                state.truncated = true;
                                None
                            } else {
                                let p = self.handle_line(&bytes, &mut state);
                                state.event_count = state.event_count.saturating_add(1);
                                p
                            }
                        };
                        if let Some(progress) = progress {
                            return Ok(AdapterEvent::Progress {
                                thread_id,
                                turn_id,
                                kind: progress.kind,
                                message: progress.message,
                            });
                        }
                    }
                    "_stdout_done" => {
                        let reader = self.reader.lock().unwrap().take();
                        if let Some(task) = reader {
                            task.abort();
                        }
                        let mut child = self.child.lock().await;
                        let wait_error = match child.as_mut() {
                            Some(owned) => match owned.wait().await {
                                Ok(_) => None,
                                Err(error) => Some(error.to_string()),
                            },
                            None => Some("CLI child was not recorded".to_string()),
                        };
                        child.take();
                        let mut exit_code = None;
                        if let Some(path) = self.exit_status_file.lock().unwrap().take() {
                            if let Ok(raw) = std::fs::read_to_string(&path) {
                                if let Ok(code) = raw.trim().parse::<i32>() {
                                    exit_code = Some(code);
                                }
                            }
                            let _ = std::fs::remove_file(&path);
                        }
                        if let Some(error) = wait_error {
                            return Err(protocol_error(format!(
                                "CLI process did not exit cleanly: {error}"
                            )));
                        }
                        let Some(exit_code) = exit_code else {
                            return Err(protocol_error("CLI agent did not report its exit status"));
                        };
                        *self.interrupt_deadline.lock().unwrap() = None;
                        let mut state = self.state.lock().unwrap();
                        let event = self.finish(exit_code, &mut state);
                        return Ok(event);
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
            if self.thread.lock().unwrap().as_deref() != Some(thread_id) {
                return Err(AgentError::new(
                    ErrorCode::SessionMismatch,
                    "interrupt does not belong to the current CLI session",
                ));
            }
            if self.turn.lock().unwrap().as_deref() != Some(turn_id) {
                return Ok(());
            }
            *self.interrupt_requested.lock().unwrap() = Some(turn_id.to_string());
            let graceful = self.active_cancel_signal.lock().unwrap().as_deref() == Some("sigint");
            if graceful {
                *self.interrupt_graceful.lock().unwrap() = true;
                *self.interrupt_deadline.lock().unwrap() =
                    Some(Instant::now() + Duration::from_secs(12));
                self.cancel_notify.notify_one();
                let sent = match self.child.lock().await.as_mut() {
                    Some(child) => child.request_graceful_cancel().is_ok(),
                    None => false,
                };
                if sent {
                    return Ok(());
                }
                *self.interrupt_deadline.lock().unwrap() = None;
                *self.interrupt_graceful.lock().unwrap() = false;
            }
            if let Some(child) = self.child.lock().await.as_mut() {
                let _ = child.start_kill();
            }
            Ok(())
        })
    }

    /// 通用声明式 CLI 原生 Steer：向 stdin 控制通道写入一条结构化控制行。
    /// 仅当 Manifest 声明了 [control] 时可用，否则明确返回 UnsupportedCapability。
    fn steer<'a>(
        &'a self,
        thread_id: &'a str,
        turn_id: &'a str,
        prompt: &'a str,
    ) -> BoxFuture<'a, Result<(), AgentError>> {
        Box::pin(async move {
            let Some(control) = &self.control else {
                return Err(AgentError::new(
                    ErrorCode::UnsupportedCapability,
                    "this CLI manifest does not declare a [control] channel",
                ));
            };
            if self.thread.lock().unwrap().as_deref() != Some(thread_id) {
                return Err(AgentError::new(
                    ErrorCode::SessionMismatch,
                    "steer does not belong to the current CLI session",
                ));
            }
            if self.turn.lock().unwrap().as_deref() != Some(turn_id) {
                return Err(AgentError::new(
                    ErrorCode::UnsupportedCapability,
                    "CLI turn is no longer active; cannot steer",
                ));
            }
            if prompt.trim().is_empty() {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    "prompt must not be empty",
                ));
            }
            if prompt.len() > self.manifest.limits.prompt_bytes() {
                return Err(AgentError::new(
                    ErrorCode::InvalidRequest,
                    format!(
                        "steer prompt exceeds {} bytes",
                        self.manifest.limits.prompt_bytes()
                    ),
                ));
            }
            let steer_event = control.steer_event.as_deref().unwrap_or("steer");
            let id = uuid::Uuid::new_v4().to_string();
            let mut line = serde_json::json!({
                "type": steer_event,
                "id": id,
                "text": prompt,
            })
            .to_string();
            line.push('\n');
            let (ack_tx, ack_rx) = oneshot::channel();
            self.steer_waiters
                .lock()
                .unwrap()
                .push((id.clone(), ack_tx));
            let remove_waiter =
                |waiters: &Arc<Mutex<Vec<(String, oneshot::Sender<Result<(), AgentError>>)>>>| {
                    waiters
                        .lock()
                        .unwrap()
                        .retain(|(pending, _)| pending != &id);
                };
            let mut guard = self.stdin.lock().await;
            let Some(stdin) = guard.as_mut() else {
                remove_waiter(&self.steer_waiters);
                return Err(AgentError::new(
                    ErrorCode::Closed,
                    "CLI control input is closed",
                ));
            };
            if let Err(e) = stdin.write_all(line.as_bytes()).await {
                remove_waiter(&self.steer_waiters);
                return Err(AgentError::new(
                    ErrorCode::ProcessExited,
                    format!("CLI steer write failed: {e}"),
                ));
            }
            if let Err(e) = stdin.flush().await {
                remove_waiter(&self.steer_waiters);
                return Err(AgentError::new(
                    ErrorCode::ProcessExited,
                    format!("CLI steer flush failed: {e}"),
                ));
            }
            drop(guard);
            // Wait for the agent's own acknowledgement so a rejected steer is
            // surfaced to the caller instead of being reported as accepted.
            match tokio::time::timeout(STEER_ACK_WAIT, ack_rx).await {
                Ok(Ok(Ok(()))) => Ok(()),
                Ok(Ok(Err(error))) => Err(error),
                Ok(Err(_)) => {
                    remove_waiter(&self.steer_waiters);
                    Err(AgentError::new(
                        ErrorCode::Closed,
                        "CLI agent closed before acknowledging steer",
                    ))
                }
                Err(_) => {
                    remove_waiter(&self.steer_waiters);
                    Err(AgentError::new(
                        ErrorCode::TaskTimeout,
                        format!(
                            "CLI agent did not acknowledge steer within {}s",
                            STEER_ACK_WAIT.as_secs()
                        ),
                    ))
                }
            }
        })
    }

    fn shutdown(&self) -> BoxFuture<'_, Result<(), AgentError>> {
        Box::pin(async move {
            *self.interrupt_deadline.lock().unwrap() = None;
            if let Some(turn) = self.turn.lock().unwrap().clone() {
                *self.interrupt_requested.lock().unwrap() = Some(turn);
            }
            {
                let mut child = self.child.lock().await;
                if let Some(owned) = child.as_mut() {
                    let _ = owned.start_kill();
                    match tokio::time::timeout(SHUTDOWN_WAIT, owned.wait()).await {
                        Ok(Ok(_)) => {}
                        Ok(Err(error)) => {
                            return Err(protocol_error(format!(
                                "CLI process cleanup failed: {error}"
                            )));
                        }
                        Err(_) => {
                            return Err(protocol_error("CLI agent did not exit after termination"));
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
            self.cleanup_prompt_file();
            if let Some(path) = self.exit_status_file.lock().unwrap().take() {
                let _ = std::fs::remove_file(path);
            }
            Ok(())
        })
    }

    fn reported_identity(&self) -> BoxFuture<'_, Option<IdentityReport>> {
        Box::pin(async move {
            let state = self.state.lock().unwrap();
            if state.model.is_some() || state.provider.is_some() {
                Some(IdentityReport {
                    model: state.model.clone(),
                    provider: state.provider.clone(),
                    reasoning_effort: None,
                    source: "cli.output".into(),
                })
            } else {
                None
            }
        })
    }

    fn native_session_id(&self) -> BoxFuture<'_, Option<String>> {
        Box::pin(async move { self.state.lock().unwrap().native_session_id.clone() })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn byte_lines_split_only_on_lf_and_keep_unicode_separators() {
        let mut lines = ByteLines::new(1024);
        let mut out = lines.feed("{\"t\":\"a\u{2028}b\"}\n{\"x\":1}\r\npar".as_bytes());
        out.extend(lines.feed(b"tial"));
        let decoded: Vec<String> = out
            .into_iter()
            .map(|l| String::from_utf8(l.unwrap()).unwrap())
            .collect();
        assert_eq!(decoded, vec!["{\"t\":\"a\u{2028}b\"}", "{\"x\":1}"]);
        assert_eq!(lines.take_partial(), b"partial");
    }

    #[test]
    fn exit_code_names_map_to_specific_error_codes() {
        assert_eq!(
            map_error_code_text("session_not_found"),
            ErrorCode::SessionNotFound
        );
        assert_eq!(map_error_code_text("rate_limited"), ErrorCode::RateLimited);
        assert_eq!(map_error_code_text("unknown_thing"), ErrorCode::Adapter);
        let (code, outcome, _) = map_exit_code_name("cancelled");
        assert!(code.is_none());
        assert_eq!(outcome, Some(TurnOutcome::Cancelled));
    }
    fn filtered_adapter() -> CliAdapter {
        let raw = r#"
schema = 1
id = "filtered"
name = "Filtered CLI"
protocol = "cli"
command = "filtered"
[run]
args = ["run", "{{prompt}}"]
input = "arg"
[run.args_when]
model = ["--model", "{{model}}"]
[output]
format = "jsonl"
event = "$.type"
session_id = "$.session_id"
message = "$.text"
message_event = "finished"
error_event = "session_failed"
error_message = "$.error.message"
error_code = "$.error.code"
model = "$.model"
provider = "$.provider"
progress_events = ["session_started", "tool_call", "finished", "session_failed"]
[error_codes]
rate_limit = "rate_limited"
authentication = "auth_required"
"#;
        let manifest = manifest::parse_manifest(raw).unwrap();
        let (sender, events) = mpsc::unbounded_channel();
        CliAdapter {
            manifest,
            executable: PathBuf::from("/bin/true"),
            options: RunOptions::default(),
            child: AsyncMutex::new(None),
            events: AsyncMutex::new(events),
            sender,
            reader: Mutex::new(None),
            stderr_task: Mutex::new(None),
            stderr_tail: std::sync::Arc::new(Mutex::new(StderrTail { bytes: Vec::new() })),
            thread: Mutex::new(None),
            cwd: Mutex::new(None),
            turn: Mutex::new(None),
            resume_next: Mutex::new(false),
            interrupt_requested: Mutex::new(None),
            interrupt_graceful: Mutex::new(false),
            interrupt_deadline: Mutex::new(None),
            cancel_notify: std::sync::Arc::new(Notify::new()),
            active_cancel_signal: Mutex::new(None),
            state: Mutex::new(CliTurnState::default()),
            prompt_file: Mutex::new(None),
            exit_status_file: Mutex::new(None),
            session_dir: PathBuf::from("/tmp"),
            stdin: Arc::new(AsyncMutex::new(None)),
            approvals: None,
            control: None,
            steer_waiters: Arc::new(Mutex::new(Vec::new())),
        }
    }

    #[tokio::test]
    async fn control_channel_steer_writes_the_structured_line_and_reads_acks() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("controlled.sh");
        let seen = dir.path().join("steer.seen");
        let body = r#"#!/bin/sh
IFS= read -r line
printf '%s' "$line" > '@SEEN@'
steer_id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
printf '{"type":"steer_queued","id":"%s","text_len":9}\n' "$steer_id"
printf '{"type":"steer_delivered","id":"%s","text_len":9}\n' "$steer_id"
printf '%s\n' '{"type":"session_started","session_id":"native-ctl"}'
printf '%s\n' '{"type":"finished","text":"STEERED"}'
exit 0
"#
        .replace("@SEEN@", &seen.display().to_string());
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let raw = r#"
schema = 1
id = "controlled"
name = "Controlled CLI"
protocol = "cli"
command = "controlled"
[run]
args = ["--task-file", "{{prompt_file}}", "--control-channel", "jsonl"]
input = "arg"
[output]
format = "jsonl"
event = "$.type"
session_id = "$.session_id"
message = "$.text"
message_event = "finished"
progress_events = ["session_started", "steer_queued", "steer_delivered", "finished"]
[control]
channel = "stdin_jsonl"
steer_event = "steer"
[capabilities]
steer = true
"#;
        let manifest = manifest::parse_manifest(raw).unwrap();
        let descriptor = AgentDescriptor {
            id: "controlled".into(),
            name: "Controlled".into(),
            permissions: vec![PermissionMode::ReadOnly],
            supports_continuation: true,
            supports_cancel: true,
            capabilities: AgentCapabilities {
                steer: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let factory = CliRunnerFactory::new(manifest, script, descriptor);
        let options = RunOptions {
            agent_id: "controlled".into(),
            task_id: "task-steer".into(),
            cwd: dir.path().to_path_buf(),
            session_dir: dir.path().join("session"),
            permission: PermissionMode::ReadOnly,
            ..Default::default()
        };
        let adapter = factory.connect_with(&options).await.unwrap();
        let thread = adapter.start_thread(dir.path()).await.unwrap();
        let turn = adapter.start_turn(&thread, "do work").await.unwrap();
        adapter.steer(&thread, &turn, "add boundary").await.unwrap();
        let mut kinds = Vec::new();
        let outcome = loop {
            match adapter.next_event().await.unwrap() {
                AdapterEvent::Progress { kind, .. } => kinds.push(kind),
                AdapterEvent::TurnFinished {
                    outcome,
                    final_answer,
                    error,
                    ..
                } => {
                    assert!(error.is_none(), "{error:?}");
                    assert_eq!(final_answer.as_deref(), Some("STEERED"));
                    break outcome;
                }
                AdapterEvent::ProcessExited { message } => panic!("exited: {message}"),
            }
        };
        assert_eq!(outcome, TurnOutcome::Completed);
        assert!(kinds.contains(&"cli.steer_queued".to_string()), "{kinds:?}");
        assert!(
            kinds.contains(&"cli.steer_delivered".to_string()),
            "{kinds:?}"
        );
        let sent: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(&seen).unwrap()).unwrap();
        assert_eq!(sent["type"], "steer");
        assert_eq!(sent["text"], "add boundary");
        assert!(!sent["id"].as_str().unwrap_or("").is_empty());
        adapter.shutdown().await.unwrap();

        // A manifest without [control] refuses native steer explicitly.
        let plain = filtered_adapter();
        let err = plain
            .steer("thread", "turn", "add boundary")
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::UnsupportedCapability);
    }

    #[tokio::test]
    async fn control_channel_steer_rejection_is_returned_to_the_caller() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("reject.sh");
        let body = r#"#!/bin/sh
IFS= read -r line
steer_id=$(printf '%s' "$line" | sed -n 's/.*"id":"\([^"]*\)".*/\1/p')
printf '{"type":"steer_rejected","id":"%s","reason":"turn input admission is closed"}\n' "$steer_id"
printf '%s\n' '{"type":"session_started","session_id":"native-rej"}'
printf '%s\n' '{"type":"finished","text":"DONE"}'
exit 0
"#;
        std::fs::write(&script, body).unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
        let raw = r#"
schema = 1
id = "controlled"
name = "Controlled CLI"
protocol = "cli"
command = "controlled"
[run]
args = ["--task-file", "{{prompt_file}}", "--control-channel", "jsonl"]
input = "arg"
[output]
format = "jsonl"
event = "$.type"
session_id = "$.session_id"
message = "$.text"
message_event = "finished"
progress_events = ["session_started", "steer_queued", "steer_delivered", "steer_rejected", "finished"]
[control]
channel = "stdin_jsonl"
steer_event = "steer"
[capabilities]
steer = true
"#;
        let manifest = manifest::parse_manifest(raw).unwrap();
        let descriptor = AgentDescriptor {
            id: "controlled".into(),
            name: "Controlled".into(),
            permissions: vec![PermissionMode::ReadOnly],
            supports_continuation: true,
            supports_cancel: true,
            capabilities: AgentCapabilities {
                steer: true,
                ..Default::default()
            },
            ..Default::default()
        };
        let factory = CliRunnerFactory::new(manifest, script, descriptor);
        let options = RunOptions {
            agent_id: "controlled".into(),
            task_id: "task-steer-reject".into(),
            cwd: dir.path().to_path_buf(),
            session_dir: dir.path().join("session"),
            permission: PermissionMode::ReadOnly,
            ..Default::default()
        };
        let adapter = factory.connect_with(&options).await.unwrap();
        let thread = adapter.start_thread(dir.path()).await.unwrap();
        let turn = adapter.start_turn(&thread, "do work").await.unwrap();
        let err = adapter
            .steer(&thread, &turn, "late boundary")
            .await
            .unwrap_err();
        assert_eq!(err.code, ErrorCode::InvalidRequest, "{err:?}");
        assert!(err.message.contains("admission is closed"), "{err:?}");
        adapter.shutdown().await.unwrap();
    }

    #[test]
    fn filtered_jsonl_emits_selected_progress_and_final_message() {
        let adapter = filtered_adapter();
        let mut state = CliTurnState::default();
        let started = adapter
            .handle_line(
                br#"{"type":"session_started","session_id":"native-1","model":"bigmodel/glm-5.3","provider":"bigmodel"}"#,
                &mut state,
            )
            .unwrap();
        assert_eq!(started.kind, "cli.session_started");
        assert_eq!(started.message, "[session_started]");
        assert_eq!(state.native_session_id.as_deref(), Some("native-1"));
        assert_eq!(state.model.as_deref(), Some("bigmodel/glm-5.3"));
        assert_eq!(state.provider.as_deref(), Some("bigmodel"));

        let tool = adapter
            .handle_line(br#"{"type":"tool_call","tool":"read"}"#, &mut state)
            .unwrap();
        assert_eq!(tool.kind, "cli.tool_call");
        assert_eq!(tool.message, "[tool_call]");

        // Reasoning deltas are parsed but produce no Gateway progress event.
        assert!(adapter
            .handle_line(
                br#"{"type":"reasoning_delta","delta":"thinking"}"#,
                &mut state
            )
            .is_none());
        assert!(state.text.is_empty());

        let finished = adapter
            .handle_line(br#"{"type":"finished","text":"FINAL ANSWER"}"#, &mut state)
            .unwrap();
        assert_eq!(finished.kind, "message.delta");
        assert_eq!(finished.message, "FINAL ANSWER");
        assert_eq!(state.text, "FINAL ANSWER");

        let failed = adapter
            .handle_line(
                br#"{"type":"session_failed","error":{"code":"rate_limit","message":"busy"}}"#,
                &mut state,
            )
            .unwrap();
        assert_eq!(failed.kind, "cli.session_failed");
        assert!(state.error_seen);
        let error = state.error.as_ref().unwrap();
        assert_eq!(error.code, ErrorCode::RateLimited);
        assert_eq!(error.message, "busy");
    }
}
