use serde_json::Value;

use super::model::{bound_text, one_line, HistoryMessage, TEXT_MAX, TITLE_MAX, TOOL_MAX};

#[derive(Debug, Clone)]
pub struct ParsedRecord {
    pub native_id: String,
    pub role: String,
    pub kind: String,
    pub text: String,
    pub tool_name: Option<String>,
    pub tool_detail: Option<String>,
    pub created_at: Option<String>,
    pub auxiliary: bool,
    /// 扫描器按 role 过滤展示，这个标记只说明解析时把它当成了对话记录。
    #[allow(dead_code)]
    pub conversational: bool,
}

pub fn history_from_record(record: &ParsedRecord) -> HistoryMessage {
    let (text, text_truncated) = bound_text(&record.text, TEXT_MAX);
    let (tool_detail, tool_detail_truncated) = match &record.tool_detail {
        Some(detail) => {
            let (bounded, truncated) = bound_text(detail, TOOL_MAX);
            (Some(bounded), truncated)
        }
        None => (None, false),
    };
    HistoryMessage {
        id: record.native_id.clone(),
        role: record.role.clone(),
        kind: record.kind.clone(),
        text,
        text_truncated,
        tool_name: record.tool_name.clone(),
        tool_detail,
        tool_detail_truncated,
        created_at: record.created_at.clone(),
        auxiliary: record.auxiliary,
    }
}

pub fn title_from_text(text: &str) -> Option<String> {
    let title = one_line(text, TITLE_MAX);
    if title.is_empty() {
        None
    } else {
        Some(title)
    }
}

pub fn parse_codeleveler_payload(
    row_id: i64,
    payload: &str,
    created_at: Option<String>,
) -> ParsedRecord {
    let native_id = format!("m:{row_id}");
    let Ok(value) = serde_json::from_str::<Value>(payload) else {
        return unknown(native_id, created_at, "payload is not json");
    };
    let role = value
        .get("role")
        .and_then(|item| item.as_str())
        .unwrap_or("");
    let origin = value
        .get("origin")
        .and_then(|item| item.get("kind"))
        .and_then(|item| item.as_str());
    let auxiliary = matches!(
        origin,
        Some(
            "protocol_repair" | "runtime_notice" | "background_task_results" | "compaction_summary"
        )
    );
    let (text, tool_name, tool_detail, kind) = content_parts(value.get("content"));
    let (role, kind, auxiliary) = match role {
        "user" if auxiliary => ("system".into(), "system".into(), true),
        "user" => (
            "user".into(),
            if kind == "tool_result" {
                "tool_result".into()
            } else {
                "text".into()
            },
            false,
        ),
        "assistant" => (
            "assistant".into(),
            if tool_name.is_some() && text.is_empty() {
                "tool_call".into()
            } else {
                "text".into()
            },
            false,
        ),
        "tool" => ("tool".into(), "tool_result".into(), false),
        "system" => ("system".into(), "system".into(), true),
        _ => ("unknown".into(), "unknown".into(), false),
    };
    let user_tool = role == "user" && kind == "tool_result";
    let role = if user_tool { "tool".into() } else { role };
    ParsedRecord {
        native_id,
        role,
        kind,
        text,
        tool_name,
        tool_detail,
        created_at,
        auxiliary,
        conversational: true,
    }
}

fn content_parts(content: Option<&Value>) -> (String, Option<String>, Option<String>, String) {
    let Some(content) = content else {
        return (String::new(), None, None, "text".into());
    };
    if let Some(text) = content.as_str() {
        return (text.to_string(), None, None, "text".into());
    }
    let Some(parts) = content.as_array() else {
        return (String::new(), None, None, "unknown".into());
    };
    let mut text = Vec::new();
    let mut tool_name = None;
    let mut tool_detail = Vec::new();
    let mut saw_tool = false;
    let mut saw_result = false;
    for part in parts {
        let part_type = part
            .get("type")
            .and_then(|item| item.as_str())
            .unwrap_or("");
        match part_type {
            "text" | "input_text" | "output_text" => {
                if let Some(value) = part.get("text").and_then(|item| item.as_str()) {
                    text.push(value.to_string());
                }
            }
            "reasoning" | "thinking" => {
                if let Some(value) = part.get("text").and_then(|item| item.as_str()) {
                    if !value.is_empty() {
                        text.push(value.to_string());
                    }
                }
            }
            "tool_call" => {
                saw_tool = true;
                if let Some(call) = part.get("call") {
                    if tool_name.is_none() {
                        tool_name = call
                            .get("name")
                            .and_then(|item| item.as_str())
                            .map(str::to_string);
                    }
                    tool_detail.push(compact_json(call.get("arguments")));
                }
            }
            "tool_use" => {
                saw_tool = true;
                if tool_name.is_none() {
                    tool_name = part
                        .get("name")
                        .and_then(|item| item.as_str())
                        .map(str::to_string);
                }
                tool_detail.push(compact_json(part.get("input")));
            }
            "tool_result" => {
                saw_result = true;
                let body = part.get("content").or_else(|| part.get("result"));
                tool_detail.push(value_text(body));
            }
            "image" => {}
            _ => {}
        }
    }
    let kind = if saw_result {
        "tool_result"
    } else if saw_tool {
        "tool_call"
    } else {
        "text"
    };
    (
        text.join("\n"),
        tool_name,
        if tool_detail.is_empty() {
            None
        } else {
            Some(tool_detail.join("\n"))
        },
        kind.into(),
    )
}

