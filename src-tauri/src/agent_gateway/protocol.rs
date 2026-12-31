//! Serializable records form the future storage boundary; this module performs no persistence.
use serde::{Deserialize, Serialize};
use serde_json::Map;
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::Arc,
};

pub type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = T> + Send + 'a>>;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    InvalidRequest,
    UnsupportedPermission,
    UnknownAgent,
    NotFound,
    Busy,
    Closed,
    Adapter,
    Protocol,
    ProcessExited,
    /// 持久化失败：写入不可靠时不允许把任务报告为成功（第二阶段新增）。
    Storage,
    /// 本地 IPC 未通过认证（第二阶段新增）。
    Unauthorized,
    // ---- R0：动态 Registry / 能力 / 会话 / 等待（只增不改）----
    AgentNotInstalled,
    AgentDisabled,
    AgentNotTrusted,
    AgentUnavailable,
    AdapterUnavailable,
    UnsupportedCapability,
    UnsupportedProtocol,
    ManifestInvalid,
    AuthRequired,
    ModelUnavailable,
    ProviderUnavailable,
    PermissionDenied,
    WorkspaceDenied,
    SessionNotFound,
    SessionBusy,
    SessionMismatch,
    TaskNotFound,
    TaskCancelled,
    TaskTimeout,
    OutputInvalid,
    RateLimited,
    IdempotencyConflict,
    RegistryConflict,
    RecursionDetected,
    TrustRequired,
    VersionMismatch,
    UnsupportedPlatform,
    BinaryMissing,
    // ---- R1：workspace write / 审批 / 预算（只增不改）----
    WorkspaceBusy,
    ApprovalExpired,
    BudgetExceeded,
}
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, specta::Type)]
pub struct AgentError {
    pub code: ErrorCode,
    pub message: String,
    /// 因为等太久而结束。单独成字段而不是新错误码：旧版本读到不认识的错误码会解码失败。
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub timed_out: bool,
}
impl ErrorCode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::InvalidRequest => "invalid_request",
            Self::UnsupportedPermission => "unsupported_permission",
            Self::UnknownAgent => "unknown_agent",
            Self::NotFound => "not_found",
            Self::Busy => "busy",
            Self::Closed => "closed",
            Self::Adapter => "adapter",
            Self::Protocol => "protocol",
            Self::ProcessExited => "process_exited",
            Self::Storage => "storage",
            Self::Unauthorized => "unauthorized",
            Self::AgentNotInstalled => "agent_not_installed",
            Self::AgentDisabled => "agent_disabled",
            Self::AgentNotTrusted => "agent_not_trusted",
            Self::AgentUnavailable => "agent_unavailable",
            Self::AdapterUnavailable => "adapter_unavailable",
            Self::UnsupportedCapability => "unsupported_capability",
            Self::UnsupportedProtocol => "unsupported_protocol",
            Self::ManifestInvalid => "manifest_invalid",
            Self::AuthRequired => "auth_required",
            Self::ModelUnavailable => "model_unavailable",
            Self::ProviderUnavailable => "provider_unavailable",
            Self::PermissionDenied => "permission_denied",
            Self::WorkspaceDenied => "workspace_denied",
            Self::SessionNotFound => "session_not_found",
            Self::SessionBusy => "session_busy",
            Self::SessionMismatch => "session_mismatch",
            Self::TaskNotFound => "task_not_found",
            Self::TaskCancelled => "task_cancelled",
            Self::TaskTimeout => "task_timeout",
            Self::OutputInvalid => "output_invalid",
            Self::RateLimited => "rate_limited",
            Self::IdempotencyConflict => "idempotency_conflict",
            Self::RegistryConflict => "registry_conflict",
            Self::RecursionDetected => "recursion_detected",
            Self::TrustRequired => "trust_required",
            Self::VersionMismatch => "version_mismatch",
            Self::UnsupportedPlatform => "unsupported_platform",
            Self::BinaryMissing => "binary_missing",
            Self::WorkspaceBusy => "workspace_busy",
            Self::ApprovalExpired => "approval_expired",
            Self::BudgetExceeded => "budget_exceeded",
        }
    }
}

impl AgentError {
    pub fn new(code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            timed_out: false,
        }
    }

    pub fn timeout(message: impl Into<String>) -> Self {
        Self {
            timed_out: true,
            ..Self::new(ErrorCode::Adapter, message)
        }
    }
}
impl std::fmt::Display for AgentError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{:?}: {}", self.code, self.message)
    }
}
impl std::error::Error for AgentError {}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum PermissionMode {
    #[default]
    ReadOnly,
    /// 授权工作区内的写操作（文件编辑 + 受控命令执行）。不等同 full access。
    WorkspaceWrite,
    /// 历史遗留值：R0 起即被拒绝，仅为旧数据可读保留。
    Execute,
}
impl PermissionMode {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ReadOnly => "read_only",
            Self::WorkspaceWrite => "workspace_write",
            Self::Execute => "execute",
        }
    }
    pub fn can_write(self) -> bool {
        matches!(self, Self::WorkspaceWrite)
    }
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "read_only" => Some(Self::ReadOnly),
            "workspace_write" => Some(Self::WorkspaceWrite),
            "execute" => Some(Self::Execute),
            _ => None,
        }
    }
}
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum TaskState {
    #[default]
    Queued,
    Running,
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    /// 任务在等待用户审批一项操作（非终态）。
    WaitingApproval,
}
impl TaskState {
    pub fn is_terminal(self) -> bool {
        !matches!(self, Self::Queued | Self::Running | Self::WaitingApproval)
    }
}
/// 对外暴露的有效能力。只有 Adapter 协商/观测 + Gateway 策略交集后才置 true。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, specta::Type)]
pub struct AgentCapabilities {
    pub run: bool,
    pub read_only: bool,
    pub resume: bool,
    #[serde(rename = "continue")]
    pub continue_session: bool,
    pub cancel: bool,
    pub interrupt: bool,
    pub steer: bool,
    pub stream_events: bool,
    pub structured_output: bool,
    pub model_selection: bool,
    pub provider_selection: bool,
    pub reasoning_effort: bool,
    pub native_session: bool,
    pub background_execution: bool,
    pub permission_request: bool,
    pub workspace_write: bool,
    /// Gateway 运行中追加的 follow-up 队列（当前 Turn 结束后在同一原生 Session 执行）。
    pub follow_up: bool,
}

