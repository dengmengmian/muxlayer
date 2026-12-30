//! Desktop management layer for the existing Agent Gateway.
//!
//! This module only discovers CLIs, reads/writes the existing Agent Gateway
//! settings, talks to the existing local IPC service, and manages the official
//! CodeLeveler / Pi MCP configuration entries. It does not implement a second
//! task manager or execute coding agents itself.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use crate::agent_gateway::{
    discovery, ipc, settings,
    settings::{CLAUDE_BIN_KEY, CODEX_BIN_KEY},
    store, AgentError, AgentEventRecord, ApprovalRequestRecord, ChangesReport, PermissionMode,
    StatusQuery, TaskEvent, TaskPage, TaskQuery, TaskRecord, TaskState, TaskTreeResponse,
    WorkspaceMode,
};
use crate::errors::{codes, AppError};
use crate::security::redaction::redact_text;

pub use crate::agent_gateway::registry::{
    ManifestImportResult, ManifestValidation, RegistryRefreshReport,
};
pub use crate::agent_gateway::AgentDescriptor;
pub use crate::host_integration::{HostSetupOutcome, HostVerification};

pub const MCP_SERVER_NAME: &str = "muxlayer";
pub const SERVE_BIN_SETTING: &str = "agent_gateway.serve_bin";
const VERSION_TIMEOUT: Duration = Duration::from_secs(6);
const SERVICE_START_TIMEOUT: Duration = Duration::from_secs(20);
const TEST_TIMEOUT: Duration = Duration::from_secs(180);

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AgentGatewayCliStatus {
    pub installed: bool,
    pub path: Option<String>,
    pub version: Option<String>,
    pub detection: String,
    pub error: Option<String>,
    pub install_hint: String,
    pub download_url: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AgentGatewayAgentStatus {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub executable: Option<String>,
    pub version: Option<String>,
    pub state: String,
    pub available: bool,
    pub auth_state: String,
    pub auth_detail: String,
    pub source: String,
    pub model: Option<String>,
    pub config_path: Option<String>,
    pub configured_path: Option<String>,
    pub detection: String,
    pub warnings: Vec<String>,
    pub error: Option<String>,
    // ---- R0 动态 Registry 字段 ----
    pub aliases: Vec<String>,
    pub description: String,
    pub protocol: String,
    pub adapter: String,
    pub discovery_status: String,
    pub enabled: bool,
    pub trusted: bool,
    pub capabilities: Vec<String>,
    pub registry_source: String,
    pub profiles: Vec<crate::agent_gateway::AgentProfileSummary>,
    pub website: Option<String>,
    pub install_hint: Option<String>,
    pub icon: Option<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AgentGatewayServiceAgent {
    pub id: String,
    pub name: String,
    pub permissions: Vec<String>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AgentGatewayServiceStatus {
    pub installed: bool,
    pub cli_path: Option<String>,
    pub cli_version: Option<String>,
    pub data_dir: String,
    pub running: bool,
    pub service_version: Option<String>,
    pub running_tasks: Vec<String>,
    pub agents: Vec<AgentGatewayServiceAgent>,
    pub last_error: Option<String>,
    pub error: Option<String>,
    pub install_hint: String,
    pub download_url: String,
}

/// 停止或重启的结果。正常停止遇到任务在跑时不停，`stopped` 为假，由调用方决定要不要强制。
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AgentGatewayStopOutcome {
    pub stopped: bool,
    /// 没停时是仍在运行的任务，强制停止时是被中断的任务。
    pub running_task_count: u32,
    pub running_task_ids: Vec<String>,
    pub status: AgentGatewayServiceStatus,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AgentGatewayTaskList {
    pub page: TaskPage,
    pub service_running: bool,
}

/// 一条任务的完整记录。
#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AgentGatewayTaskDetail {
    pub task_id: String,
    pub session_id: String,
    pub state: TaskState,
    pub prompt: String,
    pub final_answer: Option<String>,
    pub error: Option<AgentError>,
    pub cancel_requested: bool,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub timeout_secs: Option<u32>,
    #[serde(default)]
    pub permission: PermissionMode,
    #[serde(default)]
    pub root_task_id: Option<String>,
    #[serde(default)]
    pub parent_task_id: Option<String>,
    #[serde(default)]
    pub delegation_depth: u32,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub workspace_mode: WorkspaceMode,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub worktree_branch: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub changes: Option<ChangesReport>,
    #[serde(default)]
    pub events: Vec<TaskEvent>,
}

impl From<TaskRecord> for AgentGatewayTaskDetail {
    fn from(task: TaskRecord) -> Self {
        Self {
            task_id: task.task_id,
            session_id: task.session_id,
            state: task.state,
            prompt: task.prompt,
            final_answer: task.final_answer,
            error: task.error,
            cancel_requested: task.cancel_requested,
            created_at: task.created_at,
            started_at: task.started_at,
            finished_at: task.finished_at,
            timeout_secs: task.timeout_secs.map(|secs| secs as u32),
            permission: task.permission,
            root_task_id: task.root_task_id,
            parent_task_id: task.parent_task_id,
            delegation_depth: task.delegation_depth,
            workspace_id: task.workspace_id,
            workspace_mode: task.workspace_mode,
            worktree_path: task.worktree_path,
            worktree_branch: task.worktree_branch,
            model: task.model,
            provider: task.provider,
            changes: task.changes,
            events: task.events,
        }
    }
}

/// Desktop 新建任务表单。
#[derive(Debug, Clone, Deserialize, specta::Type)]
pub struct AgentGatewayRunRequest {
    pub agent: String,
    pub cwd: String,
    pub prompt: String,
    pub permission: String,
    #[serde(default)]
    pub workspace_mode: Option<String>,
    #[serde(default)]
    pub profile: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AgentGatewaySteerResult {
    pub control_id: String,
    pub task_id: String,
    pub status: String,
    pub native_steer: bool,
    pub message: String,
    pub queued_followups: u32,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AgentGatewayEvents {
    pub events: Vec<AgentEventRecord>,
    pub next_seq: u64,
    pub terminal: bool,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AgentGatewayOverview {
    pub cli: AgentGatewayCliStatus,
    pub data_dir: String,
    pub agents: Vec<AgentGatewayAgentStatus>,
    pub service: AgentGatewayServiceStatus,
    pub clients: Vec<AgentGatewayClientStatus>,
    pub hosts: Vec<crate::host_integration::HostIntegrationStatus>,
    pub registry_errors: Vec<crate::agent_gateway::registry::RegistryErrorInfo>,
    pub registry_revision: Option<u64>,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AgentGatewayClientStatus {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub version: Option<String>,
    pub executable: Option<String>,
    pub config_path: String,
    pub config_exists: bool,
    pub mcp_name: String,
    pub config_status: String,
    pub configured: bool,
    pub managed: bool,
    pub matching: bool,
    pub command: Option<String>,
    pub args: Vec<String>,
    pub copy_command: String,
    pub copy_args: Vec<String>,
    pub copy_json: String,
    pub copy_toml: String,
    pub compatibility: String,
    pub requires_upgrade: bool,
    pub warning: Option<String>,
    pub error: Option<String>,
    pub live_status_available: bool,
    pub live_status_note: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AgentGatewayPathResult {
    pub status: AgentGatewayAgentStatus,
    pub requires_service_restart: bool,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AgentGatewayMcpCopy {
    pub name: String,
    pub command: String,
    pub args: Vec<String>,
    pub json: String,
    pub toml: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AgentGatewayMcpResult {
    pub status: AgentGatewayClientStatus,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, specta::Type)]
pub struct AgentGatewayTestResult {
    pub success: bool,
    pub agent: String,
    pub state: String,
    pub task_id: Option<String>,
    pub session_id: Option<String>,
    pub final_answer: Option<String>,
    pub error: Option<String>,
    /// 没通过时必有值。
    pub failure: Option<AgentTestFailure>,
    pub duration_ms: u64,
    pub started_service: bool,
}

/// 连接测试没通过的原因，给界面选文案用，不用去认错误文本。
#[derive(Debug, Clone, Copy, Serialize, specta::Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AgentTestFailure {
    TimedOut,
    /// 跑完了，但回答不是要求的内容。
    UnexpectedAnswer,
    AgentFailed,
    Cancelled,
    Interrupted,
}

/// 没通过的原因。通过时返回空。
fn test_failure(
    state: &str,
    final_answer: Option<&str>,
    error: Option<&AgentError>,
) -> Option<AgentTestFailure> {
    if error.is_some_and(|error| error.timed_out) {
        return Some(AgentTestFailure::TimedOut);
    }
    match state {
        "completed" if final_answer.is_some_and(|answer| answer.contains("AGENTGATE_OK")) => None,
        "completed" => Some(AgentTestFailure::UnexpectedAnswer),
        "cancelled" => Some(AgentTestFailure::Cancelled),
        "interrupted" => Some(AgentTestFailure::Interrupted),
        _ => Some(AgentTestFailure::AgentFailed),
    }
}

#[derive(Debug, Clone)]
pub(crate) struct CliProbe {
    installed: bool,
    pub(crate) path: Option<PathBuf>,
    version: Option<String>,
    detection: String,
    error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct McpEntry {
    command: String,
    args: Vec<String>,
}

fn internal(message: impl Into<String>) -> AppError {
    AppError::internal(message)
}

fn agent_error(error: AgentError) -> AppError {
    AppError::new(format!("{:?}", error.code), error.message)
}

pub fn data_dir() -> Result<PathBuf, AppError> {
    if let Some(path) = crate::compat::env_value("MUXLAYER_DB_PATH", "AGENTGATE_DB_PATH") {
        if !path.trim().is_empty() {
            return Ok(PathBuf::from(path));
        }
    }
    Ok(crate::compat::default_cli_data_dir(
        &crate::fsutil::home_dir()?,
    ))
}

pub fn install_hint() -> String {
    "Agent Gateway CLI is not installed. Download the agentgate-serve tarball for this Mac from the official Releases page, extract it, and place agentgate-serve on PATH or set its path in Settings.".to_string()
}

pub const DOWNLOAD_URL: &str = "https://github.com/dengmengmian/muxlayer/releases";

/// Node-based CLIs installed by nvm live next to their `node` binary and use
/// `#!/usr/bin/env node`. Add the program's own directory to the child PATH so
/// Finder-launched Desktop can execute them without changing the global PATH.
fn path_with_program_dir(program: &Path, base: Option<&OsStr>) -> OsString {
    let mut dirs = Vec::new();
    if let Some(parent) = program.parent() {
        dirs.push(parent.to_path_buf());
    }
    if let Some(base) = base {
        dirs.extend(std::env::split_paths(base));
    }
    std::env::join_paths(dirs).unwrap_or_else(|_| base.unwrap_or_default().to_os_string())
}

fn apply_program_path(command: &mut tokio::process::Command, program: &Path) {
    let base = std::env::var_os("PATH");
    command.env("PATH", path_with_program_dir(program, base.as_deref()));
}

async fn run_capture(
    program: &Path,
    args: &[&str],
    timeout: Duration,
) -> Result<std::process::Output, String> {
    let mut command = tokio::process::Command::new(program);
    apply_program_path(&mut command, program);
    command.args(args).stdin(Stdio::null()).kill_on_drop(true);
    match tokio::time::timeout(timeout, command.output()).await {
        Ok(Ok(output)) => Ok(output),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err(format!("{} timed out", program.display())),
    }
}

fn text(output: &std::process::Output) -> String {
    let mut value = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
    if value.is_empty() {
        value = stderr;
    }
    value
}

fn detection_source(configured: bool, env_key: &str, path: &Path, binary: &str) -> String {
    if configured {
        return "manual".into();
    }
    if std::env::var_os(env_key).is_some_and(|value| !value.is_empty()) {
        return "env".into();
    }
    if let Some(path_env) = std::env::var_os("PATH") {
        if std::env::split_paths(&path_env).any(|dir| dir.join(binary) == path) {
            return "path".into();
        }
    }
    "common".into()
}

async fn probe_cli(
    binary: &str,
    explicit: Option<&Path>,
    env_key: &str,
    version_prefix: &str,
) -> CliProbe {
    probe_cli_with_extra(binary, explicit, env_key, version_prefix, None).await
}

async fn probe_cli_with_extra(
    binary: &str,
    explicit: Option<&Path>,
    env_key: &str,
    version_prefix: &str,
    extra: Option<PathBuf>,
) -> CliProbe {
    let configured = explicit.is_some();
    let mut candidates = discovery::candidate_paths(explicit, Some(env_key), binary);
    if explicit.is_none() {
        if let Some(extra) = extra.as_ref() {
            if !candidates.contains(extra) {
                candidates.push(extra.clone());
            }
        }
    }
    let mut first_existing = None;
    let mut last_error = None;
    for path in candidates {
        if discovery::is_app_bundle(&path) {
            continue;
        }
        if !path.is_file() {
            if explicit.is_some() {
                last_error = Some(format!(
                    "configured path does not exist: {}",
                    path.display()
                ));
            }
            continue;
        }
        first_existing.get_or_insert_with(|| path.clone());
        match run_capture(&path, &["--version"], VERSION_TIMEOUT).await {
            Ok(output) if output.status.success() => {
                let version = text(&output);
                if version.starts_with(version_prefix) || version.contains(version_prefix) {
                    let detection = if extra.as_deref() == Some(path.as_path()) {
                        "bundled".to_string()
                    } else {
                        detection_source(configured, env_key, &path, binary)
                    };
                    return CliProbe {
                        installed: true,
                        path: Some(path.clone()),
                        version: Some(version),
                        detection,
                        error: None,
                    };
                }
                last_error = Some(format!(
                    "{} did not report the expected version",
                    path.display()
                ));
            }
            Ok(output) => {
                last_error = Some(format!(
                    "{} --version failed: {}",
                    path.display(),
                    text(&output)
                ));
            }
            Err(error) => last_error = Some(format!("{}: {error}", path.display())),
        }
        if explicit.is_some() {
            break;
        }
    }
    CliProbe {
        installed: first_existing.is_some(),
        path: first_existing,
        version: None,
        detection: if configured { "manual" } else { "auto" }.into(),
        error: Some(last_error.unwrap_or_else(|| format!("{binary} was not found on PATH"))),
    }
}

pub(crate) async fn probe_serve(explicit: Option<&Path>) -> CliProbe {
    probe_cli_with_extra(
        "agentgate-serve",
        explicit,
        "AGENTGATE_SERVE_BIN",
        "agentgate ",
        crate::app::bundled_cli::managed_cli_path(),
    )
    .await
}

pub(crate) fn load_serve_setting(
    db: &crate::storage::db::DbPool,
) -> Result<Option<PathBuf>, AppError> {
    let conn = db
        .get()
        .map_err(|error| internal(format!("DB connection failed: {error}")))?;
    Ok(crate::storage::app_settings::get(&conn, SERVE_BIN_SETTING)?
        .filter(|value| !value.trim().is_empty())
        .map(PathBuf::from))
}

pub(crate) async fn save_serve_setting(
    db: &crate::storage::db::DbPool,
    path: Option<PathBuf>,
) -> Result<AgentGatewayCliStatus, AppError> {
    if let Some(ref path) = path {
        if !path.is_absolute() {
            return Err(AppError::new(
                codes::AGENT_GATEWAY_PATH_INVALID,
                "Agent Gateway CLI path must be absolute",
            ));
        }
        let probe = probe_serve(Some(path)).await;
        if probe.version.is_none() {
            return Err(AppError::new(
                codes::AGENT_GATEWAY_PATH_INVALID,
                probe
                    .error
                    .unwrap_or_else(|| "Agent Gateway CLI path is not executable".into()),
            ));
        }
    }
    let conn = db
        .get()
        .map_err(|error| internal(format!("DB connection failed: {error}")))?;
    let value = path
        .as_ref()
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_default();
    crate::storage::app_settings::set(&conn, SERVE_BIN_SETTING, &value)?;
    Ok(cli_status(&probe_serve(path.as_deref()).await))
}

fn cli_status(probe: &CliProbe) -> AgentGatewayCliStatus {
    AgentGatewayCliStatus {
        installed: probe.installed && probe.version.is_some(),
        path: probe.path.as_ref().map(|p| p.to_string_lossy().to_string()),
        version: probe.version.clone(),
        detection: probe.detection.clone(),
        error: probe.error.clone(),
        install_hint: install_hint(),
        download_url: DOWNLOAD_URL.into(),
    }
}

async fn codex_agent(
    configured: Option<PathBuf>,
    configured_path: Option<String>,
) -> AgentGatewayAgentStatus {
    let probe = probe_cli(
        "codex",
        configured.as_deref(),
        "AGENTGATE_CODEX_BIN",
        "codex-cli ",
    )
    .await;
    let mut status = AgentGatewayAgentStatus {
        id: "codex-native".into(),
        name: "Codex".into(),
        installed: probe.installed,
        executable: probe.path.as_ref().map(|p| p.to_string_lossy().to_string()),
        version: probe.version.clone(),
        state: if probe.version.is_some() {
            "available".into()
        } else if probe.installed {
            "not_executable".into()
        } else {
            "not_installed".into()
        },
        available: false,
        auth_state: "unknown".into(),
        auth_detail: String::new(),
        source: "Unknown".into(),
        model: None,
        config_path: None,
        configured_path,
        detection: probe.detection.clone(),
        warnings: Vec::new(),
        error: probe.error.clone(),
        aliases: Vec::new(),
        description: String::new(),
        protocol: "native".into(),
        adapter: String::new(),
        discovery_status: String::new(),
        enabled: true,
        trusted: true,
        capabilities: Vec::new(),
        registry_source: "bundled".into(),
        profiles: Vec::new(),
        website: None,
        install_hint: None,
        icon: None,
    };
    if probe.version.is_none() {
        return status;
    }
    let path = probe.path.as_ref().expect("version implies path");
    let login = match run_capture(path, &["login", "status"], VERSION_TIMEOUT).await {
        Ok(output) => codex_login(output.status.code(), &text(&output)),
        Err(_) => CodexLogin::Unknown,
    };
    let (auth_state, auth_detail) = match login {
        CodexLogin::LoggedIn => ("authenticated", "Logged in"),
        CodexLogin::LoggedOut => ("not_configured", "Not logged in"),
        CodexLogin::Unknown => ("unknown", ""),
    };
    status.auth_state = auth_state.into();
    status.auth_detail = auth_detail.into();
    if login == CodexLogin::Unknown {
        status.warnings.push(
            "Could not read `codex login status`; authentication state is unverified.".into(),
        );
    }
    if status.auth_state == "not_configured"
        && (std::env::var_os("OPENAI_API_KEY").is_some()
            || std::env::var_os("CODEX_API_KEY").is_some())
    {
        status.auth_state = "api_key".into();
        status.auth_detail = "API key is present in the environment".into();
    }
    let cfg = crate::tools::codex::detect();
    status.config_path = Some(cfg.config_path.clone());
    status.model = cfg.current_model.clone();
    let content = std::fs::read_to_string(&cfg.config_path).unwrap_or_default();
    let provider = cfg.current_provider.clone();
    let base_url = provider.as_deref().and_then(|name| {
        crate::tools::toml_merge::lookup_str(&content, &["model_providers", name, "base_url"])
    });
    if cfg.is_agentgate_active || cfg.has_agentgate {
        status.source = "MuxLayer Model Gateway".into();
        status.warnings.push(
            "Codex config currently points at MuxLayer Model Gateway; Agent Gateway uses its own native provider and is not affected."
                .into(),
        );
    } else if base_url
        .as_deref()
        .is_some_and(|url| url.contains("127.0.0.1") || url.contains("localhost"))
    {
        status.source = format!(
            "Local provider ({})",
            redact_text(&base_url.unwrap_or_default())
        );
    } else if let Some(provider) = provider {
        status.source = if provider.eq_ignore_ascii_case("openai") {
            "OpenAI Native".into()
        } else {
            format!("Codex provider: {provider}")
        };
    } else {
        status.source = "OpenAI Native".into();
    }
    if status.auth_state == "unknown" {
        status.warnings.push(
            "Authentication could not be verified; use Test connection to check a real request."
                .into(),
        );
    }
    let (state, available) = agent_auth_state(&status.auth_state);
    status.state = state.into();
    status.available = available;
    status
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CodexLogin {
    LoggedIn,
    LoggedOut,
    Unknown,
}

/// `codex login status` 用退出码表达结果：0 已登录，1 未登录。其它退出码（例如老版本
/// 没有这个子命令）说明不了登录状态。
///
/// 退出码是 0、首行却说没登录时不能当成已登录，按未登录处理。只往保守方向纠正，
/// 不会凭文字判定「已登录」。
fn codex_login(exit_code: Option<i32>, output: &str) -> CodexLogin {
    let denies = output.lines().next().is_some_and(|line| {
        line.trim()
            .to_ascii_lowercase()
            .starts_with("not logged in")
    });
    match exit_code {
        Some(0) if !denies => CodexLogin::LoggedIn,
        Some(0 | 1) => CodexLogin::LoggedOut,
        _ => CodexLogin::Unknown,
    }
}

/// `claude auth status` 输出 JSON。读不到 `loggedIn` 时返回空，不当成未登录。
fn claude_login(stdout: &[u8]) -> Option<(bool, Option<String>)> {
    let value: Value = serde_json::from_slice(stdout).ok()?;
    let method = value
        .get("authMethod")
        .and_then(Value::as_str)
        .map(str::to_string);
    Some((value.get("loggedIn")?.as_bool()?, method))
}

fn agent_auth_state(auth_state: &str) -> (&'static str, bool) {
    match auth_state {
        "not_configured" => ("not_configured", false),
        "unknown" => ("unverified", true),
        _ => ("available", true),
    }
}

fn claude_settings() -> (Option<String>, Option<String>, bool, Option<String>) {
    let path = crate::tools::claude_code::settings_path().ok();
    let content = path
        .as_ref()
        .and_then(|path| std::fs::read_to_string(path).ok())
        .unwrap_or_default();
    let doc: Value = serde_json::from_str(&content).unwrap_or(Value::Null);
    let env = doc.get("env").and_then(|v| v.as_object());
    let setting_model = doc
        .get("model")
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let env_model = env
        .and_then(|env| env.get("ANTHROPIC_MODEL"))
        .and_then(|v| v.as_str())
        .map(str::to_string);
    let base_url = env
        .and_then(|env| env.get("ANTHROPIC_BASE_URL"))
        .and_then(|v| v.as_str())
        .map(str::to_string)
        .or_else(|| std::env::var("ANTHROPIC_BASE_URL").ok());
    let token_present = env.is_some_and(|env| {
        env.get("ANTHROPIC_AUTH_TOKEN")
            .and_then(|v| v.as_str())
            .is_some_and(|v| !v.is_empty())
            || env
                .get("ANTHROPIC_API_KEY")
                .and_then(|v| v.as_str())
                .is_some_and(|v| !v.is_empty())
    }) || std::env::var_os("ANTHROPIC_AUTH_TOKEN").is_some()
        || std::env::var_os("ANTHROPIC_API_KEY").is_some();
    let model = env_model
        .or(setting_model)
        .or_else(|| std::env::var("ANTHROPIC_MODEL").ok());
    (
        model,
        base_url,
        token_present,
        path.map(|p| p.to_string_lossy().to_string()),
    )
}

async fn claude_agent(
    configured: Option<PathBuf>,
    configured_path: Option<String>,
) -> AgentGatewayAgentStatus {
    let probe = probe_cli(
        "claude",
        configured.as_deref(),
        "AGENTGATE_CLAUDE_BIN",
        "Claude Code",
    )
    .await;
    let (model, base_url, token_present, config_path) = claude_settings();
    let login = match probe.path.as_ref() {
        Some(path) => run_capture(path, &["auth", "status"], VERSION_TIMEOUT)
            .await
            .ok()
            .and_then(|output| claude_login(&output.stdout)),
        None => None,
    };
    let mut status = AgentGatewayAgentStatus {
        id: "claude-code".into(),
        name: "Claude Code".into(),
        installed: probe.installed,
        executable: probe.path.as_ref().map(|p| p.to_string_lossy().to_string()),
        version: probe.version.clone(),
        state: if probe.version.is_some() {
            "available".into()
        } else if probe.installed {
            "not_executable".into()
        } else {
            "not_installed".into()
        },
        available: false,
        auth_state: "unknown".into(),
        auth_detail: String::new(),
        source: "Unknown".into(),
        model,
        config_path,
        configured_path,
        detection: probe.detection.clone(),
        warnings: Vec::new(),
        error: probe.error.clone(),
        aliases: Vec::new(),
        description: String::new(),
        protocol: "native".into(),
        adapter: String::new(),
        discovery_status: String::new(),
        enabled: true,
        trusted: true,
        capabilities: Vec::new(),
        registry_source: "bundled".into(),
        profiles: Vec::new(),
        website: None,
        install_hint: None,
        icon: None,
    };
    if probe.version.is_none() {
        return status;
    }
    let logged_in = login.as_ref().is_some_and(|(logged_in, _)| *logged_in);
    let method = login.as_ref().and_then(|(_, method)| method.clone());
    if token_present {
        status.auth_state = "third_party_token".into();
        status.auth_detail = "Third-party Anthropic-compatible token/API key is configured".into();
    } else if logged_in {
        status.auth_state = "authenticated".into();
        status.auth_detail = method
            .map(|method| format!("Logged in ({method})"))
            .unwrap_or_else(|| "Logged in".into());
    } else if login.is_some() {
        status.auth_state = "not_configured".into();
        status.auth_detail = "No Claude Code login or third-party token was found".into();
    } else {
        status.warnings.push(
            "Could not read `claude auth status`; authentication state is unverified.".into(),
        );
    }
    // 地址里可能带账号密码，展示和诊断都不能带出去。
    let base_url = base_url.map(|url| redact_text(&url));
    status.source = match base_url.as_deref() {
        Some(url) if url.to_ascii_lowercase().contains("deepseek") => "DeepSeek".into(),
        Some(url) if url.contains("127.0.0.1") || url.contains("localhost") => {
            format!("MuxLayer Model Gateway / local ({url})")
        }
        Some(url) => format!("Third-party Anthropic endpoint ({url})"),
        None if logged_in => "Anthropic official".into(),
        None => "Unknown".into(),
    };
    if !logged_in && token_present {
        status.warnings.push(
            "No Anthropic subscription login; the configured third-party Claude Code model is used instead."
                .into(),
        );
    }
    if status.source == "Unknown" {
        status.warnings.push(
            "No model endpoint or login was found. Configure Claude Code or use Test connection."
                .into(),
        );
    }
    let (state, available) = agent_auth_state(&status.auth_state);
    status.state = state.into();
    status.available = available;
    status
}

fn registry_for_desktop(
    db_dir: &Path,
) -> Result<std::sync::Arc<crate::agent_gateway::RegistryRuntime>, AppError> {
    let store = ipc::open_store(db_dir).map_err(agent_error)?;
    crate::agent_gateway::RegistryRuntime::new(db_dir.to_path_buf(), store).map_err(agent_error)
}

fn status_from_descriptor(
    descriptor: &crate::agent_gateway::AgentDescriptor,
) -> AgentGatewayAgentStatus {
    let capabilities: Vec<String> = descriptor
        .capabilities
        .enabled_names()
        .into_iter()
        .map(str::to_string)
        .collect();
    let available = descriptor.capabilities.run
        && descriptor.capabilities.read_only
        && descriptor.enabled
        && descriptor.trusted
        && descriptor.installed
        && matches!(
            descriptor.discovery_status.as_str(),
            "available" | "degraded" | "auth_required"
        );
    let state = match descriptor.discovery_status.as_str() {
        "available" if !descriptor.enabled => "disabled",
        "available" if !descriptor.trusted => "untrusted",
        "available" => "available",
        "degraded" => "degraded",
        "auth_required" => "auth_required",
        "unsupported_version" => "unsupported_version",
        "unsupported_platform" => "unsupported_platform",
        "untrusted" => "untrusted",
        "disabled" => "disabled",
        "missing_dependency" => "missing_dependency",
        "not_installed" | "" => "not_installed",
        other => other,
    };
    AgentGatewayAgentStatus {
        id: descriptor.id.clone(),
        name: descriptor.name.clone(),
        installed: descriptor.installed,
        executable: descriptor.executable.clone(),
        version: descriptor.version.clone(),
        state: state.to_string(),
        available,
        auth_state: if descriptor.discovery_status == "auth_required" {
            "not_configured".into()
        } else {
            "unknown".into()
        },
        auth_detail: String::new(),
        source: format!("{} ({})", descriptor.protocol, descriptor.adapter),
        model: None,
        config_path: None,
        configured_path: None,
        detection: if descriptor.source == "bundled" {
            "auto".into()
        } else {
            descriptor.source.clone()
        },
        warnings: Vec::new(),
        error: descriptor.error.clone(),
        aliases: descriptor.aliases.clone(),
        description: descriptor.description.clone(),
        protocol: descriptor.protocol.clone(),
        adapter: descriptor.adapter.clone(),
        discovery_status: descriptor.discovery_status.clone(),
        enabled: descriptor.enabled,
        trusted: descriptor.trusted,
        capabilities,
        registry_source: descriptor.source.clone(),
        profiles: descriptor.profiles.clone(),
        website: descriptor.website.clone(),
        install_hint: descriptor.install_hint.clone(),
        icon: descriptor.icon.clone(),
    }
}

fn merge_descriptor_fields(
    status: &mut AgentGatewayAgentStatus,
    descriptor: &crate::agent_gateway::AgentDescriptor,
) {
    let mapped = status_from_descriptor(descriptor);
    status.id = descriptor.id.clone();
    status.name = descriptor.name.clone();
    status.aliases = descriptor.aliases.clone();
    status.description = descriptor.description.clone();
    status.protocol = descriptor.protocol.clone();
    status.adapter = descriptor.adapter.clone();
    status.discovery_status = descriptor.discovery_status.clone();
    status.enabled = descriptor.enabled;
    status.trusted = descriptor.trusted;
    status.capabilities = mapped.capabilities.clone();
    status.registry_source = descriptor.source.clone();
    status.profiles = descriptor.profiles.clone();
    status.website = descriptor.website.clone();
    status.install_hint = descriptor.install_hint.clone();
    status.icon = descriptor.icon.clone();
    status.executable = descriptor.executable.clone().or(status.executable.clone());
    status.version = descriptor.version.clone().or(status.version.clone());
    status.installed = descriptor.installed;
    status.available = mapped.available && status.auth_state != "not_configured";
    if !descriptor.enabled || !descriptor.trusted || !descriptor.installed {
        status.state = mapped.state;
        status.available = false;
    } else if status.discovery_status != "available" {
        status.state = mapped.state;
    }
    if status.error.is_none() {
        status.error = descriptor.error.clone();
    }
    if descriptor.source != "bundled" && status.detection == "auto" {
        status.detection = descriptor.source.clone();
    }
}

/// 动态 Registry 驱动的 Agent 检测（不再写死两个 Agent）。
/// Claude/Codex 保留认证/模型来源等丰富信息；其余 Agent 直接由 Registry 描述生成。
pub async fn detect_agents(
    db_dir: &Path,
    paths: &settings::AgentPaths,
) -> (
    Vec<AgentGatewayAgentStatus>,
    Vec<crate::agent_gateway::registry::RegistryErrorInfo>,
    Option<u64>,
) {
    let registry = match registry_for_desktop(db_dir) {
        Ok(registry) => registry,
        Err(error) => {
            return (
                vec![],
                vec![crate::agent_gateway::registry::RegistryErrorInfo {
                    code: "registry_error".into(),
                    source: "desktop".into(),
                    file: None,
                    field: String::new(),
                    message: error.message,
                }],
                None,
            )
        }
    };
    let _ = registry.refresh().await;
    let descriptors = registry.list();
    let errors = registry.errors();
    let revision = Some(registry.revision());
    let mut agents = Vec::new();
    let overrides = settings::load_agent_overrides(db_dir).unwrap_or_default();
    for descriptor in &descriptors {
        let mut status = match descriptor.id.as_str() {
            "codex" => {
                codex_agent(
                    paths.codex_bin.clone(),
                    paths
                        .codex_bin
                        .as_ref()
                        .map(|p| p.to_string_lossy().to_string()),
                )
                .await
            }
            "claude-code" => {
                claude_agent(
                    paths.claude_bin.clone(),
                    paths
                        .claude_bin
                        .as_ref()
                        .map(|p| p.to_string_lossy().to_string()),
                )
                .await
            }
            _ => {
                let mut status = status_from_descriptor(descriptor);
                if let Some(custom) = overrides.get(&descriptor.id) {
                    status.configured_path = Some(custom.to_string_lossy().to_string());
                    status.detection = "manual".into();
                }
                status
            }
        };
        if descriptor.id == "codex" || descriptor.id == "claude-code" {
            merge_descriptor_fields(&mut status, descriptor);
        }
        agents.push(status);
    }
    (agents, errors, revision)
}

fn format_service_log_line(line: &str) -> Option<String> {
    let trimmed = line.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Ok(value) = serde_json::from_str::<Value>(trimmed) {
        let level = value["level"].as_str().unwrap_or("LOG");
        let message = value["message"].as_str().unwrap_or(trimmed);
        return Some(format!("{level}: {message}").chars().take(300).collect());
    }
    Some(trimmed.chars().take(300).collect())
}

fn last_service_error(log: &Path) -> Option<String> {
    let content = std::fs::read_to_string(log).ok()?;
    let line = content
        .lines()
        .rev()
        .find(|line| line.contains("\"level\":\"ERROR\"") || line.contains("\"level\":\"WARN\""))?;
    format_service_log_line(line)
}

fn service_agents(value: &Value) -> Vec<AgentGatewayServiceAgent> {
    value["agents"]
        .as_array()
        .map(|agents| {
            agents
                .iter()
                .filter_map(|agent| {
                    Some(AgentGatewayServiceAgent {
                        id: agent["id"].as_str()?.to_string(),
                        name: agent["name"].as_str()?.to_string(),
                        permissions: agent["permissions"]
                            .as_array()
                            .map(|items| {
                                items
                                    .iter()
                                    .filter_map(|item| item.as_str().map(str::to_string))
                                    .collect()
                            })
                            .unwrap_or_default(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

async fn connect_service(db_dir: &Path) -> Result<ipc::IpcClient, AgentError> {
    ipc::IpcClient::connect(&ipc::ServicePaths::new(db_dir)).await
}

pub(crate) async fn service_status(db_dir: &Path, cli: &CliProbe) -> AgentGatewayServiceStatus {
    let paths = ipc::ServicePaths::new(db_dir);
    let mut status = AgentGatewayServiceStatus {
        installed: cli.version.is_some(),
        cli_path: cli.path.as_ref().map(|p| p.to_string_lossy().to_string()),
        cli_version: cli.version.clone(),
        data_dir: db_dir.to_string_lossy().to_string(),
        running: false,
        service_version: None,
        running_tasks: Vec::new(),
        agents: Vec::new(),
        last_error: last_service_error(&paths.log),
        error: None,
        install_hint: install_hint(),
        download_url: DOWNLOAD_URL.into(),
    };
    if !paths.socket.exists() || !paths.token.is_file() || !paths.is_live() {
        return status;
    }
    match tokio::time::timeout(Duration::from_secs(5), connect_service(db_dir)).await {
        Ok(Ok(mut client)) => match client.call("service_status", json!({})).await {
            Ok(Ok(value)) => {
                status.running = true;
                status.service_version = value["version"].as_str().map(str::to_string);
                status.running_tasks = value["running_task_ids"]
                    .as_array()
                    .map(|items| {
                        items
                            .iter()
                            .filter_map(|item| item.as_str().map(str::to_string))
                            .collect()
                    })
                    .unwrap_or_default();
                status.agents = service_agents(&value);
            }
            Ok(Err(error)) => status.error = Some(error.message),
            Err(error) => status.error = Some(error.message),
        },
        Ok(Err(error)) => {
            status.error = Some(format!("Agent Service is not reachable: {}", error.message))
        }
        Err(_) => status.error = Some("Agent Service connection timed out".into()),
    }
    status
}

pub(crate) async fn start_service(
    db_dir: &Path,
    cli: &CliProbe,
) -> Result<AgentGatewayServiceStatus, AppError> {
    let initial = service_status(db_dir, cli).await;
    if initial.running {
        return Ok(initial);
    }
    let Some(executable) = cli.path.as_ref().filter(|_| cli.version.is_some()) else {
        return Err(AppError::new(
            codes::AGENT_GATEWAY_CLI_NOT_FOUND,
            "Agent Gateway CLI is not installed",
        )
        .with_suggestion(install_hint()));
    };
    ipc::spawn_detached_service(db_dir, executable)
        .map_err(|error| AppError::new(codes::AGENT_GATEWAY_SERVICE_START_FAILED, error.message))?;
    let deadline = Instant::now() + SERVICE_START_TIMEOUT;
    while Instant::now() < deadline {
        if let Ok(Ok(mut client)) =
            tokio::time::timeout(Duration::from_secs(2), connect_service(db_dir)).await
        {
            if let Ok(Ok(_)) = client.call("service_status", json!({})).await {
                return Ok(service_status(db_dir, cli).await);
            }
        }
        tokio::time::sleep(Duration::from_millis(150)).await;
    }
    let status = service_status(db_dir, cli).await;
    Err(AppError::new(
        codes::AGENT_GATEWAY_SERVICE_START_FAILED,
        "Agent Service did not become ready",
    )
    .with_detail(status.last_error.unwrap_or_default())
    .with_suggestion("Check the Agent Service log and the installed agentgate-serve CLI."))
}

/// 停止服务。`force` 为假时，有任务在跑就不停。
pub(crate) async fn stop_service(
    db_dir: &Path,
    cli: &CliProbe,
    force: bool,
) -> Result<AgentGatewayStopOutcome, AppError> {
    let status = service_status(db_dir, cli).await;
    if !status.running {
        return Ok(stop_outcome(true, Vec::new(), status));
    }
    let mut client = connect_service(db_dir).await.map_err(agent_error)?;
    let can_check = supports(&mut client, ipc::FEATURE_STOP_IF_IDLE).await?;
    if !force && !can_check && !status.running_tasks.is_empty() {
        // 旧版本服务只会强制停止，只能先看一眼再决定，不能把判断交给它。
        return Ok(stop_outcome(false, status.running_tasks.clone(), status));
    }
    let params = if force || !can_check {
        json!({})
    } else {
        json!({ "only_if_idle": true })
    };
    let answer = call(&mut client, "service_shutdown", params).await?;
    if answer["stopping"] != true {
        let running = string_list(&answer["running_task_ids"]);
        return Ok(stop_outcome(
            false,
            running,
            service_status(db_dir, cli).await,
        ));
    }
    let deadline = Instant::now() + Duration::from_secs(15);
    while Instant::now() < deadline && ipc::ServicePaths::new(db_dir).socket.exists() {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    let after = service_status(db_dir, cli).await;
    if after.running {
        return Err(AppError::new(
            codes::AGENT_GATEWAY_SERVICE_STOP_FAILED,
            "Agent Service is still running after it was asked to stop",
        ));
    }
    let interrupted = if force {
        status.running_tasks
    } else {
        Vec::new()
    };
    Ok(stop_outcome(true, interrupted, after))
}

pub(crate) async fn restart_service(
    db_dir: &Path,
    cli: &CliProbe,
    force: bool,
) -> Result<AgentGatewayStopOutcome, AppError> {
    let stopped = stop_service(db_dir, cli, force).await?;
    if !stopped.stopped {
        return Ok(stopped);
    }
    Ok(AgentGatewayStopOutcome {
        status: start_service(db_dir, cli).await?,
        ..stopped
    })
}

fn stop_outcome(
    stopped: bool,
    running_task_ids: Vec<String>,
    status: AgentGatewayServiceStatus,
) -> AgentGatewayStopOutcome {
    AgentGatewayStopOutcome {
        stopped,
        running_task_count: running_task_ids.len() as u32,
        running_task_ids,
        status,
    }
}

async fn call(client: &mut ipc::IpcClient, method: &str, params: Value) -> Result<Value, AppError> {
    client
        .call(method, params)
        .await
        .and_then(|answer| answer)
        .map_err(agent_error)
}

async fn supports(client: &mut ipc::IpcClient, feature: &str) -> Result<bool, AppError> {
    let status = call(client, "service_status", json!({})).await?;
    Ok(string_list(&status["features"])
        .iter()
        .any(|item| item == feature))
}

fn string_list(value: &Value) -> Vec<String> {
    value
        .as_array()
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

/// 连得上就返回连接。服务没在跑返回空；在跑却连不上是错误，不能当成没在跑，
/// 否则正在执行的任务会被显示成已中断。
async fn running_client(db_dir: &Path) -> Result<Option<ipc::IpcClient>, AppError> {
    let paths = ipc::ServicePaths::new(db_dir);
    if !paths.socket.exists() || !paths.is_live() {
        return Ok(None);
    }
    tokio::time::timeout(Duration::from_secs(5), connect_service(db_dir))
        .await
        .map_err(|_| agent_error(AgentError::timeout("Agent Service connection timed out")))?
        .map(Some)
        .map_err(agent_error)
}

/// Ask a running Agent Service to reload its Registry after the Desktop
/// changed manifests, enabled/disabled an agent, or changed a path override.
/// No-op when the service is not running.
async fn sync_service_registry(db_dir: &Path) -> Result<(), AppError> {
    if let Some(mut client) = running_client(db_dir).await? {
        call(&mut client, "agent_registry_refresh", json!({})).await?;
    }
    Ok(())
}

fn task_database(db_dir: &Path) -> PathBuf {
    db_dir.join("agentgate.db")
}

/// 任务列表。服务在跑就问服务，没在跑就只读它的数据库。
pub(crate) async fn list_tasks(
    db_dir: &Path,
    query: TaskQuery,
) -> Result<AgentGatewayTaskList, AppError> {
    let client = running_client(db_dir).await?;
    let service_running = client.is_some();
    if let Some(mut client) = client {
        if supports(&mut client, ipc::FEATURE_TASK_LIST).await? {
            let answer = call(&mut client, "agent_tasks", json!(query)).await?;
            let page = serde_json::from_value(answer)
                .map_err(|error| internal(format!("Cannot read the task list: {error}")))?;
            return Ok(AgentGatewayTaskList {
                page,
                service_running,
            });
        }
    }
    let path = task_database(db_dir);
    let page =
        tokio::task::spawn_blocking(move || store::read_task_page(&path, &query, service_running))
            .await
            .map_err(|error| internal(error.to_string()))?
            .map_err(agent_error)?;
    Ok(AgentGatewayTaskList {
        page,
        service_running,
    })
}

/// 一条任务的完整记录，含提示词、回答和错误码。
pub(crate) async fn task_detail(
    db_dir: &Path,
    task_id: String,
) -> Result<AgentGatewayTaskDetail, AppError> {
    if let Some(mut client) = running_client(db_dir).await? {
        let query = StatusQuery {
            task_id,
            final_answer_offset: 0,
            final_answer_limit: None,
            events_offset: 0,
            events_limit: None,
        };
        let answer = call(&mut client, "agent_status", json!(query)).await?;
        return serde_json::from_value::<TaskRecord>(answer)
            .map(Into::into)
            .map_err(|error| internal(format!("Cannot read the task: {error}")));
    }
    let path = task_database(db_dir);
    let wanted = task_id.clone();
    tokio::task::spawn_blocking(move || store::read_task_record(&path, &wanted, false))
        .await
        .map_err(|error| internal(error.to_string()))?
        .map_err(agent_error)?
        .map(Into::into)
        .ok_or_else(|| AppError::not_found("agent task", &task_id))
}

/// 请求取消。返回的是提交取消后的状态，不一定已经结束。
pub(crate) async fn cancel_task(
    db_dir: &Path,
    task_id: &str,
) -> Result<AgentGatewayTaskDetail, AppError> {
    let mut client = running_client(db_dir).await?.ok_or_else(|| {
        AppError::new(
            codes::AGENT_GATEWAY_SERVICE_NOT_RUNNING,
            "Agent Service is not running, so there is no task to cancel",
        )
    })?;
    let answer = call(&mut client, "agent_cancel", json!({ "task_id": task_id })).await?;
    serde_json::from_value::<TaskRecord>(answer)
        .map(Into::into)
        .map_err(|error| internal(format!("Cannot read the task: {error}")))
}

async fn ensure_client(db_dir: &Path, cli: &CliProbe) -> Result<ipc::IpcClient, AppError> {
    if let Some(client) = running_client(db_dir).await? {
        return Ok(client);
    }
    let status = start_service(db_dir, cli).await?;
    if !status.running {
        return Err(AppError::new(
            codes::AGENT_GATEWAY_SERVICE_NOT_RUNNING,
            "Agent Service did not start",
        ));
    }
    connect_service(db_dir).await.map_err(agent_error)
}

/// Desktop 新建任务（只读或 workspace_write；可选隔离 Worktree）。
pub(crate) async fn run_task(
    db_dir: &Path,
    cli: &CliProbe,
    request: AgentGatewayRunRequest,
) -> Result<AgentGatewayTaskDetail, AppError> {
    if request.agent.trim().is_empty() {
        return Err(AppError::validation("agent is required"));
    }
    if request.prompt.trim().is_empty() {
        return Err(AppError::validation("prompt is required"));
    }
    let permission = request.permission.replace('-', "_");
    if !matches!(permission.as_str(), "read_only" | "workspace_write") {
        return Err(AppError::validation(
            "permission must be read_only or workspace_write",
        ));
    }
    let workspace_mode = request
        .workspace_mode
        .unwrap_or_else(|| "current".into())
        .replace('-', "_");
    if !matches!(workspace_mode.as_str(), "current" | "isolated_worktree") {
        return Err(AppError::validation(
            "workspace_mode must be current or isolated_worktree",
        ));
    }
    let cwd = std::fs::canonicalize(&request.cwd)
        .map_err(|e| AppError::validation(format!("invalid workspace path: {e}")))?;
    let mut client = ensure_client(db_dir, cli).await?;
    let mut params = json!({
        "agent": request.agent,
        "cwd": cwd.to_string_lossy(),
        "prompt": request.prompt,
        "permission": permission,
        "workspace_mode": workspace_mode,
        "caller": "desktop",
    });
    for (key, value) in [
        ("profile", request.profile),
        ("model", request.model),
        ("provider", request.provider),
        ("reasoning_effort", request.reasoning_effort),
    ] {
        if let Some(value) = value.filter(|v| !v.trim().is_empty()) {
            params[key] = json!(value);
        }
    }
    if let Some(secs) = request.timeout_secs {
        params["timeout_secs"] = json!(secs);
    }
    let answer = call(&mut client, "agent_run", params).await?;
    let task_id = answer["task_id"]
        .as_str()
        .ok_or_else(|| internal("agent_run did not return a task id"))?
        .to_string();
    drop(client);
    task_detail(db_dir, task_id).await
}

pub(crate) async fn continue_task(
    db_dir: &Path,
    cli: &CliProbe,
    session_id: String,
    prompt: String,
    permission: Option<String>,
) -> Result<AgentGatewayTaskDetail, AppError> {
    if prompt.trim().is_empty() {
        return Err(AppError::validation("prompt is required"));
    }
    let mut client = ensure_client(db_dir, cli).await?;
    let mut params = json!({
        "session_id": session_id,
        "prompt": prompt,
        "caller": "desktop",
    });
    if let Some(permission) = permission {
        let normalized = permission.replace('-', "_");
        if !matches!(normalized.as_str(), "read_only" | "workspace_write") {
            return Err(AppError::validation("invalid permission"));
        }
        params["permission"] = json!(normalized);
    }
    let answer = call(&mut client, "agent_continue", params).await?;
    let task_id = answer["task_id"]
        .as_str()
        .ok_or_else(|| internal("agent_continue did not return a task id"))?
        .to_string();
    drop(client);
    task_detail(db_dir, task_id).await
}

pub(crate) async fn steer_task(
    db_dir: &Path,
    cli: &CliProbe,
    task_id: String,
    prompt: String,
    mode: String,
) -> Result<AgentGatewaySteerResult, AppError> {
    if prompt.trim().is_empty() {
        return Err(AppError::validation("prompt is required"));
    }
    let mode = mode.replace('-', "_");
    if !matches!(mode.as_str(), "auto" | "steer" | "follow_up") {
        return Err(AppError::validation(
            "mode must be auto, steer or follow_up",
        ));
    }
    let mut client = ensure_client(db_dir, cli).await?;
    let answer = call(
        &mut client,
        "agent_steer",
        json!({"task_id": task_id, "prompt": prompt, "mode": mode}),
    )
    .await?;
    Ok(AgentGatewaySteerResult {
        control_id: answer["control_id"]
            .as_str()
            .unwrap_or_default()
            .to_string(),
        task_id: answer["task_id"].as_str().unwrap_or_default().to_string(),
        status: answer["status"].as_str().unwrap_or_default().to_string(),
        native_steer: answer["native_steer"].as_bool().unwrap_or(false),
        message: answer["message"].as_str().unwrap_or_default().to_string(),
        queued_followups: answer["queued_followups"].as_u64().unwrap_or(0) as u32,
    })
}

pub(crate) async fn list_approvals(
    db_dir: &Path,
    task_id: Option<String>,
    status: Option<String>,
) -> Result<Vec<ApprovalRequestRecord>, AppError> {
    if let Some(mut client) = running_client(db_dir).await? {
        let mut params = json!({});
        if let Some(task_id) = task_id.filter(|value| !value.trim().is_empty()) {
            params["task_id"] = json!(task_id);
        }
        if let Some(status) = status.filter(|value| !value.trim().is_empty()) {
            params["status"] = json!(status.replace('-', "_"));
        }
        let answer = call(&mut client, "agent_approvals", params).await?;
        return serde_json::from_value(answer["approvals"].clone())
            .map_err(|error| internal(format!("Cannot read approvals: {error}")));
    }
    // 服务未运行时读持久化历史（未决审批在服务重启时已过期）。
    let normalized_status = status.map(|value| value.replace('-', "_"));
    let store = ipc::open_store(db_dir).map_err(agent_error)?;
    let mut records = store.approvals().map_err(agent_error)?;
    records.retain(|record| {
        task_id
            .as_ref()
            .is_none_or(|task_id| task_id == &record.task_id)
            && normalized_status
                .as_ref()
                .is_none_or(|status| status_matches(&record.status, status))
    });
    records.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(records)
}

fn status_matches(status: &crate::agent_gateway::ApprovalStatus, raw: &str) -> bool {
    let value = match status {
        crate::agent_gateway::ApprovalStatus::Pending => "pending",
        crate::agent_gateway::ApprovalStatus::AllowedOnce => "allowed_once",
        crate::agent_gateway::ApprovalStatus::AllowedTask => "allowed_task",
        crate::agent_gateway::ApprovalStatus::Denied => "denied",
        crate::agent_gateway::ApprovalStatus::Cancelled => "cancelled",
        crate::agent_gateway::ApprovalStatus::Expired => "expired",
    };
    value == raw
}

pub(crate) async fn respond_approval(
    db_dir: &Path,
    cli: &CliProbe,
    approval_id: String,
    decision: String,
) -> Result<ApprovalRequestRecord, AppError> {
    let decision = decision.replace('-', "_");
    if !matches!(
        decision.as_str(),
        "allow_once" | "allow_within_task" | "allow_task" | "deny" | "cancel_task"
    ) {
        return Err(AppError::validation("invalid approval decision"));
    }
    let mut client = ensure_client(db_dir, cli).await?;
    let answer = call(
        &mut client,
        "agent_approval_respond",
        json!({
            "approval_id": approval_id,
            "decision": decision,
            "responder": "desktop",
        }),
    )
    .await?;
    serde_json::from_value(answer)
        .map_err(|error| internal(format!("Cannot read approval: {error}")))
}

pub(crate) async fn task_tree(
    db_dir: &Path,
    cli: &CliProbe,
    root_task_id: String,
) -> Result<TaskTreeResponse, AppError> {
    let mut client = ensure_client(db_dir, cli).await?;
    let answer = call(
        &mut client,
        "agent_task_tree",
        json!({"root_task_id": root_task_id}),
    )
    .await?;
    serde_json::from_value(answer)
        .map_err(|error| internal(format!("Cannot read task tree: {error}")))
}

pub(crate) async fn task_events(
    db_dir: &Path,
    cli: &CliProbe,
    task_id: String,
    after_seq: u64,
    limit: u32,
) -> Result<AgentGatewayEvents, AppError> {
    let mut client = ensure_client(db_dir, cli).await?;
    let answer = call(
        &mut client,
        "agent_events",
        json!({
            "task_id": task_id,
            "after_seq": after_seq,
            "limit": limit.clamp(1, 500),
            "wait_ms": 0,
        }),
    )
    .await?;
    let events: Vec<AgentEventRecord> = serde_json::from_value(answer["events"].clone())
        .map_err(|error| internal(format!("Cannot read events: {error}")))?;
    Ok(AgentGatewayEvents {
        events,
        next_seq: answer["next_seq"].as_u64().unwrap_or(after_seq),
        terminal: answer["terminal"].as_bool().unwrap_or(false),
    })
}

fn normalize_path(path: &Path) -> String {
    std::fs::canonicalize(path)
        .unwrap_or_else(|_| path.to_path_buf())
        .to_string_lossy()
        .to_string()
}

fn args_match(args: &[String], expected: &[String]) -> bool {
    args == expected
}

fn entry_managed(entry: &McpEntry) -> bool {
    let name = entry.command.rsplit(['/', '\\']).next().unwrap_or_default();
    (name == "agentgate-serve" || name == "agentgate-serve.exe")
        && args_match(&entry.args, &["mcp-agent".to_string()])
}

fn entry_matches(entry: &McpEntry, serve: Option<&Path>) -> bool {
    let command = Path::new(&entry.command);
    let expected = serve.map(normalize_path);
    let actual = normalize_path(command);
    let command_matches = match expected {
        Some(expected) => actual == expected,
        None => command
            .file_name()
            .is_some_and(|name| name == "agentgate-serve"),
    };
    command_matches && args_match(&entry.args, &["mcp-agent".to_string()])
}

fn codeleveler_entry(config: &Path, name: &str) -> Result<Option<McpEntry>, AppError> {
    if !config.exists() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(config).map_err(|error| {
        AppError::new(
            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
            format!("Cannot read CodeLeveler config: {error}"),
        )
    })?;
    let doc = content.parse::<toml_edit::DocumentMut>().map_err(|error| {
        AppError::new(
            codes::AGENT_GATEWAY_MCP_CONFLICT,
            format!("Cannot parse CodeLeveler config: {error}"),
        )
    })?;
    let Some(entries) = doc
        .get("mcp_servers")
        .and_then(|item| item.as_array_of_tables())
    else {
        return Ok(None);
    };
    for entry in entries {
        if entry.get("name").and_then(|item| item.as_str()) != Some(name) {
            continue;
        }
        let command = entry
            .get("command")
            .and_then(|item| item.as_str())
            .unwrap_or_default()
            .to_string();
        let args = entry
            .get("args")
            .and_then(|item| item.as_array())
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default();
        return Ok(Some(McpEntry { command, args }));
    }
    Ok(None)
}

fn pi_entry(config: &Path, name: &str) -> Result<Option<McpEntry>, AppError> {
    if !config.exists() {
        return Ok(None);
    }
    let content = std::fs::read_to_string(config).map_err(|error| {
        AppError::new(
            codes::AGENT_GATEWAY_MCP_WRITE_FAILED,
            format!("Cannot read Pi MCP config: {error}"),
        )
    })?;
    let value: Value = serde_json::from_str(&content).map_err(|error| {
        AppError::new(
            codes::AGENT_GATEWAY_MCP_CONFLICT,
            format!("Cannot parse Pi MCP config: {error}"),
        )
    })?;
    let Some(entry) = value
        .get("mcpServers")
        .and_then(|servers| servers.get(name))
    else {
        return Ok(None);
    };
    let command = entry
        .get("command")
        .and_then(|v| v.as_str())
        .unwrap_or_default()
        .to_string();
    let args = entry
        .get("args")
        .and_then(|v| v.as_array())
        .map(|items| {
            items
                .iter()
                .filter_map(|item| item.as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    Ok(Some(McpEntry { command, args }))
}

fn parse_semver(version: &str) -> Option<(u64, u64, u64)> {
    let token = version
        .split_whitespace()
        .next()
        .unwrap_or_default()
        .trim_start_matches('v');
    let mut parts = token.split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts
        .next()?
        .split(|c: char| !c.is_ascii_digit())
        .next()?
        .parse()
        .ok()?;
    Some((major, minor, patch))
}

fn codeleveler_compatibility(version: Option<&str>) -> (bool, String) {
    let Some(version) = version else {
        return (
            false,
            "Version could not be read; verify that the installed CodeLeveler contains the MCP isError fix (e4510fa)."
                .into(),
        );
    };
    match parse_semver(version) {
        Some((1, 0, patch)) if patch >= 18 => (
            false,
            "This source build is new enough to include the MCP isError fix. Confirm the formal release contains e4510fa."
                .into(),
        ),
        Some((1, 0, patch)) if patch <= 17 => (
            true,
            "This version predates the MCP isError fix (e4510fa). MCP errors may be shown as success; upgrade to a release containing the fix."
                .into(),
        ),
        _ => (
            false,
            "Version is not in the known 1.0.x range; verify that the installed release contains e4510fa before relying on MCP error propagation."
                .into(),
        ),
    }
}

fn client_config_path(id: &str) -> Result<PathBuf, AppError> {
    match id {
        "codeleveler" => crate::tools::codeleveler::config_path(),
        "pi" => Ok(crate::fsutil::home_dir()?.join(".pi/agent/mcp.json")),
        _ => Err(AppError::new(
            codes::AGENT_GATEWAY_AGENT_NOT_FOUND,
            format!("unknown MCP client: {id}"),
        )),
    }
}

fn copy_values(serve: Option<&Path>) -> (String, Vec<String>) {
    let command = serve
        .map(|path| path.to_string_lossy().to_string())
        .unwrap_or_else(|| "agentgate-serve".into());
    (command, vec!["mcp-agent".into()])
}

fn copy_payloads(id: &str, serve: Option<&Path>) -> (String, Vec<String>, String, Vec<String>) {
    let (command, args) = copy_values(serve);
    let json = serde_json::json!({
        "mcpServers": {
            MCP_SERVER_NAME: {
                "command": command,
                "args": args
            }
        }
    })
    .to_string();
    let toml = format!(
        "[[mcp_servers]]\nname = \"{}\"\ncommand = \"{}\"\nargs = [\"mcp-agent\"]\n",
        MCP_SERVER_NAME,
        command.replace('\\', "\\\\").replace('"', "\\\"")
    );
    let _ = id;
    (command, args, json, vec![toml])
}

fn client_status_from_parts(
    id: &str,
    name: &str,
    probe: &CliProbe,
    config_path: &Path,
    entry: Option<&McpEntry>,
    serve: Option<&Path>,
) -> AgentGatewayClientStatus {
    let (command, args, json, toml_values) = copy_payloads(id, serve);
    let managed = entry.is_some_and(entry_managed);
    let matching = entry.is_some_and(|entry| entry_matches(entry, serve));
    let configured = entry.is_some();
    let (requires_upgrade, compatibility) = if id == "codeleveler" {
        codeleveler_compatibility(probe.version.as_deref())
    } else {
        (
            false,
            "No known MCP compatibility issue for this client.".into(),
        )
    };
    let warning = if !probe.installed {
        Some(
            "Client CLI is not installed; MCP configuration cannot be changed from this page."
                .into(),
        )
    } else if entry.is_some() {
        if !matching && managed {
            Some(
                "This MuxLayer entry points to a different agentgate-serve path. Configure it again to use the current CLI, or remove it."
                    .into(),
            )
        } else if !matching {
            Some(format!(
                "An MCP server named `{}` already exists with a different command. Remove it in the client before configuring MuxLayer.",
                MCP_SERVER_NAME
            ))
        } else if requires_upgrade {
            Some(
                "Upgrade CodeLeveler to a release containing the MCP isError fix (e4510fa).".into(),
            )
        } else {
            None
        }
    } else if requires_upgrade {
        Some("Upgrade CodeLeveler to a release containing the MCP isError fix (e4510fa).".into())
    } else {
        None
    };
    let config_status = if !probe.installed {
        "not_installed"
    } else if probe.version.is_none() {
        "unavailable"
    } else if entry.is_none() {
        "not_configured"
    } else if matching {
        "configured"
    } else if managed {
        "stale"
    } else {
        "conflict"
    };
    AgentGatewayClientStatus {
        id: id.into(),
        name: name.into(),
        installed: probe.installed && probe.version.is_some(),
        version: probe.version.clone(),
        executable: probe.path.as_ref().map(|p| p.to_string_lossy().to_string()),
        config_path: config_path.to_string_lossy().to_string(),
        config_exists: config_path.exists(),
        mcp_name: MCP_SERVER_NAME.into(),
        config_status: config_status.into(),
        configured,
        managed,
        matching,
        command: entry.map(|e| e.command.clone()),
        args: entry.map(|e| e.args.clone()).unwrap_or_default(),
        copy_command: command,
        copy_args: args,
        copy_json: json,
        copy_toml: toml_values[0].clone(),
        compatibility,
        requires_upgrade,
        warning,
        error: probe.error.clone(),
        live_status_available: false,
        live_status_note:
            "Configuration presence is not an online status. Confirm the client connection inside the client."
                .into(),
    }
}

pub(crate) async fn detect_client(
    id: &str,
    serve: Option<&Path>,
) -> Result<AgentGatewayClientStatus, AppError> {
    match id {
        "codeleveler" => {
            let probe = probe_cli("leveler", None, "AGENTGATE_LEVELER_BIN", "1.").await;
            let config = crate::tools::codeleveler::config_path()?;
            let entry = codeleveler_entry(&config, MCP_SERVER_NAME)?;
            Ok(client_status_from_parts(
                "codeleveler",
                "CodeLeveler",
                &probe,
                &config,
                entry.as_ref(),
                serve,
            ))
        }
        "pi" => {
            let probe = probe_cli("pi", None, "AGENTGATE_PI_BIN", "1.").await;
            let config = client_config_path("pi")?;
            let entry = pi_entry(&config, MCP_SERVER_NAME)?;
            Ok(client_status_from_parts(
                "pi",
                "Pi Agent",
                &probe,
                &config,
                entry.as_ref(),
                serve,
            ))
        }
        _ => Err(AppError::new(
            codes::AGENT_GATEWAY_AGENT_NOT_FOUND,
            format!("unknown MCP client: {id}"),
        )),
    }
}

pub(crate) async fn detect_clients(serve: Option<&Path>) -> Vec<AgentGatewayClientStatus> {
    let mut clients = Vec::new();
    for id in ["codeleveler", "pi"] {
        match detect_client(id, serve).await {
            Ok(client) => clients.push(client),
            Err(error) => clients.push(AgentGatewayClientStatus {
                id: id.into(),
                name: if id == "pi" {
                    "Pi Agent"
                } else {
                    "CodeLeveler"
                }
                .into(),
                installed: false,
                version: None,
                executable: None,
                config_path: String::new(),
                config_exists: false,
                mcp_name: MCP_SERVER_NAME.into(),
                config_status: "error".into(),
                configured: false,
                managed: false,
                matching: false,
                command: None,
                args: Vec::new(),
                copy_command: "agentgate-serve".into(),
                copy_args: vec!["mcp-agent".into()],
                copy_json: String::new(),
                copy_toml: String::new(),
                compatibility: String::new(),
                requires_upgrade: false,
                warning: None,
                error: Some(error.message),
                live_status_available: false,
                live_status_note: String::new(),
            }),
        }
    }
    clients
}

/// Backwards-compatible Tauri command entry point. Host integration is owned by
/// `host_integration` (single write path with backups, atomic replace and
/// post-write verification); this wrapper only maps the result to the legacy
/// desktop status shape.
pub(crate) async fn configure_client(
    id: &str,
    serve: Option<&Path>,
    confirmed: bool,
) -> Result<AgentGatewayMcpResult, AppError> {
    if !confirmed {
        return Err(AppError::validation("User confirmation is required"));
    }
    let serve_path = resolve_serve_path(serve).await?;
    let home = crate::fsutil::home_dir()?;
    let data = data_dir()?;
    let outcome = crate::host_integration::setup_host(&home, &data, &serve_path, id, false).await?;
    let status = detect_client(id, Some(&serve_path)).await?;
    Ok(AgentGatewayMcpResult {
        status,
        message: outcome.message,
    })
}

pub(crate) async fn remove_client(
    id: &str,
    serve: Option<&Path>,
    confirmed: bool,
) -> Result<AgentGatewayMcpResult, AppError> {
    if !confirmed {
        return Err(AppError::validation("User confirmation is required"));
    }
    let serve_path = resolve_serve_path(serve).await?;
    let home = crate::fsutil::home_dir()?;
    let data = data_dir()?;
    let outcome =
        crate::host_integration::remove_host(&home, &data, &serve_path, id, false).await?;
    if !outcome.mcp_changed && !outcome.skill_changed && !outcome.warnings.is_empty() {
        return Err(AppError::new(
            codes::AGENT_GATEWAY_MCP_CONFLICT,
            format!(
                "{} MuxLayer entry was modified or is not managed by this app; refusing to remove it.",
                id
            ),
        ));
    }
    let status = detect_client(id, Some(&serve_path)).await?;
    Ok(AgentGatewayMcpResult {
        status,
        message: outcome.message,
    })
}

async fn resolve_serve_path(serve: Option<&Path>) -> Result<PathBuf, AppError> {
    let resolved = match serve {
        Some(path) => Some(path.to_path_buf()),
        None => probe_serve(None).await.path,
    };
    resolved.ok_or_else(|| {
        AppError::new(
            codes::AGENT_GATEWAY_CLI_NOT_FOUND,
            "Agent Gateway CLI is not installed",
        )
        .with_suggestion(install_hint())
    })
}

pub(crate) fn mcp_copy(id: &str, serve: Option<&Path>) -> Result<AgentGatewayMcpCopy, AppError> {
    let _ = id;
    let (command, args, json, toml_values) = copy_payloads(id, serve);
    Ok(AgentGatewayMcpCopy {
        name: MCP_SERVER_NAME.into(),
        command,
        args,
        json,
        toml: toml_values[0].clone(),
        note: "No tokens are included. Use the format supported by your MCP client.".into(),
    })
}

pub(crate) async fn test_agent(
    agent_id: &str,
    db_dir: &Path,
    cli: &CliProbe,
    confirmed: bool,
) -> Result<AgentGatewayTestResult, AppError> {
    if !confirmed {
        return Err(AppError::validation(
            "Confirm that the connection test may consume model usage",
        ));
    }
    {
        let registry = registry_for_desktop(db_dir)?;
        let _ = registry.refresh().await;
        registry.canonical_id(agent_id).map_err(|_| {
            AppError::new(
                codes::AGENT_GATEWAY_AGENT_NOT_FOUND,
                format!("unknown Agent: {agent_id}"),
            )
        })?;
    }
    let started_service = !service_status(db_dir, cli).await.running;
    if started_service {
        start_service(db_dir, cli).await?;
    }
    let started = Instant::now();
    let mut client = connect_service(db_dir).await.map_err(agent_error)?;
    let repo = std::env::temp_dir().join(format!(
        "muxlayer-agent-test-{}",
        uuid::Uuid::new_v4().simple()
    ));
    std::fs::create_dir_all(&repo)
        .map_err(|error| internal(format!("Cannot create test directory: {error}")))?;
    let submission = match client
        .call(
            "agent_run",
            json!({
                "agent": agent_id,
                "cwd": repo,
                "prompt": "Reply with exactly AGENTGATE_OK. Do not use tools and do not read or modify files.",
                "permission": "read_only"
            }),
        )
        .await
    {
        Ok(Ok(value)) => value,
        Ok(Err(error)) => {
            let _ = std::fs::remove_dir_all(&repo);
            return Err(agent_error(error));
        }
        Err(error) => {
            let _ = std::fs::remove_dir_all(&repo);
            return Err(agent_error(error));
        }
    };
    let task_id = submission["task_id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let session_id = submission["session_id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    let deadline = Instant::now() + TEST_TIMEOUT;
    let mut last_state = "queued".to_string();
    let mut final_answer = None;
    let mut error: Option<AgentError> = None;
    while Instant::now() < deadline {
        let status = match client
            .call("agent_status", json!({ "task_id": task_id }))
            .await
        {
            Ok(Ok(value)) => value,
            Ok(Err(agent_error_value)) => {
                error = Some(agent_error_value);
                break;
            }
            Err(transport_error) => {
                error = Some(transport_error);
                break;
            }
        };
        last_state = status["state"].as_str().unwrap_or("unknown").to_string();
        final_answer = status["final_answer"].as_str().map(str::to_string);
        if let Ok(reported) = AgentError::deserialize(&status["error"]) {
            error = Some(reported);
        }
        if matches!(
            last_state.as_str(),
            "completed" | "failed" | "cancelled" | "interrupted"
        ) {
            break;
        }
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    if !matches!(
        last_state.as_str(),
        "completed" | "failed" | "cancelled" | "interrupted"
    ) {
        let _ = client
            .call("agent_cancel", json!({ "task_id": task_id }))
            .await;
        // 中途断开也会走到这里，那时已经有原因了，不能改说成超时。
        error.get_or_insert_with(|| AgentError::timeout("Agent test timed out and was cancelled"));
    }
    let _ = std::fs::remove_dir_all(&repo);
    let failure = test_failure(&last_state, final_answer.as_deref(), error.as_ref());
    Ok(AgentGatewayTestResult {
        success: failure.is_none(),
        agent: agent_id.into(),
        state: last_state,
        task_id: Some(task_id),
        session_id: Some(session_id),
        final_answer,
        error: failure.map(|_| {
            error.map_or_else(
                || "Agent did not return AGENTGATE_OK".into(),
                |error| redact_text(&error.message),
            )
        }),
        failure,
        duration_ms: started.elapsed().as_millis() as u64,
        started_service,
    })
}

pub(crate) async fn overview(
    db_dir: &Path,
    serve_setting: Option<&Path>,
) -> Result<AgentGatewayOverview, AppError> {
    let paths = settings::load(db_dir).map_err(agent_error)?;
    let cli_probe = probe_serve(serve_setting).await;
    let (agents, registry_errors, registry_revision) = detect_agents(db_dir, &paths).await;
    let service = service_status(db_dir, &cli_probe).await;
    let clients = detect_clients(cli_probe.path.as_deref()).await;
    let serve_path = cli_probe
        .path
        .clone()
        .unwrap_or_else(|| PathBuf::from("agentgate-serve"));
    let home = crate::fsutil::home_dir()?;
    let hosts = crate::host_integration::host_statuses(&home, db_dir, &serve_path).await;
    // 用户在该页手动刷新时，也把运行中的服务 Registry 重新加载。
    sync_service_registry(db_dir).await?;
    Ok(AgentGatewayOverview {
        cli: cli_status(&cli_probe),
        data_dir: db_dir.to_string_lossy().to_string(),
        agents,
        service,
        clients,
        hosts,
        registry_errors,
        registry_revision,
    })
}

pub(crate) async fn save_agent_path(
    db_dir: &Path,
    agent_id: &str,
    path: Option<PathBuf>,
    serve: Option<&Path>,
) -> Result<AgentGatewayPathResult, AppError> {
    let legacy = matches!(
        agent_id,
        "codex-native" | "codex" | "claude-code" | "claude"
    );
    if legacy {
        let is_codex = matches!(agent_id, "codex-native" | "codex");
        let key = if is_codex {
            CODEX_BIN_KEY
        } else {
            CLAUDE_BIN_KEY
        };
        if let Some(ref path) = path {
            if !path.is_absolute() {
                return Err(AppError::new(
                    codes::AGENT_GATEWAY_PATH_INVALID,
                    "Agent CLI path must be absolute",
                ));
            }
            let probe = probe_cli(
                if is_codex { "codex" } else { "claude" },
                Some(path),
                if is_codex {
                    "AGENTGATE_CODEX_BIN"
                } else {
                    "AGENTGATE_CLAUDE_BIN"
                },
                if is_codex {
                    "codex-cli "
                } else {
                    "Claude Code"
                },
            )
            .await;
            if probe.version.is_none() {
                return Err(AppError::new(
                    codes::AGENT_GATEWAY_PATH_INVALID,
                    probe
                        .error
                        .unwrap_or_else(|| "Configured CLI path could not be executed".into()),
                ));
            }
        }
        settings::set_bin(db_dir, key, path.as_deref()).map_err(agent_error)?;
        let paths = settings::load(db_dir).map_err(agent_error)?;
        let status = if is_codex {
            codex_agent(
                paths.codex_bin.clone(),
                paths
                    .codex_bin
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string()),
            )
            .await
        } else {
            claude_agent(
                paths.claude_bin.clone(),
                paths
                    .claude_bin
                    .as_ref()
                    .map(|p| p.to_string_lossy().to_string()),
            )
            .await
        };
        let requires_service_restart = service_status(db_dir, &probe_serve(serve).await)
            .await
            .running;
        return Ok(AgentGatewayPathResult {
            status,
            requires_service_restart,
        });
    }
    // 动态 Registry Agent：按规范 ID 保存路径，并重新探测校验。
    let registry = registry_for_desktop(db_dir)?;
    let _ = registry.refresh().await;
    let canonical = registry.canonical_id(agent_id).map_err(|_| {
        AppError::new(
            codes::AGENT_GATEWAY_AGENT_NOT_FOUND,
            format!("unknown Agent: {agent_id}"),
        )
    })?;
    if let Some(ref path) = path {
        if !path.is_absolute() {
            return Err(AppError::new(
                codes::AGENT_GATEWAY_PATH_INVALID,
                "Agent CLI path must be absolute",
            ));
        }
        let ok = std::fs::metadata(path).is_ok_and(|m| {
            if !m.is_file() {
                return false;
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                m.permissions().mode() & 0o111 != 0
            }
            #[cfg(not(unix))]
            {
                true
            }
        });
        if !ok {
            return Err(AppError::new(
                codes::AGENT_GATEWAY_PATH_INVALID,
                "Configured path is not an executable file",
            ));
        }
    }
    let previous_override = settings::load_agent_overrides(db_dir)
        .map_err(agent_error)?
        .get(&canonical)
        .cloned();
    settings::set_agent_bin(db_dir, &canonical, path.as_deref()).map_err(agent_error)?;
    let registry = registry_for_desktop(db_dir)?;
    let _ = registry.refresh().await;
    let descriptor = registry
        .list()
        .into_iter()
        .find(|d| d.id == canonical)
        .ok_or_else(|| {
            AppError::new(
                codes::AGENT_GATEWAY_AGENT_NOT_FOUND,
                format!("unknown Agent: {agent_id}"),
            )
        })?;
    if path.is_some()
        && !matches!(
            descriptor.discovery_status.as_str(),
            "available" | "degraded" | "disabled" | "untrusted"
        )
    {
        // 校验失败不留下坏路径：恢复之前的覆盖并重新探测。
        let _ = settings::set_agent_bin(db_dir, &canonical, previous_override.as_deref());
        let _ = registry.refresh().await;
        return Err(AppError::new(
            codes::AGENT_GATEWAY_PATH_INVALID,
            descriptor
                .error
                .clone()
                .unwrap_or_else(|| "Configured CLI path could not be executed".into()),
        ));
    }
    sync_service_registry(db_dir).await?;
    let mut status = status_from_descriptor(&descriptor);
    status.configured_path = path.as_ref().map(|p| p.to_string_lossy().to_string());
    status.detection = if status.configured_path.is_some() {
        "manual".into()
    } else {
        "auto".into()
    };
    let requires_service_restart = service_status(db_dir, &probe_serve(serve).await)
        .await
        .running;
    Ok(AgentGatewayPathResult {
        status,
        requires_service_restart,
    })
}

fn registry_app_error(error: AgentError) -> AppError {
    let code = match error.code {
        crate::agent_gateway::ErrorCode::ManifestInvalid => codes::AGENT_GATEWAY_MANIFEST_INVALID,
        crate::agent_gateway::ErrorCode::RegistryConflict => codes::AGENT_GATEWAY_REGISTRY_ERROR,
        crate::agent_gateway::ErrorCode::UnknownAgent => codes::AGENT_GATEWAY_AGENT_NOT_FOUND,
        _ => codes::AGENT_GATEWAY_REGISTRY_ERROR,
    };
    AppError::new(code, error.message)
}

pub(crate) async fn registry_refresh(
    db_dir: &Path,
) -> Result<crate::agent_gateway::registry::RegistryRefreshReport, AppError> {
    let registry = registry_for_desktop(db_dir)?;
    let report = registry.refresh().await.map_err(registry_app_error)?;
    sync_service_registry(db_dir).await?;
    Ok(report)
}

pub(crate) fn validate_manifest(
    db_dir: &Path,
    raw: &str,
) -> Result<crate::agent_gateway::registry::ManifestValidation, AppError> {
    let registry = registry_for_desktop(db_dir)?;
    registry.validate_manifest(raw).map_err(registry_app_error)
}

pub(crate) async fn import_manifest(
    db_dir: &Path,
    raw: &str,
) -> Result<crate::agent_gateway::registry::ManifestImportResult, AppError> {
    let registry = registry_for_desktop(db_dir)?;
    let result = registry
        .import_manifest_bytes(raw)
        .map_err(registry_app_error)?;
    let _ = registry.refresh_discovery().await;
    let descriptor = registry
        .list()
        .into_iter()
        .find(|d| d.id == result.id)
        .unwrap_or(result.descriptor);
    sync_service_registry(db_dir).await?;
    Ok(crate::agent_gateway::registry::ManifestImportResult {
        descriptor,
        ..result
    })
}

pub(crate) async fn remove_manifest(db_dir: &Path, agent_id: &str) -> Result<(), AppError> {
    let registry = registry_for_desktop(db_dir)?;
    registry
        .remove_user_manifest(agent_id)
        .map_err(registry_app_error)?;
    sync_service_registry(db_dir).await
}

pub(crate) async fn set_agent_enabled(
    db_dir: &Path,
    agent_id: &str,
    enabled: bool,
) -> Result<crate::agent_gateway::AgentDescriptor, AppError> {
    let registry = registry_for_desktop(db_dir)?;
    let descriptor = registry
        .set_enabled(agent_id, enabled)
        .map_err(registry_app_error)?;
    if enabled {
        let _ = registry.refresh_discovery().await;
    }
    let descriptor = registry
        .list()
        .into_iter()
        .find(|d| d.id == descriptor.id)
        .unwrap_or(descriptor);
    sync_service_registry(db_dir).await?;
    Ok(descriptor)
}

async fn resolve_serve(serve_setting: Option<&Path>) -> Result<PathBuf, AppError> {
    let cli = probe_serve(serve_setting).await;
    cli.path.ok_or_else(|| {
        AppError::new(
            codes::AGENT_GATEWAY_CLI_NOT_FOUND,
            "agentgate-serve is not installed; set its path before managing host integrations",
        )
    })
}

pub(crate) async fn setup_host_integration(
    db_dir: &Path,
    serve_setting: Option<&Path>,
    host_id: &str,
    repair: bool,
) -> Result<crate::host_integration::HostSetupOutcome, AppError> {
    let serve = resolve_serve(serve_setting).await?;
    let home = crate::fsutil::home_dir()?;
    crate::host_integration::setup_host(&home, db_dir, &serve, host_id, repair).await
}

pub(crate) async fn remove_host_integration(
    db_dir: &Path,
    serve_setting: Option<&Path>,
    host_id: &str,
    force: bool,
) -> Result<crate::host_integration::HostSetupOutcome, AppError> {
    let serve = resolve_serve(serve_setting).await?;
    let home = crate::fsutil::home_dir()?;
    crate::host_integration::remove_host(&home, db_dir, &serve, host_id, force).await
}

pub(crate) async fn verify_host_integration(
    db_dir: &Path,
    serve_setting: Option<&Path>,
    host_id: &str,
) -> Result<crate::host_integration::HostVerification, AppError> {
    let serve = resolve_serve(serve_setting).await?;
    let home = crate::fsutil::home_dir()?;
    crate::host_integration::verify_host(&home, db_dir, &serve, host_id).await
}

pub(crate) async fn diagnostics(
    db_dir: &Path,
    serve_setting: Option<&Path>,
) -> Result<String, AppError> {
    let overview = overview(db_dir, serve_setting).await?;
    let mut lines = vec![
        "MuxLayer Agent Gateway diagnostics".to_string(),
        format!("data_dir: {}", overview.data_dir),
        format!(
            "cli: {} ({})",
            overview.cli.path.as_deref().unwrap_or("not installed"),
            overview.cli.version.as_deref().unwrap_or("unknown")
        ),
        format!(
            "service: {} running={} tasks={}",
            overview
                .service
                .service_version
                .as_deref()
                .unwrap_or("not running"),
            overview.service.running,
            overview.service.running_tasks.len()
        ),
        format!(
            "service_last_error: {}",
            overview.service.last_error.as_deref().unwrap_or("none")
        ),
    ];
    for agent in &overview.agents {
        lines.push(format!(
            "agent {}: installed={} version={} state={} auth={} source={} model={} path={}",
            agent.id,
            agent.installed,
            agent.version.as_deref().unwrap_or("unknown"),
            agent.state,
            agent.auth_state,
            agent.source,
            agent.model.as_deref().unwrap_or("default"),
            agent.executable.as_deref().unwrap_or("not found")
        ));
    }
    for client in &overview.clients {
        lines.push(format!(
            "client {}: installed={} version={} config={} status={} upgrade={}",
            client.id,
            client.installed,
            client.version.as_deref().unwrap_or("unknown"),
            client.config_path,
            client.config_status,
            client.requires_upgrade
        ));
    }
    Ok(redact_text(&lines.join("\n")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::agent_gateway::ErrorCode;

    #[test]
    fn semver_parsing_handles_codeleveler_version_strings() {
        assert_eq!(parse_semver("1.0.16 (abc)"), Some((1, 0, 16)));
        assert_eq!(parse_semver("1.0.18 (e58c-dirty)"), Some((1, 0, 18)));
        assert_eq!(parse_semver("not a version"), None);
    }

    #[test]
    fn a_failed_agent_test_reports_why_without_parsing_text() {
        let failed = |timed_out| AgentError {
            timed_out,
            ..AgentError::new(ErrorCode::Adapter, "x")
        };
        let cases = [
            ("completed", Some("AGENTGATE_OK"), None, None),
            (
                "completed",
                Some("hello"),
                None,
                Some(AgentTestFailure::UnexpectedAnswer),
            ),
            (
                "failed",
                None,
                Some(failed(false)),
                Some(AgentTestFailure::AgentFailed),
            ),
            (
                "failed",
                None,
                Some(failed(true)),
                Some(AgentTestFailure::TimedOut),
            ),
            (
                "running",
                None,
                Some(failed(true)),
                Some(AgentTestFailure::TimedOut),
            ),
            ("cancelled", None, None, Some(AgentTestFailure::Cancelled)),
            (
                "interrupted",
                None,
                None,
                Some(AgentTestFailure::Interrupted),
            ),
        ];
        for (state, answer, error, expected) in cases {
            assert_eq!(
                test_failure(state, answer, error.as_ref()),
                expected,
                "{state}"
            );
        }
    }

    #[test]
    fn old_codeleveler_is_flagged_for_upgrade() {
        let (upgrade, _) = codeleveler_compatibility(Some("1.0.17 (abc)"));
        assert!(upgrade);
        let (upgrade, _) = codeleveler_compatibility(Some("1.0.18 (abc)"));
        assert!(!upgrade);
    }

    #[test]
    fn mcp_entry_matching_requires_command_and_args() {
        let serve = Path::new("/tmp/agentgate-serve");
        let entry = McpEntry {
            command: "/tmp/agentgate-serve".into(),
            args: vec!["mcp-agent".into()],
        };
        assert!(entry_matches(&entry, Some(serve)));
        let wrong = McpEntry {
            command: "/tmp/other".into(),
            args: vec!["mcp-agent".into()],
        };
        assert!(!entry_matches(&wrong, Some(serve)));
        let windows = McpEntry {
            command: r"C:\Tools\agentgate-serve.exe".into(),
            args: vec!["mcp-agent".into()],
        };
        assert!(entry_managed(&windows));
    }

    #[test]
    fn codeleveler_entry_round_trips_through_toml_parser() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("config.toml");
        std::fs::write(
            &path,
            "[[mcp_servers]]\nname = \"muxlayer\"\ncommand = \"/tmp/agentgate-serve\"\nargs = [\"mcp-agent\"]\n",
        )
        .unwrap();
        let entry = codeleveler_entry(&path, "muxlayer").unwrap().unwrap();
        assert_eq!(entry.command, "/tmp/agentgate-serve");
        assert_eq!(entry.args, vec!["mcp-agent"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_serve_accepts_a_valid_cli_and_rejects_a_bad_path() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("agentgate-serve");
        std::fs::write(
            &script,
            "#!/bin/sh\n[ \"$1\" = --version ] || exit 1\necho 'agentgate 9.9.9'\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let probe = probe_serve(Some(&script)).await;
        assert_eq!(probe.version.as_deref(), Some("agentgate 9.9.9"));
        assert_eq!(probe.detection, "manual");
        let missing = probe_serve(Some(&dir.path().join("missing"))).await;
        assert!(missing.version.is_none());
        assert!(missing.error.is_some());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn serve_path_setting_is_persisted_in_the_desktop_db() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("agentgate-serve");
        std::fs::write(
            &script,
            "#!/bin/sh\n[ \"$1\" = --version ] || exit 1\necho 'agentgate 9.9.9'\n",
        )
        .unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o700)).unwrap();
        let db = crate::storage::db::init_database(&dir.path().to_path_buf()).unwrap();
        let status = save_serve_setting(&db, Some(script.clone())).await.unwrap();
        assert_eq!(status.version.as_deref(), Some("agentgate 9.9.9"));
        assert_eq!(load_serve_setting(&db).unwrap(), Some(script));
        save_serve_setting(&db, None).await.unwrap();
        assert_eq!(load_serve_setting(&db).unwrap(), None);
    }

    #[cfg(unix)]
    #[test]
    fn mcp_copy_contains_no_secret_and_uses_the_expected_command() {
        let copy = mcp_copy("pi", Some(Path::new("/tmp/agentgate-serve"))).unwrap();
        assert_eq!(copy.command, "/tmp/agentgate-serve");
        assert_eq!(copy.args, vec!["mcp-agent"]);
        assert!(!copy.json.to_ascii_lowercase().contains("token"));
        assert!(copy.toml.contains("mcp_servers"));
    }

    #[test]
    fn pi_entry_is_parsed_from_mcp_servers() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("mcp.json");
        std::fs::write(
            &path,
            r#"{"mcpServers":{"muxlayer":{"command":"/tmp/agentgate-serve","args":["mcp-agent"]}}}"#,
        )
        .unwrap();
        let entry = pi_entry(&path, "muxlayer").unwrap().unwrap();
        assert_eq!(entry.command, "/tmp/agentgate-serve");
        assert_eq!(entry.args, vec!["mcp-agent"]);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn bundled_cli_is_used_when_no_other_cli_exists() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let script = dir.path().join("agentgate-serve");
        std::fs::write(&script, "#!/bin/sh\necho 'agentgate 2.0.8'\n").unwrap();
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();

        let probe = probe_cli_with_extra(
            "muxlayer-missing-serve-binary",
            None,
            "MUXLAYER_TEST_MISSING_BIN",
            "agentgate ",
            Some(script.clone()),
        )
        .await;

        assert_eq!(probe.path, Some(script));
        assert_eq!(probe.detection, "bundled");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn explicit_path_does_not_fall_back_to_the_bundled_cli() {
        use std::os::unix::fs::PermissionsExt;

        let dir = tempfile::tempdir().unwrap();
        let bundled = dir.path().join("agentgate-serve");
        std::fs::write(&bundled, "#!/bin/sh\necho 'agentgate 2.0.8'\n").unwrap();
        std::fs::set_permissions(&bundled, std::fs::Permissions::from_mode(0o755)).unwrap();
        let missing = dir.path().join("missing");

        let probe = probe_cli_with_extra(
            "muxlayer-missing-serve-binary",
            Some(&missing),
            "MUXLAYER_TEST_MISSING_BIN",
            "agentgate ",
            Some(bundled),
        )
        .await;

        assert!(!probe.installed);
        assert!(probe.path.is_none());
    }

    #[test]
    fn command_path_includes_the_program_runtime_directory() {
        let program = Path::new("/Users/me/.nvm/versions/node/v25.2.1/bin/pi");
        let base = std::env::join_paths(["/usr/bin", "/bin"]).unwrap();
        let path = path_with_program_dir(program, Some(base.as_os_str()));
        let parts: Vec<PathBuf> = std::env::split_paths(&path).collect();
        assert_eq!(
            parts.first(),
            Some(&PathBuf::from("/Users/me/.nvm/versions/node/v25.2.1/bin"))
        );
        assert!(parts.contains(&PathBuf::from("/usr/bin")));
    }

    #[test]
    fn unknown_codex_auth_is_unverified_but_still_testable() {
        assert_eq!(agent_auth_state("unknown"), ("unverified", true));
        assert_eq!(agent_auth_state("authenticated"), ("available", true));
        assert_eq!(
            agent_auth_state("not_configured"),
            ("not_configured", false)
        );
    }

    #[test]
    fn non_executable_client_is_reported_as_unavailable() {
        let probe = CliProbe {
            installed: true,
            path: Some(PathBuf::from("/tmp/pi")),
            version: None,
            detection: "common".into(),
            error: Some("Permission denied".into()),
        };
        let status = client_status_from_parts(
            "pi",
            "Pi Agent",
            &probe,
            Path::new("/tmp/mcp.json"),
            None,
            Some(Path::new("/tmp/agentgate-serve")),
        );

        assert!(!status.installed);
        assert_eq!(status.config_status, "unavailable");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn stale_socket_is_reported_as_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let service = dir.path().join("agent-service");
        std::fs::create_dir_all(&service).unwrap();
        std::fs::write(service.join("token"), "token").unwrap();
        std::fs::write(service.join("agent-service.sock"), "").unwrap();
        let cli = CliProbe {
            installed: true,
            path: Some(PathBuf::from("/tmp/agentgate-serve")),
            version: Some("agentgate 9.9.9".into()),
            detection: "manual".into(),
            error: None,
        };

        let status = service_status(dir.path(), &cli).await;

        assert!(!status.running);
        assert!(status.error.is_none(), "{:?}", status.error);
    }

    #[test]
    fn service_log_errors_hide_internal_metadata() {
        let line = r#"{"timestamp":"2026-10-17T16:54:15.693127Z","level":"ERROR","message":"database is locked","log.target":"r2d2","log.module_path":"r2d2","log.file":"/Users/me/.cargo/registry/src/r2d2-0.8.10/src/lib.rs","log.line":121}"#;
        assert_eq!(
            format_service_log_line(line).as_deref(),
            Some("ERROR: database is locked")
        );
    }

    #[test]
    fn service_log_without_errors_has_no_last_error() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("service.log");
        std::fs::write(
            &path,
            "{\"level\":\"INFO\",\"message\":\"agent service listening\"}\n",
        )
        .unwrap();
        assert_eq!(last_service_error(&path), None);
    }

    #[test]
    fn plain_service_log_lines_stay_readable() {
        assert_eq!(
            format_service_log_line("service exited unexpectedly").as_deref(),
            Some("service exited unexpectedly")
        );
        assert_eq!(format_service_log_line("   "), None);
    }

    #[test]
    fn codex_login_is_judged_by_exit_code_not_by_a_substring() {
        assert_eq!(
            codex_login(Some(0), "Logged in using ChatGPT"),
            CodexLogin::LoggedIn
        );
        assert_eq!(codex_login(Some(1), "Not logged in"), CodexLogin::LoggedOut);
        assert_eq!(codex_login(Some(0), "Not logged in"), CodexLogin::LoggedOut);
        assert_eq!(codex_login(Some(1), ""), CodexLogin::LoggedOut);
        assert_eq!(
            codex_login(Some(2), "unknown subcommand"),
            CodexLogin::Unknown
        );
        assert_eq!(codex_login(None, "Logged in"), CodexLogin::Unknown);
    }

    #[test]
    fn claude_login_is_unknown_when_the_answer_has_no_login_field() {
        assert_eq!(
            claude_login(br#"{"loggedIn":true,"authMethod":"claude.ai"}"#),
            Some((true, Some("claude.ai".into())))
        );
        assert_eq!(claude_login(br#"{"loggedIn":false}"#), Some((false, None)));
        assert_eq!(claude_login(br#"{"status":"logged in"}"#), None);
        assert_eq!(claude_login(b"Logged in"), None);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_logged_out_codex_is_not_reported_as_available() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let cli = dir.path().join("codex");
        for (exit, expected) in [(1, "not_configured"), (0, "not_configured")] {
            std::fs::write(
                &cli,
                format!(
                    "#!/bin/sh\nif [ \"$1\" = --version ]; then echo 'codex-cli 1.0.0'; exit 0; fi\necho 'Not logged in' >&2\nexit {exit}\n"
                ),
            )
            .unwrap();
            std::fs::set_permissions(&cli, std::fs::Permissions::from_mode(0o755)).unwrap();
            let status = codex_agent(Some(cli.clone()), None).await;
            if std::env::var_os("OPENAI_API_KEY").is_none()
                && std::env::var_os("CODEX_API_KEY").is_none()
            {
                assert_eq!(status.auth_state, expected);
                assert!(!status.available);
            }
        }
    }

    /// 真实 IPC：正常停止遇到任务在跑时不停，并报出数量；强制停止才中断。
    #[cfg(unix)]
    #[tokio::test]
    async fn a_normal_stop_leaves_running_tasks_alone_and_reports_them() {
        let dir = tempfile::Builder::new()
            .prefix("ag")
            .tempdir_in("/tmp")
            .unwrap();
        let service = std::sync::Arc::new(
            crate::agent_gateway::AgentService::with_store(
                vec![std::sync::Arc::new(Waiting)],
                crate::agent_gateway::SqliteStore::new(
                    crate::storage::db::init_database(&dir.path().to_path_buf()).unwrap(),
                ),
            )
            .unwrap(),
        );
        let host = tokio::spawn(ipc::serve(
            service.clone(),
            ipc::ServiceHostConfig {
                paths: ipc::ServicePaths::new(dir.path()),
                idle_timeout: None,
            },
        ));
        let cli = CliProbe {
            installed: false,
            path: None,
            version: None,
            detection: "auto".into(),
            error: None,
        };
        let deadline = Instant::now() + Duration::from_secs(5);
        while !service_status(dir.path(), &cli).await.running {
            assert!(Instant::now() < deadline);
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let task = service
            .run(crate::agent_gateway::RunRequest {
                agent: "waiting".into(),
                cwd: dir.path().into(),
                prompt: "wait".into(),
                permission: crate::agent_gateway::PermissionMode::ReadOnly,
                timeout_secs: None,

                ..Default::default()
            })
            .unwrap();
        let kept = stop_service(dir.path(), &cli, false).await.unwrap();
        assert!(!kept.stopped);
        assert_eq!(kept.running_task_count, 1);
        assert_eq!(kept.running_task_ids, vec![task.task_id.clone()]);
        assert!(kept.status.running);
        let list = list_tasks(dir.path(), TaskQuery::default()).await.unwrap();
        assert!(list.service_running);
        assert_eq!(list.page.running, 1);

        let forced = stop_service(dir.path(), &cli, true).await.unwrap();
        assert!(forced.stopped);
        assert_eq!(forced.running_task_count, 1);
        host.await.unwrap().unwrap();
        let list = list_tasks(dir.path(), TaskQuery::default()).await.unwrap();
        assert!(!list.service_running);
        assert_eq!(list.page.tasks[0].state, TaskState::Interrupted);
        let detail = task_detail(dir.path(), task.task_id.clone()).await.unwrap();
        assert_eq!(detail.prompt, "wait");
        assert_eq!(
            cancel_task(dir.path(), &task.task_id)
                .await
                .unwrap_err()
                .code,
            codes::AGENT_GATEWAY_SERVICE_NOT_RUNNING
        );
    }

    /// 一直连不上的 Agent，用来占住一个任务。
    struct Waiting;
    impl crate::agent_gateway::AdapterFactory for Waiting {
        fn descriptor(&self) -> crate::agent_gateway::AgentDescriptor {
            crate::agent_gateway::AgentDescriptor {
                id: "waiting".into(),
                name: "Waiting".into(),
                permissions: vec![crate::agent_gateway::PermissionMode::ReadOnly],
                supports_continuation: false,
                supports_cancel: true,
                ..Default::default()
            }
        }
        fn connect(
            &self,
        ) -> crate::agent_gateway::BoxFuture<
            '_,
            Result<std::sync::Arc<dyn crate::agent_gateway::AgentAdapter>, AgentError>,
        > {
            Box::pin(std::future::pending())
        }
    }
}