pub fn parse_claude_line(value: &Value, fallback_id: &str) -> Option<ParsedRecord> {
    let record_type = value
        .get("type")
        .and_then(|item| item.as_str())
        .unwrap_or("");
    if matches!(
        record_type,
        "attachment"
            | "file-history-snapshot"
            | "api-request"
            | "api-request-blob"
            | "api-request-shape"
            | "atis-latch"
            | "last-prompt"
            | "mode"
            | "ai-title"
            | "summary"
            | "permission-mode"
            | "queue-operation"
            | "progress"
    ) {
        return None;
    }
    let created_at = value
        .get("timestamp")
        .and_then(|item| item.as_str())
        .map(str::to_string);
    let auxiliary = value.get("isSidechain").and_then(|item| item.as_bool()) == Some(true)
        || value.get("isMeta").and_then(|item| item.as_bool()) == Some(true);
    let native_id = value
        .get("uuid")
        .and_then(|item| item.as_str())
        .filter(|item| !item.is_empty())
        .unwrap_or(fallback_id)
        .to_string();
    if record_type == "system" {
        let text = value
            .get("content")
            .and_then(|item| item.as_str())
            .unwrap_or("")
            .to_string();
        return Some(ParsedRecord {
            native_id,
            role: "system".into(),
            kind: "system".into(),
            text,
            tool_name: None,
            tool_detail: None,
            created_at,
            auxiliary: true,
            conversational: true,
        });
    }
    if record_type != "user" && record_type != "assistant" {
        return None;
    }
    let message = value.get("message");
    let content = message
        .and_then(|item| item.get("content"))
        .or_else(|| value.get("content"));
    let (text, tool_name, tool_detail, kind) = content_parts(content);
    let role = if kind == "tool_result" {
        "tool"
    } else if auxiliary {
        "system"
    } else if record_type == "assistant" {
        "assistant"
    } else {
        "user"
    };
    Some(ParsedRecord {
        native_id,
        role: role.into(),
        kind: if auxiliary && kind == "text" {
            "system".into()
        } else {
            kind
        },
        text,
        tool_name,
        tool_detail,
        created_at,
        auxiliary,
        conversational: true,
    })
}

pub fn claude_session_id(value: &Value) -> Option<String> {
    value
        .get("sessionId")
        .and_then(|item| item.as_str())
        .filter(|item| !item.is_empty())
        .map(str::to_string)
}

pub fn claude_title(value: &Value) -> Option<String> {
    if value.get("type").and_then(|item| item.as_str()) != Some("ai-title") {
        return None;
    }
    value
        .get("aiTitle")
        .and_then(|item| item.as_str())
        .and_then(title_from_text)
}

pub fn claude_cwd(value: &Value) -> Option<String> {
    value
        .get("cwd")
        .and_then(|item| item.as_str())
        .filter(|item| !item.is_empty())
        .map(str::to_string)
}

#[derive(Debug, Clone)]
pub struct CodexLine {
    pub record: Option<ParsedRecord>,
    pub session_id: Option<String>,
    pub cwd: Option<String>,
    pub timestamp: Option<String>,
    pub parent_thread_id: Option<String>,
    pub thread_source: Option<String>,
    pub lifecycle: Option<String>,
    pub origin: &'static str,
}