impl AgentCapabilities {
    pub fn enabled_names(&self) -> Vec<&'static str> {
        let mut names = Vec::new();
        let mut add = |on: bool, name: &'static str| {
            if on {
                names.push(name);
            }
        };
        add(self.run, "run");
        add(self.read_only, "read_only");
        add(self.resume, "resume");
        add(self.continue_session, "continue");
        add(self.cancel, "cancel");
        add(self.interrupt, "interrupt");
        add(self.steer, "steer");
        add(self.stream_events, "stream_events");
        add(self.structured_output, "structured_output");
        add(self.model_selection, "model_selection");
        add(self.provider_selection, "provider_selection");
        add(self.reasoning_effort, "reasoning_effort");
        add(self.native_session, "native_session");
        add(self.background_execution, "background_execution");
        add(self.permission_request, "permission_request");
        add(self.workspace_write, "workspace_write");
        add(self.follow_up, "follow_up");
        names
    }
}

/// 能力来源：声明 / 发现 / 协商 / 验证 / 生效 / 不支持 / 未知。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum CapabilityState {
    Declared,
    Discovered,
    Negotiated,
    Verified,
    Effective,
    Unsupported,
    Unknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, specta::Type)]
pub struct AgentProfileSummary {
    pub id: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, specta::Type)]
pub struct AgentProfile {
    pub id: String,
    pub agent: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

impl AgentProfile {
    pub fn summary(&self) -> AgentProfileSummary {
        AgentProfileSummary {
            id: self.id.clone(),
            provider: self.provider.clone(),
            model: self.model.clone(),
            reasoning_effort: self.reasoning_effort.clone(),
        }
    }
}

/// 实际执行身份证据：请求参数、解析后参数、Agent 回报值、验证结论。
/// 绝不把请求参数当成实际运行参数，也不把模型自述当成独立身份证据。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, specta::Type)]
pub struct IdentityRecord {
    #[serde(default)]
    pub requested: serde_json::Value,
    #[serde(default)]
    pub resolved: serde_json::Value,
    #[serde(default)]
    pub reported: serde_json::Value,
    /// "verified" | "native_config" | "unverified" | "mismatch"
    #[serde(default)]
    pub verification: String,
}

impl IdentityRecord {
    pub fn new() -> Self {
        Self {
            requested: serde_json::json!({}),
            resolved: serde_json::json!({}),
            reported: serde_json::json!({}),
            verification: "unverified".into(),
        }
    }
}

/// Adapter 向服务回报的真实运行身份（来自 Agent 官方响应，不是请求回显）。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq)]
pub struct IdentityReport {
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub source: String,
}

/// 每次任务提交时由 Gateway 计算并传给 Adapter 的非敏感运行参数。
#[derive(Clone, Default)]
pub struct RunOptions {
    pub agent_id: String,
    pub task_id: String,
    /// 续跑已有 Session 时传入已持久化的原生 Session ID（首次运行为 None）。
    pub thread_id: Option<String>,
    pub cwd: PathBuf,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub reasoning_effort: Option<String>,
    pub session_dir: PathBuf,
    /// 本次任务由哪个 Agent 触发（仅作递归深度/观测，不作授权）。
    pub depth: u32,
    /// 本次任务的有效权限。默认只读；workspace_write 需要 Adapter 真实实现。
    pub permission: PermissionMode,
    /// 审批回调：Adapter 遇到需要用户决定的操作时调用（非只读模式）。
    pub approval_sink: Option<Arc<dyn ApprovalSink>>,
    /// 本任务签发的 scoped caller token（注入给子 Agent 的 MCP/CLI，用于血缘与权限继承）。
    pub caller_token: Option<String>,
    /// 受控 Gateway MCP 桥：仅暴露 MuxLayer Gateway 自己的 mcp-agent 服务，
    /// 凭据通过 env 注入，使被委派的 Agent 可以继续受控委派（任务树/预算/权限继承）。
    pub gateway_mcp: Option<GatewayMcpBridge>,
}

/// 注入给子 Agent 的受控 Gateway MCP 启动配置（不含用户任意 MCP）。
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GatewayMcpBridge {
    pub executable: PathBuf,
    pub db_dir: PathBuf,
    pub caller_task_id: String,
    pub caller_token: String,
}

/// Gateway MCP 工具名（与 mcp.rs 的 tools() 保持一致）。
pub const GATEWAY_MCP_TOOL_NAMES: [&str; 12] = [
    "agent_list",
    "agent_run",
    "agent_continue",
    "agent_wait",
    "agent_status",
    "agent_cancel",
    "agent_steer",
    "agent_events",
    "agent_result",
    "agent_changes",
    "agent_sessions",
    "agent_approval",
];

impl GatewayMcpBridge {
    /// Claude / Pi 风格 inline JSON 配置。
    pub fn claude_mcp_config_json(&self) -> String {
        let mut mcp = Map::new();
        mcp.insert(
            "command".into(),
            serde_json::json!(self.executable.to_string_lossy()),
        );
        mcp.insert(
            "args".into(),
            serde_json::json!(["--db-path", self.db_dir.to_string_lossy(), "mcp-agent"]),
        );
        mcp.insert(
            "env".into(),
            serde_json::json!({
                "MUXLAYER_CALLER_TASK_ID": self.caller_task_id,
                "MUXLAYER_CALLER_TOKEN": self.caller_token,
                "MUXLAYER_AGENT_TASK_ID": self.caller_task_id,
            }),
        );
        serde_json::json!({ "mcpServers": { "muxlayer": mcp } }).to_string()
    }

