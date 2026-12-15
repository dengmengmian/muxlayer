use serde::{Deserialize, Serialize};
use specta::Type;

pub const LIST_DEFAULT: u32 = 50;
pub const LIST_MAX: u32 = 100;
pub const READ_DEFAULT: u32 = 30;
pub const READ_MAX: u32 = 50;
pub const TEXT_MAX: usize = 8_000;
pub const TOOL_MAX: usize = 2_000;
pub const SUMMARY_MAX: usize = 160;
pub const TITLE_MAX: usize = 120;
pub const ERROR_MAX: usize = 300;

pub const RUNTIME_UNKNOWN: &str = "unknown";

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SessionIdentity {
    pub device_id: String,
    pub agent: String,
    pub native_session_id: String,
    pub namespace: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SessionCapabilities {
    pub discover: bool,
    pub read_history: bool,
    pub native_resume_supported: bool,
    /// 接着执行一条停下的任务。
    pub muxlayer_resume: bool,
    /// 只恢复和 Runtime 的连接，不启动进程，不执行任务。
    pub muxlayer_reconnect: bool,
    /// 在 Runtime 里重新打开会话，必要时启动 Runtime，不执行任务。
    pub muxlayer_open: bool,
    pub muxlayer_attach: bool,
    pub muxlayer_submit: bool,
    pub muxlayer_steer: bool,
    pub muxlayer_interrupt: bool,
    pub muxlayer_approval: bool,
    pub muxlayer_clarification: bool,
}

impl SessionCapabilities {
    /// Phase 1 实际能做的只有发现和读取。原生是否具备 resume 与 MuxLayer
    /// 有没有实现，分成两个字段。
    pub fn for_agent(agent: &str) -> Self {
        let native_resume = matches!(agent, "codeleveler" | "claude-code" | "codex");
        Self {
            discover: native_resume,
            read_history: native_resume,
            native_resume_supported: native_resume,
            muxlayer_resume: false,
            muxlayer_reconnect: false,
            muxlayer_open: false,
            muxlayer_attach: false,
            muxlayer_submit: false,
            muxlayer_steer: false,
            muxlayer_interrupt: false,
            muxlayer_approval: false,
            muxlayer_clarification: false,
        }
    }
}

/// 会话为什么需要用户处理。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AttentionReason {
    Approval,
    Clarification,
    OutcomeUnknown,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq, Eq)]
pub struct SessionAttention {
    pub agent: String,
    pub native_session_id: String,
    pub namespace: String,
    pub reasons: Vec<AttentionReason>,
}

/// 列表按什么排的。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SessionSort {
    /// 会话最近更新时间倒序，没有时间的排在最后。
    UpdatedAtDesc,
}

/// 在终端里恢复会话的命令。没有可靠恢复方式的客户端返回空。
/// 编号里有 shell 会解释的字符时也返回空，不拼出不安全的命令。
pub fn resume_command(client: &str, session_id: &str) -> Option<String> {
    let safe = !session_id.is_empty()
        && !session_id.starts_with('-')
        && session_id
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.' | ':'));
    if !safe {
        return None;
    }
    match client {
        "claude-code" | "claude_session" => Some(format!("claude --resume {session_id}")),
        "codex" | "codex_session" => Some(format!("codex resume {session_id}")),
        _ => None,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SessionListQuery {
    pub agent: Option<String>,
    pub project: Option<String>,
    pub search: Option<String>,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SessionListItem {
    pub device_id: String,
    pub agent: String,
    pub native_session_id: String,
    pub namespace: String,
    pub title: String,
    pub title_source: String,
    pub project: String,
    pub cwd: String,
    pub created_at: Option<String>,
    pub updated_at: Option<String>,
    pub last_message_summary: Option<String>,
    pub read_status: String,
    pub source_availability: String,
    pub last_error: Option<String>,
    pub native_history_status: String,
    pub native_status_source: String,
    pub runtime_status: String,
    pub runtime_verified: bool,
    pub conflict: bool,
    pub source_path: String,
    pub message_count: i64,
    pub bad_line_count: i64,
    pub capabilities: SessionCapabilities,
    pub attention: Vec<AttentionReason>,
    pub resume_command: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SourceError {
    pub agent: String,
    pub path: String,
    pub availability: String,
    pub message: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct AgentScanNote {
    pub agent: String,
    pub availability: String,
    pub root: String,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ScanReport {
    pub status: String,
    pub previous_status: Option<String>,
    pub started_at: Option<String>,
    pub finished_at: Option<String>,
    pub sessions_seen: i64,
    pub source_errors: Vec<SourceError>,
    pub agents: Vec<AgentScanNote>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SessionListPage {
    pub device_id: String,
    pub items: Vec<SessionListItem>,
    pub next_cursor: Option<String>,
    pub sort: SessionSort,
    /// 本机所有需要用户处理的会话，不受筛选和分页影响。
    pub attention: Vec<SessionAttention>,
    pub attention_total: u32,
    pub scan: ScanReport,
    pub source_errors: Vec<SourceError>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SessionReadQuery {
    pub device_id: Option<String>,
    pub agent: String,
    pub native_session_id: String,
    pub namespace: String,
    pub cursor: Option<String>,
    pub limit: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct HistoryMessage {
    pub id: String,
    pub role: String,
    pub kind: String,
    pub text: String,
    pub text_truncated: bool,
    pub tool_name: Option<String>,
    pub tool_detail: Option<String>,
    pub tool_detail_truncated: bool,
    pub created_at: Option<String>,
    pub auxiliary: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SessionReadPage {
    pub device_id: String,
    pub agent: String,
    pub native_session_id: String,
    pub namespace: String,
    pub messages: Vec<HistoryMessage>,
    pub older_cursor: Option<String>,
    pub read_status: String,
    pub source_availability: String,
    pub error: Option<String>,
    pub native_history_status: String,
    pub native_status_source: String,
    pub runtime_status: String,
    pub runtime_verified: bool,
}

pub fn clamp_limit(requested: Option<u32>, default: u32, max: u32) -> u32 {
    requested.unwrap_or(default).clamp(1, max)
}

pub fn bound_text(input: &str, max_chars: usize) -> (String, bool) {
    let mut out = String::new();
    let mut truncated = false;
    for (index, ch) in input.chars().enumerate() {
        if index >= max_chars {
            truncated = true;
            break;
        }
        out.push(ch);
    }
    (out, truncated)
}

pub fn one_line(input: &str, max_chars: usize) -> String {
    let line = input
        .lines()
        .find(|line| !line.trim().is_empty())
        .unwrap_or("");
    bound_text(line.trim(), max_chars).0
}

pub fn clip_error(input: &str) -> String {
    bound_text(input, ERROR_MAX).0
}