pub fn parse_codex_line(value: &Value, fallback_id: &str) -> CodexLine {
    let timestamp = value
        .get("timestamp")
        .and_then(|item| item.as_str())
        .map(str::to_string);
    let record_type = value
        .get("type")
        .and_then(|item| item.as_str())
        .unwrap_or("");
    let payload = value.get("payload");
    if record_type == "session_meta" {
        let payload = payload.cloned().unwrap_or(Value::Null);
        return CodexLine {
            record: None,
            session_id: payload
                .get("id")
                .and_then(|item| item.as_str())
                .filter(|item| !item.is_empty())
                .map(str::to_string),
            cwd: payload
                .get("cwd")
                .and_then(|item| item.as_str())
                .filter(|item| !item.is_empty())
                .map(str::to_string),
            timestamp: payload
                .get("timestamp")
                .and_then(|item| item.as_str())
                .map(str::to_string)
                .or(timestamp),
            parent_thread_id: payload
                .get("parent_thread_id")
                .and_then(|item| item.as_str())
                .map(str::to_string),
            thread_source: payload
                .get("thread_source")
                .and_then(|item| item.as_str())
                .map(str::to_string),
            lifecycle: None,
            origin: "session_meta",
        };
    }
    if record_type == "event_msg" {
        let event_type = payload
            .and_then(|item| item.get("type"))
            .and_then(|item| item.as_str())
            .unwrap_or("");
        if matches!(
            event_type,
            "task_complete" | "turn_aborted" | "task_started"
        ) {
            return CodexLine {
                record: None,
                session_id: None,
                cwd: None,
                timestamp,
                parent_thread_id: None,
                thread_source: None,
                lifecycle: Some(event_type.to_string()),
                origin: "event_msg",
            };
        }
        if event_type == "item_completed" {
            if let Some(item) = payload.and_then(|item| item.get("item")) {
                return CodexLine {
                    record: codex_event_item(item, fallback_id, timestamp.clone()),
                    session_id: None,
                    cwd: None,
                    timestamp,
                    parent_thread_id: None,
                    thread_source: None,
                    lifecycle: None,
                    origin: "event_msg",
                };
            }
        }
        return CodexLine::skip();
    }
    if record_type == "turn_context" {
        return CodexLine {
            record: None,
            session_id: None,
            cwd: payload
                .and_then(|item| item.get("cwd"))
                .and_then(|item| item.as_str())
                .map(str::to_string),
            timestamp,
            parent_thread_id: None,
            thread_source: None,
            lifecycle: None,
            origin: "turn_context",
        };
    }
    if record_type != "response_item" {
        return CodexLine::skip();
    }
    let Some(payload) = payload else {
        return CodexLine::skip();
    };
    CodexLine {
        record: codex_response_item(payload, fallback_id, timestamp.clone()),
        session_id: None,
        cwd: None,
        timestamp,
        parent_thread_id: None,
        thread_source: None,
        lifecycle: None,
        origin: "response_item",
    }
}

impl CodexLine {
    fn skip() -> Self {
        Self {
            record: None,
            session_id: None,
            cwd: None,
            timestamp: None,
            parent_thread_id: None,
            thread_source: None,
            lifecycle: None,
            origin: "skip",
        }
    }
}

/// Codex 以用户身份塞进对话的环境信息和项目说明,不是用户说的话。标记由 Codex 自己写死。
fn is_codex_context(text: &str) -> bool {
    const MARKERS: &[&str] = &[
        "<environment_context>",
        "<user_instructions>",
        "# AGENTS.md instructions for ",
        "<turn_aborted>",
    ];
    let text = text.trim_start();
    MARKERS.iter().any(|marker| text.starts_with(marker))
}

fn codex_response_item(
    payload: &Value,
    fallback_id: &str,
    created_at: Option<String>,
) -> Option<ParsedRecord> {
    let item_type = payload
        .get("type")
        .and_then(|item| item.as_str())
        .unwrap_or("");
    let native_id = payload
        .get("id")
        .and_then(|item| item.as_str())
        .filter(|item| !item.is_empty())
        .unwrap_or(fallback_id)
        .to_string();
    match item_type {
        "message" | "agent_message" => {
            let role_name = payload
                .get("role")
                .and_then(|item| item.as_str())
                .unwrap_or("");
            let (text, tool_name, tool_detail, _) = content_parts(payload.get("content"));
            let (role, auxiliary) = match (item_type, role_name) {
                ("agent_message", _) => ("assistant", false),
                (_, "assistant") => ("assistant", false),
                (_, "user") if is_codex_context(&text) => ("system", true),
                (_, "user") => ("user", false),
                (_, "developer") => ("system", true),
                (_, "system") => ("system", true),
                _ => ("unknown", false),
            };
            Some(ParsedRecord {
                native_id,
                role: role.into(),
                kind: if auxiliary {
                    "system".into()
                } else {
                    "text".into()
                },
                text,
                tool_name,
                tool_detail,
                created_at,
                auxiliary,
                conversational: true,
            })
        }
        "function_call" | "custom_tool_call" => {
            Some(tool_call_record(payload, native_id, created_at))
        }
        "function_call_output" | "custom_tool_call_output" => {
            Some(tool_result_record(payload, fallback_id, created_at))
        }
        "reasoning" => {
            let text = reasoning_text(payload);
            if text.is_empty() {
                return None;
            }
            Some(ParsedRecord {
                native_id,
                role: "assistant".into(),
                kind: "reasoning".into(),
                text,
                tool_name: None,
                tool_detail: None,
                created_at,
                auxiliary: true,
                conversational: true,
            })
        }
        _ => None,
    }
}