    pub fn allowed_mcp_tool_names(&self) -> Vec<String> {
        GATEWAY_MCP_TOOL_NAMES
            .iter()
            .map(|name| format!("mcp__muxlayer__{name}"))
            .collect()
    }
}
impl std::fmt::Debug for RunOptions {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("RunOptions")
            .field("agent_id", &self.agent_id)
            .field("task_id", &self.task_id)
            .field("permission", &self.permission)
            .field("cwd", &self.cwd)
            .finish()
    }
}

/// Adapter 上报的一项需要审批的操作（Adapter 无关的统一形态）。
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ApprovalPrompt {
    /// command_execution | file_change | permissions | other
    pub operation: String,
    pub description: String,
    #[serde(default)]
    pub command: Option<String>,
    #[serde(default)]
    pub file_targets: Vec<String>,
    #[serde(default)]
    pub risk_level: String,
    #[serde(default)]
    pub requested_scope: String,
    #[serde(default)]
    pub raw: serde_json::Value,
    #[serde(default)]
    pub native_request_id: Option<String>,
}

/// 审批回调接口：由 Service 实现并传给 Adapter。
pub trait ApprovalSink: Send + Sync {
    fn request(
        &self,
        prompt: ApprovalPrompt,
    ) -> BoxFuture<'_, Result<GatewayApprovalDecision, AgentError>>;
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum GatewayApprovalDecision {
    AllowOnce,
    AllowWithinTask,
    Deny,
    CancelTask,
}
impl GatewayApprovalDecision {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "allow_once" => Some(Self::AllowOnce),
            "allow_within_task" | "allow_task" => Some(Self::AllowWithinTask),
            "deny" => Some(Self::Deny),
            "cancel_task" => Some(Self::CancelTask),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::AllowOnce => "allow_once",
            Self::AllowWithinTask => "allow_within_task",
            Self::Deny => "deny",
            Self::CancelTask => "cancel_task",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalStatus {
    #[default]
    Pending,
    AllowedOnce,
    AllowedTask,
    Denied,
    Cancelled,
    Expired,
}
impl ApprovalStatus {
    pub fn is_pending(self) -> bool {
        matches!(self, Self::Pending)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, specta::Type)]
pub struct ApprovalRequestRecord {
    pub approval_id: String,
    pub root_task_id: String,
    #[serde(default)]
    pub parent_task_id: Option<String>,
    pub task_id: String,
    pub session_id: String,
    pub run_id: String,
    pub agent_id: String,
    #[serde(default)]
    pub caller_id: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    pub operation: String,
    pub requested_scope: String,
    #[serde(default)]
    pub file_targets: Vec<String>,
    #[serde(default)]
    pub command_summary: Option<String>,
    #[serde(default)]
    pub description: String,
    pub risk_level: String,
    pub created_at: String,
    pub expires_at: String,
    #[serde(default)]
    pub status: ApprovalStatus,
    #[serde(default)]
    pub decision: Option<GatewayApprovalDecision>,
    #[serde(default)]
    pub decided_by: Option<String>,
    #[serde(default)]
    pub decided_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ApprovalRespondRequest {
    pub approval_id: String,
    pub decision: String,
    #[serde(default)]
    pub responder: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ApprovalListQuery {
    #[serde(default)]
    pub task_id: Option<String>,
    #[serde(default)]
    pub status: Option<ApprovalStatus>,
    #[serde(default)]
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum WorkspaceMode {
    #[default]
    Current,
    IsolatedWorktree,
}
impl WorkspaceMode {
    pub fn parse(raw: &str) -> Option<Self> {
        match raw {
            "current" | "current_directory" => Some(Self::Current),
            "isolated_worktree" | "worktree" | "isolated-worktree" => Some(Self::IsolatedWorktree),
            _ => None,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Current => "current",
            Self::IsolatedWorktree => "isolated_worktree",
        }
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SteerMode {
    /// 优先原生 Steer，不支持时进入 follow-up 队列。
    #[default]
    Auto,
    /// 只做原生运行中 Steer；不支持则明确报错，不排队。
    Steer,
    /// 不尝试原生 Steer，直接排入当前 Turn 结束后的下一轮。
    FollowUp,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum SteerStatus {
    Accepted,
    Queued,
    Delivered,
    Applied,
    Rejected,
    Expired,
    Cancelled,
    Unsupported,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SteerRequest {
    pub task_id: String,
    pub prompt: String,
    #[serde(default)]
    pub mode: SteerMode,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SteerResponse {
    pub control_id: String,
    pub task_id: String,
    pub status: SteerStatus,
    /// true 仅表示原生 Steer 被 Adapter 接受（不代表已应用）。
    pub native_steer: bool,
    #[serde(default)]
    pub message: String,
    #[serde(default)]
    pub queued_followups: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, specta::Type)]
pub struct WorkspaceIdentity {
    pub workspace_id: String,
    pub canonical_path: String,
    pub is_git: bool,
    #[serde(default)]
    pub repository_id: Option<String>,
    #[serde(default)]
    pub git_common_dir: Option<String>,
    #[serde(default)]
    pub worktree_id: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    #[serde(default)]
    pub base_commit: Option<String>,
    #[serde(default)]
    pub base_tree: Option<String>,
    #[serde(default)]
    pub dirty_state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, specta::Type)]
pub struct WorkspaceLeaseRecord {
    pub lease_id: String,
    pub workspace_id: String,
    pub canonical_path: String,
    /// shared_read | exclusive_write | isolated_worktree
    pub mode: String,
    pub owner_task_id: String,
    #[serde(default)]
    pub root_task_id: Option<String>,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub branch: Option<String>,
    pub created_at: String,
    pub renewed_at: String,
    pub expires_at: String,
    pub state: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, specta::Type)]
pub struct WorktreeInfo {
    pub path: String,
    pub branch: String,
    #[serde(default)]
    pub base_commit: Option<String>,
    #[serde(default)]
    pub task_id: Option<String>,
    pub created_at: String,
    #[serde(default)]
    pub dirty: Option<bool>,
    #[serde(default)]
    pub merged: Option<bool>,
}

/// 运行中控制输入（steer / follow-up）的持久化记录。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, specta::Type)]
pub struct ControlRecord {
    pub control_id: String,
    pub task_id: String,
    pub session_id: String,
    /// steer | follow_up
    pub mode: String,
    /// accepted | queued | delivered | applied | rejected | expired | cancelled | unsupported
    pub status: String,
    pub prompt: String,
    pub created_at: String,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, specta::Type)]
pub struct ChangedFile {
    pub path: String,
    #[serde(default)]
    pub old_path: Option<String>,
    /// added | modified | deleted | renamed | moved | untracked | unavailable
    pub status: String,
    #[serde(default)]
    pub additions: u64,
    #[serde(default)]
    pub deletions: u64,
    #[serde(default)]
    pub binary: bool,
    /// 二进制文件/不可读文件没有行数时给出文件大小（字节）。
    #[serde(default)]
    pub size_bytes: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, specta::Type)]
pub struct ChangesReport {
    pub workspace: String,
    #[serde(default)]
    pub is_git: bool,
    #[serde(default)]
    pub base_commit: Option<String>,
    #[serde(default)]
    pub base_tree: Option<String>,
    #[serde(default)]
    pub head_commit: Option<String>,
    #[serde(default)]
    pub base_dirty: bool,
    #[serde(default)]
    pub files: Vec<ChangedFile>,
    #[serde(default)]
    pub additions: u64,
    #[serde(default)]
    pub deletions: u64,
    #[serde(default)]
    pub untracked: Vec<String>,
    #[serde(default)]
    pub diff: String,
    #[serde(default)]
    pub diff_truncated: bool,
    #[serde(default)]
    pub note: Option<String>,
    #[serde(default)]
    pub captured_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct BudgetSpec {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_depth: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_total_tasks: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_children: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub root_timeout_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, specta::Type)]
pub struct BudgetState {
    pub max_depth: u32,
    pub max_total_tasks: u32,
    pub max_children: u32,
    #[serde(default)]
    pub root_timeout_secs: Option<u64>,
    #[serde(default)]
    pub deadline_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, specta::Type)]
pub struct BudgetUsage {
    pub total_tasks: u32,
    pub active_tasks: u32,
    pub max_depth_used: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, specta::Type)]
pub struct TaskTreeNode {
    pub task_id: String,
    pub session_id: String,
    #[serde(default)]
    pub parent_task_id: Option<String>,
    #[serde(default)]
    pub root_task_id: Option<String>,
    #[serde(default)]
    pub delegation_depth: u32,
    pub agent: String,
    pub state: TaskState,
    pub permission: PermissionMode,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub workspace_mode: WorkspaceMode,
    #[serde(default)]
    pub worktree_path: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    pub prompt_preview: String,
    pub created_at: String,
    #[serde(default)]
    pub started_at: Option<String>,
    #[serde(default)]
    pub finished_at: Option<String>,
    #[serde(default)]
    pub error: Option<AgentError>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, specta::Type)]
pub struct TaskTreeResponse {
    pub root_task_id: String,
    pub tasks: Vec<TaskTreeNode>,
    #[serde(default)]
    pub budget: Option<BudgetState>,
    #[serde(default)]
    pub usage: BudgetUsage,
}

/// ACP 客户端从 `initialize` 协商出的能力（供 Registry 计算 Effective 能力）。
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct NegotiatedCaps {
    #[serde(default)]
    pub protocol_version: Option<u32>,
    #[serde(default)]
    pub load_session: bool,
    #[serde(default)]
    pub agent_name: Option<String>,
    #[serde(default)]
    pub agent_version: Option<String>,
    #[serde(default)]
    pub auth_required: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct AgentDescriptor {
    pub id: String,
    pub name: String,
    pub permissions: Vec<PermissionMode>,
    pub supports_continuation: bool,
    pub supports_cancel: bool,
    #[serde(default)]
    pub aliases: Vec<String>,
    #[serde(default)]
    pub description: String,
    /// "native" | "acp" | "cli"
    #[serde(default)]
    pub protocol: String,
    /// "native-claude" | "native-codex" | "native-pi-rpc" | "acp" | "declarative-cli" | ...
    #[serde(default)]
    pub adapter: String,
    #[serde(default)]
    pub version: Option<String>,
    #[serde(default)]
    pub installed: bool,
    #[serde(default)]
    pub discovery_status: String,
    #[serde(default)]
    pub enabled: bool,
    #[serde(default)]
    pub trusted: bool,
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub capabilities: AgentCapabilities,
    #[serde(default)]
    pub capability_sources: std::collections::BTreeMap<String, CapabilityState>,
    #[serde(default)]
    pub profiles: Vec<AgentProfileSummary>,
    #[serde(default)]
    pub executable: Option<String>,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub website: Option<String>,
    #[serde(default)]
    pub install_hint: Option<String>,
    #[serde(default)]
    pub error: Option<String>,
    /// 写权限的实际强制方式（os_sandbox / native_sandbox / agent_permission / ...）。
    #[serde(default)]
    pub write_enforcement: Option<String>,
}

impl Default for AgentDescriptor {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            permissions: vec![PermissionMode::ReadOnly],
            supports_continuation: false,
            supports_cancel: true,
            aliases: vec![],
            description: String::new(),
            protocol: String::new(),
            adapter: String::new(),
            version: None,
            installed: false,
            discovery_status: String::new(),
            enabled: true,
            trusted: false,
            source: String::new(),
            capabilities: AgentCapabilities::default(),
            capability_sources: std::collections::BTreeMap::new(),
            profiles: vec![],
            executable: None,
            icon: None,
            website: None,
            install_hint: None,
            error: None,
            write_enforcement: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct RunRequest {
    pub agent: String,
    pub cwd: PathBuf,
    pub prompt: String,
    pub permission: PermissionMode,
    /// 整个任务最多跑多少秒。不填就不限时，和旧版本一致。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reasoning_effort: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    /// 调用来源提示（如 "mcp" / "cli" / "desktop"）。仅作观测，绝不用于授权。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<String>,
    /// 调用链深度，由 Gateway 在启动 Adapter 子进程时注入、由 MCP/CLI 读取并回传。
    /// 仅用于阻止无限递归；伪造它只能放宽自己的深度上限，不能提权。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_depth: Option<u32>,
    /// R1：当前目录或隔离 Git Worktree。
    #[serde(default)]
    pub workspace_mode: WorkspaceMode,
    /// R1：根任务预算上限（仅在没有调用方父任务时生效；子任务继承根预算）。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub budget: Option<BudgetSpec>,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ContinueRequest {
    pub session_id: String,
    pub prompt: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timeout_secs: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub caller_depth: Option<u32>,
    /// 请求的权限上限（None = 沿用 Session 权限）。永远不能超过 Session 权限与调用方权限。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub permission: Option<PermissionMode>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Submission {
    pub task_id: String,
    pub session_id: String,
    #[serde(default)]
    pub run_id: String,
    #[serde(default)]
    pub agent: String,
    #[serde(default)]
    pub state: TaskState,
}
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct TaskEvent {
    pub kind: String,
    pub message: String,
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct TaskRecord {
    pub task_id: String,
    pub session_id: String,
    pub prompt: String,
    pub state: TaskState,
    pub thread_id: Option<String>,
    pub turn_id: Option<String>,
    pub final_answer: Option<String>,
    pub error: Option<AgentError>,
    pub events: Vec<TaskEvent>,
    pub cancel_requested: bool,
    pub created_at: String,
    /// Agent 真正开始执行的时间。排队中或没能启动时为空。
    #[serde(default)]
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    #[serde(default)]
    pub timeout_secs: Option<u64>,
    // ---- R0 追加（全部有默认值，旧数据可读）----
    #[serde(default)]
    pub run_id: String,
    #[serde(default)]
    pub request_id: Option<String>,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub caller: Option<String>,
    #[serde(default)]
    pub caller_depth: Option<u32>,
    #[serde(default)]
    pub identity: Option<IdentityRecord>,
    // ---- R1 追加（全部有默认值，旧数据可读）----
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
    pub base_commit: Option<String>,
    #[serde(default)]
    pub base_tree: Option<String>,
    #[serde(default)]
    pub budget: Option<BudgetState>,
    #[serde(default)]
    pub changes: Option<ChangesReport>,
}

/// 任务列表的查询条件。都不填就是全部，新的在前。
#[derive(Debug, Clone, Default, Serialize, Deserialize, specta::Type)]
pub struct TaskQuery {
    #[serde(default)]
    pub states: Vec<TaskState>,
    #[serde(default)]
    pub agent: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub offset: u32,
    #[serde(default)]
    pub limit: Option<u32>,
}

pub const TASK_PAGE_DEFAULT: u32 = 50;
pub const TASK_PAGE_MAX: u32 = 200;
const PROMPT_PREVIEW_CHARS: usize = 160;

impl TaskQuery {
    pub fn page_size(&self) -> u32 {
        self.limit
            .unwrap_or(TASK_PAGE_DEFAULT)
            .clamp(1, TASK_PAGE_MAX)
    }
}

/// 列表里的一条任务。不带完整提示词、回答和过程事件，那些用 `agent_status` 取。
#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct TaskSummary {
    pub task_id: String,
    pub session_id: String,
    pub agent: String,
    pub state: TaskState,
    pub prompt_preview: String,
    pub cancel_requested: bool,
    pub created_at: String,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub timeout_secs: Option<u32>,
    pub has_final_answer: bool,
    pub error: Option<AgentError>,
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
    pub model: Option<String>,
    #[serde(default)]
    pub has_changes: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, specta::Type)]
pub struct TaskPage {
    pub tasks: Vec<TaskSummary>,
    pub total: u32,
    pub next_offset: Option<u32>,
    /// 不受筛选影响的未结束任务数。
    pub running: u32,
}

/// 任务列表摘要：折叠换行和连续空白后取前 160 字符，保证多行 prompt 的关键标识
/// 也能出现在列表/可访问名称中（仅取首行会漏掉第二行的重要标记）。
pub(crate) fn prompt_preview(prompt: &str) -> String {
    let collapsed = prompt.split_whitespace().collect::<Vec<_>>().join(" ");
    crate::security::redaction::redact_text(&collapsed)
        .chars()
        .take(PROMPT_PREVIEW_CHARS)
        .collect()
}

impl TaskSummary {
    pub fn new(task: &TaskRecord, agent: &str) -> Self {
        Self {
            task_id: task.task_id.clone(),
            session_id: task.session_id.clone(),
            agent: agent.to_string(),
            state: task.state,
            prompt_preview: prompt_preview(&task.prompt),
            cancel_requested: task.cancel_requested,
            created_at: task.created_at.clone(),
            started_at: task.started_at.clone(),
            finished_at: task.finished_at.clone(),
            timeout_secs: task.timeout_secs.map(|secs| secs as u32),
            has_final_answer: task.final_answer.is_some(),
            error: task.error.clone(),
            permission: task.permission,
            root_task_id: task.root_task_id.clone(),
            parent_task_id: task.parent_task_id.clone(),
            delegation_depth: task.delegation_depth,
            workspace_id: task.workspace_id.clone(),
            workspace_mode: task.workspace_mode,
            worktree_path: task.worktree_path.clone(),
            model: task.model.clone(),
            has_changes: task
                .changes
                .as_ref()
                .is_some_and(|changes| !changes.files.is_empty()),
        }
    }
}

/// 筛选、排序、分页。服务在线和直接读库走同一套规则。
pub fn page_tasks(tasks: impl Iterator<Item = TaskSummary>, query: &TaskQuery) -> TaskPage {
    let mut running = 0_u32;
    let mut matching: Vec<TaskSummary> = tasks
        .inspect(|task| running += u32::from(!task.state.is_terminal()))
        .filter(|task| query.states.is_empty() || query.states.contains(&task.state))
        .filter(|task| {
            query
                .agent
                .as_ref()
                .is_none_or(|agent| *agent == task.agent)
        })
        .filter(|task| {
            query
                .session_id
                .as_ref()
                .is_none_or(|session| *session == task.session_id)
        })
        .collect();
    matching.sort_by(|left, right| {
        (&right.created_at, &right.task_id).cmp(&(&left.created_at, &left.task_id))
    });
    let total = matching.len() as u32;
    let page: Vec<TaskSummary> = matching
        .into_iter()
        .skip(query.offset as usize)
        .take(query.page_size() as usize)
        .collect();
    let end = query.offset.saturating_add(page.len() as u32);
    TaskPage {
        next_offset: (end < total && !page.is_empty()).then_some(end),
        tasks: page,
        total,
        running,
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SessionRecord {
    pub session_id: String,
    pub agent: String,
    pub cwd: PathBuf,
    pub permission: PermissionMode,
    pub thread_id: Option<String>,
    pub active_task_id: Option<String>,
    pub task_ids: Vec<String>,
    pub created_at: String,
    #[serde(default)]
    pub installation_id: Option<String>,
    #[serde(default)]
    pub adapter_id: Option<String>,
    #[serde(default)]
    pub profile_id: Option<String>,
    #[serde(default)]
    pub model: Option<String>,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub reasoning_effort: Option<String>,
    #[serde(default)]
    pub workspace_id: Option<String>,
    #[serde(default)]
    pub workspace_mode: WorkspaceMode,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TurnOutcome {
    Completed,
    Failed,
    Cancelled,
    Interrupted,
    Unknown,
}
#[derive(Debug, Clone)]
pub enum AdapterEvent {
    TurnFinished {
        thread_id: String,
        turn_id: String,
        outcome: TurnOutcome,
        final_answer: Option<String>,
        error: Option<AgentError>,
    },
    Progress {
        thread_id: String,
        turn_id: String,
        kind: String,
        message: String,
    },
    ProcessExited {
        message: String,
    },
}
/// Each connection belongs exclusively to one service session. Methods must allow
/// `next_event` and `interrupt` to execute concurrently. Drop must terminate child resources.
pub trait AgentAdapter: Send + Sync {
    fn start_thread<'a>(&'a self, cwd: &'a Path) -> BoxFuture<'a, Result<String, AgentError>>;
    fn resume_thread<'a>(
        &'a self,
        thread_id: &'a str,
        cwd: &'a Path,
    ) -> BoxFuture<'a, Result<(), AgentError>>;
    fn start_turn<'a>(
        &'a self,
        thread_id: &'a str,
        prompt: &'a str,
    ) -> BoxFuture<'a, Result<String, AgentError>>;
    fn next_event(&self) -> BoxFuture<'_, Result<AdapterEvent, AgentError>>;
    fn interrupt<'a>(
        &'a self,
        thread_id: &'a str,
        turn_id: &'a str,
    ) -> BoxFuture<'a, Result<(), AgentError>>;
    fn shutdown(&self) -> BoxFuture<'_, Result<(), AgentError>>;
    /// Agent 通过官方协议回报的真实运行身份（模型 / Provider）。默认无法查证。
    fn reported_identity(&self) -> BoxFuture<'_, Option<IdentityReport>> {
        Box::pin(async { None })
    }
    /// 原生 Session ID（若有）。CLI / Pi 等在首次 Turn 后才拿到的实现用它回报，
    /// 服务据此更新持久化的原生 Session 映射；未实现/无变化返回 None。
    fn native_session_id(&self) -> BoxFuture<'_, Option<String>> {
        Box::pin(async { None })
    }
    /// 原生运行中 Steer。只有真实支持并且当前 Turn 仍可接收时返回 Ok；
    /// 不支持/当前 Turn 已结束返回 UnsupportedCapability，不伪造成功。
    fn steer<'a>(
        &'a self,
        thread_id: &'a str,
        turn_id: &'a str,
        prompt: &'a str,
    ) -> BoxFuture<'a, Result<(), AgentError>> {
        let _ = (thread_id, turn_id, prompt);
        Box::pin(async {
            Err(AgentError::new(
                ErrorCode::UnsupportedCapability,
                "agent does not support native in-turn steer",
            ))
        })
    }
}
/// 服务重启后对账时，由 Adapter 通过官方协议查到的真实终局。
/// `None` 表示无法查证（例如 provider 进程随服务一起退出且没有耐久查询入口）。
pub struct RecoveredTurn {
    pub outcome: TurnOutcome,
    pub final_answer: Option<String>,
    pub error: Option<AgentError>,
}