fn codex_event_item(
    item: &Value,
    fallback_id: &str,
    created_at: Option<String>,
) -> Option<ParsedRecord> {
    let item_type = item
        .get("type")
        .and_then(|value| value.as_str())
        .unwrap_or("");
    let native_id = item
        .get("id")
        .and_then(|value| value.as_str())
        .filter(|value| !value.is_empty())
        .unwrap_or(fallback_id)
        .to_string();
    match item_type {
        "UserMessage" => {
            let (text, _, _, _) =
                content_parts(item.get("content").or_else(|| item.get("message")));
            Some(ParsedRecord {
                native_id,
                role: "user".into(),
                kind: "text".into(),
                text,
                tool_name: None,
                tool_detail: None,
                created_at,
                auxiliary: false,
                conversational: true,
            })
        }
        "AgentMessage" => {
            let (text, _, _, _) = content_parts(item.get("content"));
            Some(ParsedRecord {
                native_id,
                role: "assistant".into(),
                kind: "text".into(),
                text,
                tool_name: None,
                tool_detail: None,
                created_at,
                auxiliary: false,
                conversational: true,
            })
        }
        "CommandExecution" => {
            let command = item
                .get("command")
                .map(|value| value_text(Some(value)))
                .unwrap_or_default();
            Some(ParsedRecord {
                native_id,
                role: "tool".into(),
                kind: "tool_call".into(),
                text: String::new(),
                tool_name: Some("command".into()),
                tool_detail: if command.is_empty() {
                    None
                } else {
                    Some(command)
                },
                created_at,
                auxiliary: false,
                conversational: true,
            })
        }
        _ => None,
    }
}

fn tool_call_record(
    payload: &Value,
    native_id: String,
    created_at: Option<String>,
) -> ParsedRecord {
    let name = payload
        .get("name")
        .and_then(|item| item.as_str())
        .unwrap_or("tool")
        .to_string();
    let detail = payload
        .get("arguments")
        .or_else(|| payload.get("input"))
        .map(|value| value_text(Some(value)))
        .unwrap_or_default();
    ParsedRecord {
        native_id,
        role: "tool".into(),
        kind: "tool_call".into(),
        text: String::new(),
        tool_name: Some(name),
        tool_detail: if detail.is_empty() {
            None
        } else {
            Some(detail)
        },
        created_at,
        auxiliary: false,
        conversational: true,
    }
}

fn tool_result_record(
    payload: &Value,
    fallback_id: &str,
    created_at: Option<String>,
) -> ParsedRecord {
    let native_id = payload
        .get("id")
        .and_then(|item| item.as_str())
        .filter(|item| !item.is_empty())
        .unwrap_or(fallback_id)
        .to_string();
    let detail = payload
        .get("output")
        .map(|value| value_text(Some(value)))
        .unwrap_or_default();
    ParsedRecord {
        native_id,
        role: "tool".into(),
        kind: "tool_result".into(),
        text: detail,
        tool_name: payload
            .get("name")
            .and_then(|item| item.as_str())
            .map(str::to_string),
        tool_detail: None,
        created_at,
        auxiliary: false,
        conversational: true,
    }
}

fn reasoning_text(payload: &Value) -> String {
    if let Some(text) = payload.get("summary").and_then(|item| item.as_str()) {
        return text.to_string();
    }
    if let Some(parts) = payload.get("summary").and_then(|item| item.as_array()) {
        let mut text = Vec::new();
        for part in parts {
            if let Some(value) = part.get("text").and_then(|item| item.as_str()) {
                text.push(value.to_string());
            }
        }
        return text.join("\n");
    }
    String::new()
}

fn value_text(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => {
            let mut parts = Vec::new();
            for item in items {
                if let Some(text) = item.as_str() {
                    parts.push(text.to_string());
                } else if let Some(text) = item.get("text").and_then(|part| part.as_str()) {
                    parts.push(text.to_string());
                } else if item.get("type").and_then(|part| part.as_str()) != Some("image") {
                    if let Ok(text) = serde_json::to_string(item) {
                        parts.push(text);
                    }
                }
            }
            parts.join("\n")
        }
        Some(other) => serde_json::to_string(other).unwrap_or_default(),
        None => String::new(),
    }
}

fn compact_json(value: Option<&Value>) -> String {
    match value {
        Some(Value::String(text)) => text.clone(),
        Some(other) => serde_json::to_string(other).unwrap_or_default(),
        None => String::new(),
    }
}

fn unknown(native_id: String, created_at: Option<String>, text: &str) -> ParsedRecord {
    ParsedRecord {
        native_id,
        role: "unknown".into(),
        kind: "unknown".into(),
        text: text.into(),
        tool_name: None,
        tool_detail: None,
        created_at,
        auxiliary: false,
        conversational: true,
    }
}