pub trait AdapterFactory: Send + Sync {
    fn descriptor(&self) -> AgentDescriptor;
    fn connect(&self) -> BoxFuture<'_, Result<Arc<dyn AgentAdapter>, AgentError>>;
    /// 带本次任务非敏感运行参数的连接入口。默认退化为 `connect`。
    fn connect_with(
        &self,
        options: &RunOptions,
    ) -> BoxFuture<'_, Result<Arc<dyn AgentAdapter>, AgentError>> {
        let _ = options;
        self.connect()
    }
    /// 只读对账：查证一个未被服务观察到终局的 Turn 的真实状态。
    /// 默认实现返回 `None`（无法查证），调用方必须退化为 `interrupted`。
    /// 实现不得借对账重新执行任务。
    #[allow(unused_variables)]
    fn reconcile<'a>(
        &'a self,
        session: &'a SessionRecord,
        task: &'a TaskRecord,
    ) -> BoxFuture<'a, Result<Option<RecoveredTurn>, AgentError>> {
        Box::pin(async { Ok(None) })
    }
}

/// 持久化事件（`agent_events` 表）。seq 在每个 task 内单调递增，作为增量游标。
#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, specta::Type)]
pub struct RegistryAgentState {
    pub agent_id: String,
    pub enabled: bool,
    /// 用户确认信任时该来源内容的 sha256；内容变化后需重新确认。
    pub trusted_sha256: Option<String>,
    pub trusted_at: Option<String>,
    pub updated_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, specta::Type)]
pub struct DiscoveryCacheRecord {
    pub agent_id: String,
    pub status: String,
    pub path: Option<String>,
    pub realpath: Option<String>,
    pub version: Option<String>,
    pub source: Option<String>,
    pub error: Option<String>,
    pub probed_at: String,
    /// SHA-256 of the discovered executable content at probe time.
    #[serde(default)]
    pub executable_sha256: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default, PartialEq, Eq, specta::Type)]
pub struct RequestRecord {
    pub request_id: String,
    pub task_id: String,
    pub session_id: String,
    pub fingerprint: String,
    pub created_at: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, specta::Type)]
pub struct AgentEventRecord {
    pub event_id: String,
    pub task_id: String,
    pub session_id: String,
    #[serde(default)]
    pub run_id: String,
    pub seq: u64,
    pub ts: String,
    /// task.created / task.started / message.delta / message.completed / task.completed ...
    pub kind: String,
    pub payload: serde_json::Value,
    /// raw | normalized | inferred | unavailable
    #[serde(default)]
    pub source: String,
    #[serde(default)]
    pub truncated: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct EventsQuery {
    pub task_id: String,
    #[serde(default)]
    pub after_seq: u64,
    #[serde(default)]
    pub limit: Option<u32>,
    #[serde(default)]
    pub wait_ms: Option<u64>,
    #[serde(default)]
    pub types: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct EventsPage {
    pub task_id: String,
    pub events: Vec<AgentEventRecord>,
    pub next_seq: u64,
    pub has_more: bool,
    pub terminal: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct WaitRequest {
    pub task_id: String,
    #[serde(default)]
    pub wait_secs: Option<u64>,
    #[serde(default)]
    pub return_on_progress: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WaitResponse {
    pub task_id: String,
    pub state: TaskState,
    pub terminal: bool,
    /// 等待期间状态或事件是否发生变化。
    pub changed: bool,
    #[serde(default)]
    pub state_changed: bool,
    pub last_seq: u64,
    /// 等待超时而不是任务终态。等待超时不取消底层任务。
    pub wait_timed_out: bool,
}

/// `agent_status` 的分页查询参数。单位是 Unicode 标量值（chars），
/// 分页只做切片，调用方按 offset 顺序拼接即可精确还原原文。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusQuery {
    pub task_id: String,
    #[serde(default)]
    pub final_answer_offset: usize,
    /// 未提供时返回 `final_answer` 的全部剩余内容（不静默截断）。
    #[serde(default)]
    pub final_answer_limit: Option<usize>,
    #[serde(default)]
    pub events_offset: usize,
    /// 未提供时不返回过程事件，只报告 `events_total` 与 `events_next_offset`。
    #[serde(default)]
    pub events_limit: Option<usize>,
}

/// 完整 `TaskRecord` + 明确的分页元数据。`final_answer` / `events` 的裁剪只发生在
/// 调用方显式给出 limit 时，并且总是同时报告总长度与下一页位置。
pub fn project_status(task: &TaskRecord, query: &StatusQuery) -> serde_json::Value {
    let mut value = serde_json::to_value(task).expect("TaskRecord is serializable");
    let answer = task.final_answer.clone().unwrap_or_default();
    let total = answer.chars().count();
    let offset = query.final_answer_offset.min(total);
    let limit = query.final_answer_limit.unwrap_or(total - offset);
    let slice: String = answer.chars().skip(offset).take(limit).collect();
    let end = offset + slice.chars().count();
    let next = (end < total).then_some(end);
    value["final_answer"] = if task.final_answer.is_some() {
        serde_json::Value::String(slice)
    } else {
        serde_json::Value::Null
    };
    value["final_answer_offset"] = offset.into();
    value["final_answer_total_chars"] = total.into();
    value["final_answer_next_offset"] = match next {
        Some(next) => next.into(),
        None => serde_json::Value::Null,
    };
    value["final_answer_complete"] = next.is_none().into();

    let events_total = task.events.len();
    let events_offset = query.events_offset.min(events_total);
    let events: &[TaskEvent] = match query.events_limit {
        Some(limit) => {
            let end = events_offset.saturating_add(limit).min(events_total);
            &task.events[events_offset..end]
        }
        None => &[],
    };
    let events_end = events_offset + events.len();
    value["events"] = serde_json::to_value(events).expect("events are serializable");
    value["events_offset"] = events_offset.into();
    value["events_total"] = events_total.into();
    value["events_included"] = query.events_limit.is_some().into();
    value["events_next_offset"] = match (query.events_limit.is_some(), events_end < events_total) {
        // 调用方没要事件，但仍有事件可读：从 0 开始就是下一页。
        (false, true) => 0usize.into(),
        (true, true) => events_end.into(),
        _ => serde_json::Value::Null,
    };
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn task(answer: Option<&str>, events: usize) -> TaskRecord {
        TaskRecord {
            task_id: "t1".into(),
            session_id: "s1".into(),
            prompt: "audit".into(),
            state: TaskState::Completed,
            thread_id: Some("thread".into()),
            turn_id: Some("turn".into()),
            final_answer: answer.map(str::to_owned),
            error: None,
            events: (0..events)
                .map(|i| TaskEvent {
                    kind: "assistant".into(),
                    message: format!("event {i}"),
                })
                .collect(),
            cancel_requested: false,
            created_at: "2026-01-01T00:00:00Z".into(),
            started_at: None,
            timeout_secs: None,
            finished_at: Some("2026-01-01T00:01:00Z".into()),

            ..Default::default()
        }
    }

    fn query(task_id: &str) -> StatusQuery {
        StatusQuery {
            task_id: task_id.into(),
            final_answer_offset: 0,
            final_answer_limit: None,
            events_offset: 0,
            events_limit: None,
        }
    }

    #[test]
    fn default_status_returns_the_whole_answer_without_truncation() {
        let answer = "答案 ".repeat(3000) + "end";
        let projected = project_status(&task(Some(&answer), 4), &query("t1"));
        assert_eq!(projected["final_answer"], serde_json::json!(answer));
        assert_eq!(
            projected["final_answer_total_chars"],
            answer.chars().count()
        );
        assert_eq!(projected["final_answer_complete"], serde_json::json!(true));
        assert_eq!(
            projected["final_answer_next_offset"],
            serde_json::Value::Null
        );
        // 没有显式要事件时不返回过程事件，但必须报告总数与下一页位置。
        assert_eq!(projected["events"], serde_json::json!([]));
        assert_eq!(projected["events_total"], 4);
        assert_eq!(projected["events_included"], false);
        assert_eq!(projected["events_next_offset"], 0);
    }

    #[test]
    fn paginated_reads_reassemble_the_exact_original_text() {
        let answer: String = "审计结论：权限边界 abc\n".repeat(37) + "中文尾";
        let expected: Vec<char> = answer.chars().collect();
        let mut rebuilt = String::new();
        let mut offset = 0;
        loop {
            let mut q = query("t1");
            q.final_answer_offset = offset;
            q.final_answer_limit = Some(13);
            let projected = project_status(&task(Some(&answer), 0), &q);
            rebuilt.push_str(projected["final_answer"].as_str().unwrap());
            assert_eq!(projected["final_answer_offset"], offset);
            assert_eq!(projected["final_answer_total_chars"], expected.len());
            match projected["final_answer_next_offset"].as_u64() {
                Some(next) => {
                    assert_eq!(next as usize, offset + 13);
                    assert_eq!(projected["final_answer_complete"], false);
                    offset = next as usize;
                }
                None => {
                    assert_eq!(projected["final_answer_complete"], true);
                    break;
                }
            }
        }
        assert_eq!(rebuilt, answer);

        // 越界 offset 得到空串且标记完成，不 panic、不返回旧内容。
        let mut q = query("t1");
        q.final_answer_offset = expected.len() + 100;
        let projected = project_status(&task(Some(&answer), 0), &q);
        assert_eq!(projected["final_answer"], "");
        assert_eq!(projected["final_answer_complete"], true);
    }

    #[test]
    fn oversized_event_limit_does_not_overflow() {
        let mut q = query("t1");
        q.events_offset = 1;
        q.events_limit = Some(usize::MAX);
        assert_eq!(
            project_status(&task(Some("done"), 2), &q)["events"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
    }

    #[test]
    fn event_pages_are_explicit_about_what_is_omitted() {
        let mut q = query("t1");
        q.events_limit = Some(2);
        let projected = project_status(&task(Some("done"), 5), &q);
        assert_eq!(projected["events"].as_array().unwrap().len(), 2);
        assert_eq!(projected["events_total"], 5);
        assert_eq!(projected["events_included"], true);
        assert_eq!(projected["events_next_offset"], 2);

        q.events_offset = 4;
        let projected = project_status(&task(Some("done"), 5), &q);
        assert_eq!(projected["events"].as_array().unwrap().len(), 1);
        assert_eq!(projected["events_next_offset"], serde_json::Value::Null);
    }

    #[test]
    fn a_task_without_an_answer_reports_null_and_zero() {
        let projected = project_status(&task(None, 0), &query("t1"));
        assert_eq!(projected["final_answer"], serde_json::Value::Null);
        assert_eq!(projected["final_answer_total_chars"], 0);
        assert_eq!(projected["final_answer_complete"], true);
    }

    #[test]
    fn task_pages_filter_sort_and_count_running_tasks() {
        let summary = |id: &str, created: &str, state: TaskState, agent: &str| {
            let mut task = task(None, 0);
            task.task_id = id.into();
            task.created_at = created.into();
            task.state = state;
            task.prompt = "\naudit\nsecond  line\nthird".into();
            TaskSummary::new(&task, agent)
        };
        let all = vec![
            summary("a", "2026-01-01", TaskState::Completed, "codex-native"),
            summary("b", "2026-01-03", TaskState::Running, "claude-code"),
            summary("c", "2026-01-02", TaskState::Failed, "codex-native"),
        ];
        let page = page_tasks(
            all.clone().into_iter(),
            &TaskQuery {
                limit: Some(2),
                ..TaskQuery::default()
            },
        );
        let ids = |page: &TaskPage| -> Vec<String> {
            page.tasks.iter().map(|task| task.task_id.clone()).collect()
        };
        assert_eq!(ids(&page), ["b", "c"]);
        assert_eq!(
            (page.total, page.next_offset, page.running),
            (3, Some(2), 1)
        );
        assert_eq!(page.tasks[0].prompt_preview, "audit second line third");
        let long = TaskSummary::new(
            &TaskRecord {
                prompt: format!("{}\nsecond {}", "x".repeat(300), "y".repeat(300)),
                ..task(None, 0)
            },
            "codex-native",
        );
        assert!(long.prompt_preview.starts_with("xxx"));
        assert_eq!(long.prompt_preview.chars().count(), PROMPT_PREVIEW_CHARS);
        let marker = TaskSummary::new(
            &TaskRecord {
                prompt: "按顺序执行：\nS12-WORK-abc".into(),
                ..task(None, 0)
            },
            "codex-native",
        );
        assert!(marker.prompt_preview.contains("S12-WORK-abc"));
        let codex = page_tasks(
            all.into_iter(),
            &TaskQuery {
                agent: Some("codex-native".into()),
                states: vec![TaskState::Failed, TaskState::Running],
                ..TaskQuery::default()
            },
        );
        assert_eq!(ids(&codex), ["c"]);
        assert_eq!(codex.running, 1);
    }

    #[test]
    fn older_peers_can_still_read_errors_and_requests() {
        let plain = serde_json::to_value(AgentError::new(ErrorCode::Adapter, "x")).unwrap();
        assert_eq!(
            plain,
            serde_json::json!({"code": "adapter", "message": "x"})
        );
        let old: AgentError = serde_json::from_value(plain).unwrap();
        assert!(!old.timed_out);
        let request: RunRequest = serde_json::from_value(serde_json::json!({
            "agent": "codex-native", "cwd": "/tmp", "prompt": "p", "permission": "read_only"
        }))
        .unwrap();
        assert_eq!(request.timeout_secs, None);
    }
}
