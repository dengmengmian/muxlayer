//! 把 CodeLeveler 的 Snapshot 和 RuntimeEvent 收成一份可显示的投影。
//!
//! Snapshot 覆盖范围内整份替换，不按消息文本去重，也不把会变的
//! `messages[].id` 当成跨快照身份。有 `input_id` 的用户消息和 `ordinal`
//! 才是快照里稳定的。实时事件用协议自己的 message_id / tool call id。
//! 断线只改变连接状态，不制造 completed。

use serde::Serialize;
use serde_json::Value;
use specta::Type;

const CONNECTED: &str = "synced";

#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq, Eq)]
pub struct LiveMessage {
    pub key: String,
    pub role: String,
    pub kind: String,
    pub text: String,
    pub tool_name: String,
    pub tool_detail: String,
    pub streaming: bool,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalDecision {
    ApproveOnce,
    ApproveSession,
    ApproveProject,
    ApproveAlways,
    Deny,
}

/// 一次审批决定影响多久。
#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalScope {
    /// 只影响这一次请求。
    Single,
    /// 会话结束前有效。
    Session,
    /// 写进授权记录，以后不再询问。必须显式确认。
    Persistent,
}

impl ApprovalDecision {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::ApproveOnce => "approve_once",
            Self::ApproveSession => "approve_session",
            Self::ApproveProject => "approve_project",
            Self::ApproveAlways => "approve_always",
            Self::Deny => "deny",
        }
    }

    pub fn scope(self) -> ApprovalScope {
        match self {
            Self::ApproveOnce | Self::Deny => ApprovalScope::Single,
            Self::ApproveSession => ApprovalScope::Session,
            Self::ApproveProject | Self::ApproveAlways => ApprovalScope::Persistent,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq, Eq)]
pub struct ApprovalChoice {
    pub decision: ApprovalDecision,
    pub scope: ApprovalScope,
    /// 为真时必须带上 `confirm_persistent` 才会提交。
    pub requires_confirmation: bool,
}

impl From<ApprovalDecision> for ApprovalChoice {
    fn from(decision: ApprovalDecision) -> Self {
        Self {
            decision,
            scope: decision.scope(),
            requires_confirmation: decision.scope() == ApprovalScope::Persistent,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq, Eq)]
pub struct LiveApproval {
    pub request_id: String,
    pub tool: String,
    pub summary: String,
    pub command: String,
    pub risks: Vec<String>,
    pub options: Vec<String>,
    pub choices: Vec<ApprovalChoice>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq, Eq)]
pub struct LiveQuestion {
    pub header: String,
    pub question: String,
    pub kind: String,
    pub options: Vec<String>,
    pub allow_other: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq, Eq)]
pub struct LiveClarification {
    pub request_id: String,
    pub question: String,
    pub options: Vec<String>,
    pub questions: Vec<LiveQuestion>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq, Eq)]
pub struct LivePlanStep {
    pub description: String,
    pub status: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq, Eq)]
pub struct LiveBackgroundTask {
    pub task_id: String,
    pub label: String,
    pub state: String,
}

#[derive(Debug, Clone)]
pub struct Projection {
    pub connection: String,
    /// 正在进行第几次自动重连，没有在重连时为 0。
    pub reconnect_attempt: u32,
    /// 最近一次断开的原因码，连上后清空。
    pub connection_error: String,
    pub runtime_id: String,
    pub pid: u32,
    pub last_sequence: Option<i64>,
    pub native_status: String,
    pub goal: String,
    pub plan_steps: Vec<LivePlanStep>,
    pub turn_running: bool,
    pub task_terminal: String,
    pub omitted_turns: u32,
    pub missed_deltas: bool,
    pub restarted: bool,
    pub approval: Option<LiveApproval>,
    pub clarification: Option<LiveClarification>,
    pub background: Vec<LiveBackgroundTask>,
    snapshot_rows: Vec<LiveMessage>,
    live_rows: Vec<LiveMessage>,
    recent_events: Vec<String>,
    live_seq: u64,
}

impl Default for Projection {
    fn default() -> Self {
        Self {
            connection: "unknown".into(),
            reconnect_attempt: 0,
            connection_error: String::new(),
            runtime_id: String::new(),
            pid: 0,
            last_sequence: None,
            native_status: String::new(),
            goal: String::new(),
            plan_steps: Vec::new(),
            turn_running: false,
            task_terminal: String::new(),
            omitted_turns: 0,
            missed_deltas: false,
            restarted: false,
            approval: None,
            clarification: None,
            background: Vec::new(),
            snapshot_rows: Vec::new(),
            live_rows: Vec::new(),
            recent_events: Vec::new(),
            live_seq: 0,
        }
    }
}

impl Projection {
    pub fn rows(&self) -> Vec<LiveMessage> {
        let mut rows = self.snapshot_rows.clone();
        for live in &self.live_rows {
            if let Some(existing) = rows.iter_mut().find(|row| row.key == live.key) {
                *existing = live.clone();
            } else {
                rows.push(live.clone());
            }
        }
        rows
    }

    /// 新进程不能沿用旧 sequence。返回 true 表示丢掉了上一份游标。
    pub fn observe_instance(&mut self, runtime_id: &str, pid: u32) -> bool {
        let changed = (!self.runtime_id.is_empty() && self.runtime_id != runtime_id)
            || (self.pid != 0 && self.pid != pid);
        if changed {
            self.last_sequence = None;
            self.restarted = true;
            self.missed_deltas = true;
        }
        self.runtime_id = runtime_id.to_string();
        self.pid = pid;
        changed
    }

    pub fn mark_connection(&mut self, connection: &str) {
        self.connection = connection.to_string();
    }

    /// 只有事件流接着的时候才算连上。重连中和离线都不能操作。
    pub fn connected(&self) -> bool {
        self.connection == CONNECTED
    }

    /// 订阅缺口或断线。不改任务终态。
    pub fn mark_reconnecting(&mut self, attempt: u32, error: &str) {
        self.mark_connection("reconnecting");
        self.reconnect_attempt = attempt;
        self.connection_error = error.to_string();
        self.missed_deltas = true;
    }

    /// 自动重连已经停止，需要用户手动重连。
    pub fn mark_offline(&mut self, error: &str) {
        self.mark_connection("offline");
        self.reconnect_attempt = 0;
        self.connection_error = error.to_string();
        self.missed_deltas = true;
    }

    /// 只更新序号和头部。不丢已经投影的流式消息。
    pub fn note_header(&mut self, snapshot: &Value) {
        self.apply_header(snapshot);
    }

    pub fn replace_snapshot(&mut self, snapshot: &Value) {
        self.apply_header(snapshot);
        self.snapshot_rows = snapshot_rows(snapshot);
        self.live_rows.clear();
        self.recent_events.clear();
        self.connection = CONNECTED.into();
        self.reconnect_attempt = 0;
        self.connection_error.clear();
        if let Some(sequence) = snapshot.get("last_sequence").and_then(Value::as_i64) {
            self.last_sequence = Some(sequence);
        }
        self.omitted_turns = snapshot
            .pointer("/history/omitted_turns")
            .and_then(Value::as_u64)
            .unwrap_or(0) as u32;
    }

    pub fn apply_event(&mut self, event: &Value) -> bool {
        let raw = serde_json::to_string(event).unwrap_or_default();
        if self.recent_events.iter().any(|seen| seen == &raw) {
            return false;
        }
        self.recent_events.push(raw);
        if self.recent_events.len() > 200 {
            self.recent_events.remove(0);
        }
        let kind = event.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "session_opened" => {
                if let Some(snapshot) = event.get("session") {
                    self.replace_snapshot(snapshot);
                }
            }
            "session_updated" => {
                if let Some(snapshot) = event.get("session") {
                    self.apply_header(snapshot);
                }
            }
            "user_message_added" | "input_admitted" => self.upsert_user(event.get("message")),
            "input_settled" => self.settle_input(event),
            "assistant_message_started" => self.ensure_assistant(event, ""),
            "assistant_text_delta" => {
                let delta = event.get("delta").and_then(Value::as_str).unwrap_or("");
                self.ensure_assistant(event, delta);
            }
            "assistant_message_completed" => {
                if let Some(row) = self.live_mut(assistant_key(event)) {
                    row.streaming = false;
                }
            }
            "assistant_attempt_reset" => {
                let key = assistant_key(event);
                self.live_rows.retain(|row| row.key != key);
            }
            "delivery_committed" => {}
            "tool_call_started" => {
                self.turn_running = true;
                self.upsert_tool(event, false);
            }
            "tool_call_completed" => self.upsert_tool(event, true),
            "turn_answered"
            | "turn_completed"
            | "turn_completed_partially_unverified"
            | "turn_completed_with_warnings"
            | "turn_paused"
            | "turn_truncated"
            | "turn_incomplete"
            | "turn_blocked"
            | "turn_failed"
            | "turn_cancelled" => {
                self.turn_running = false;
            }
            "approval_requested" => {
                self.approval = event.get("request").and_then(approval_from);
            }
            "approval_resolved" => {
                let id = event.get("id").and_then(Value::as_str).unwrap_or("");
                if self
                    .approval
                    .as_ref()
                    .is_some_and(|item| item.request_id == id)
                {
                    self.approval = None;
                }
            }
            "clarification_requested" => {
                self.clarification = event.get("request").and_then(clarification_from);
            }
            "clarification_resolved" => {
                let id = event.get("id").and_then(Value::as_str).unwrap_or("");
                if self
                    .clarification
                    .as_ref()
                    .is_some_and(|item| item.request_id == id)
                {
                    self.clarification = None;
                }
            }
            _ => {}
        }
        true
    }

    fn apply_header(&mut self, snapshot: &Value) {
        self.native_status = text(snapshot, "status");
        if let Some(sequence) = snapshot.get("last_sequence").and_then(Value::as_i64) {
            self.last_sequence = Some(sequence);
        }
        self.goal = text(snapshot, "goal");
        if let Some(objective) = snapshot
            .pointer("/execution_task/objective")
            .and_then(Value::as_str)
        {
            if !objective.is_empty() {
                self.goal = objective.to_string();
            }
        }
        self.turn_running = turn_running(snapshot);
        self.task_terminal = snapshot
            .get("task_terminal")
            .filter(|value| !value.is_null())
            .map(|value| value.to_string())
            .unwrap_or_default();
        self.plan_steps = snapshot
            .pointer("/plan/steps")
            .and_then(Value::as_array)
            .map(|steps| {
                steps
                    .iter()
                    .map(|step| LivePlanStep {
                        description: text(step, "description"),
                        status: text(step, "status"),
                    })
                    .filter(|step| !step.description.is_empty())
                    .collect()
            })
            .unwrap_or_default();
        self.approval = snapshot
            .get("pending_interactions")
            .and_then(Value::as_array)
            .and_then(|items| {
                items.iter().find_map(|item| {
                    if item.get("type").and_then(Value::as_str) == Some("approval") {
                        item.get("request").and_then(approval_from)
                    } else {
                        None
                    }
                })
            });
        self.clarification = snapshot
            .get("pending_interactions")
            .and_then(Value::as_array)
            .and_then(|items| {
                items.iter().find_map(|item| {
                    if item.get("type").and_then(Value::as_str) == Some("clarification") {
                        item.get("request").and_then(clarification_from)
                    } else {
                        None
                    }
                })
            });
        self.background = background_from(snapshot);
    }

    fn upsert_user(&mut self, message: Option<&Value>) {
        let Some(message) = message else {
            return;
        };
        let kind = text(message, "kind");
        let stable = matches!(
            kind.as_str(),
            "delivered_input" | "pending_input" | "cancelled_input"
        );
        let id = text(message, "id");
        if stable && !id.is_empty() {
            let key = format!("input:{id}");
            let row = LiveMessage {
                key: key.clone(),
                role: text(message, "role"),
                kind,
                text: text(message, "text"),
                tool_name: String::new(),
                tool_detail: String::new(),
                streaming: false,
            };
            if let Some(existing) = self.row_mut(&key) {
                *existing = row;
            } else {
                self.live_rows.push(row);
            }
            return;
        }
        self.live_seq += 1;
        self.live_rows.push(LiveMessage {
            key: format!("live:{}", self.live_seq),
            role: text(message, "role"),
            kind,
            text: text(message, "text"),
            tool_name: String::new(),
            tool_detail: String::new(),
            streaming: false,
        });
    }

    fn settle_input(&mut self, event: &Value) {
        let id = text(event, "message_id");
        if id.is_empty() {
            return;
        }
        let key = format!("input:{id}");
        let state = text(event, "state");
        if let Some(row) = self.row_mut(&key) {
            row.kind = state;
        }
    }

    fn ensure_assistant(&mut self, event: &Value, delta: &str) {
        let key = assistant_key(event);
        if key == "assistant:" {
            return;
        }
        if let Some(row) = self.live_mut(key.clone()) {
            row.text.push_str(delta);
            row.streaming = true;
            return;
        }
        self.live_rows.push(LiveMessage {
            key,
            role: "assistant".into(),
            kind: String::new(),
            text: delta.to_string(),
            tool_name: String::new(),
            tool_detail: String::new(),
            streaming: true,
        });
    }

    fn upsert_tool(&mut self, event: &Value, done: bool) {
        let id = text(event, "id");
        if id.is_empty() {
            return;
        }
        let key = format!("tool:{id}");
        let detail = if done {
            text(event, "preview")
        } else {
            text(event, "arguments")
        };
        let name = if done {
            self.row_mut(&key)
                .map(|row| row.tool_name.clone())
                .unwrap_or_default()
        } else {
            text(event, "name")
        };
        let row = LiveMessage {
            key: key.clone(),
            role: "tool".into(),
            kind: if done {
                "completed".into()
            } else {
                "started".into()
            },
            text: String::new(),
            tool_name: name,
            tool_detail: detail,
            streaming: !done,
        };
        if let Some(existing) = self.row_mut(&key) {
            if done && existing.tool_name.is_empty() {
                // 完成事件没有工具名时保留开始事件写下的名字。
            }
            let tool_name = if row.tool_name.is_empty() {
                existing.tool_name.clone()
            } else {
                row.tool_name.clone()
            };
            *existing = LiveMessage { tool_name, ..row };
        } else {
            self.live_rows.push(row);
        }
    }

    fn row_mut(&mut self, key: &str) -> Option<&mut LiveMessage> {
        if let Some(row) = self.live_rows.iter_mut().find(|row| row.key == key) {
            return Some(row);
        }
        self.snapshot_rows.iter_mut().find(|row| row.key == key)
    }

    fn live_mut(&mut self, key: String) -> Option<&mut LiveMessage> {
        self.live_rows.iter_mut().find(|row| row.key == key)
    }
}

fn snapshot_rows(snapshot: &Value) -> Vec<LiveMessage> {
    let mut rows = Vec::new();
    let messages = snapshot
        .get("messages")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for message in messages {
        let kind = text(&message, "kind");
        let id = text(&message, "id");
        let ordinal = message.get("ordinal").and_then(Value::as_u64);
        let key = if matches!(
            kind.as_str(),
            "delivered_input" | "pending_input" | "cancelled_input"
        ) && !id.is_empty()
        {
            format!("input:{id}")
        } else if let Some(ordinal) = ordinal {
            format!("ordinal:{ordinal}")
        } else {
            // 没有稳定身份的行只在这一份快照内编号。UUID 不参与。
            format!("snap:{}", rows.len())
        };
        rows.push(LiveMessage {
            key,
            role: text(&message, "role"),
            kind,
            text: text(&message, "text"),
            tool_name: String::new(),
            tool_detail: String::new(),
            streaming: false,
        });
    }
    if let Some(entries) = snapshot
        .pointer("/history/entries")
        .and_then(Value::as_array)
    {
        for entry in entries {
            let event = entry.get("event").unwrap_or(entry);
            if event.get("type").and_then(Value::as_str) != Some("tool_call_started") {
                continue;
            }
            let id = text(event, "id");
            if id.is_empty() || rows.iter().any(|row| row.key == format!("tool:{id}")) {
                continue;
            }
            rows.push(LiveMessage {
                key: format!("tool:{id}"),
                role: "tool".into(),
                kind: "started".into(),
                text: String::new(),
                tool_name: text(event, "name"),
                tool_detail: text(event, "arguments"),
                streaming: false,
            });
        }
    }
    rows
}

fn turn_running(snapshot: &Value) -> bool {
    if snapshot
        .pointer("/execution_task/running")
        .and_then(Value::as_bool)
        == Some(true)
    {
        return true;
    }
    if snapshot
        .get("finalization_stage")
        .is_some_and(|value| !value.is_null())
    {
        return true;
    }
    if snapshot
        .get("active_tools")
        .and_then(Value::as_array)
        .is_some_and(|tools| !tools.is_empty())
    {
        return true;
    }
    snapshot.get("status").and_then(Value::as_str) == Some("running")
}

fn background_from(snapshot: &Value) -> Vec<LiveBackgroundTask> {
    let mut tasks = Vec::new();
    if let Some(active) = snapshot
        .get("active_background_tasks")
        .and_then(Value::as_array)
    {
        for task in active {
            tasks.push(LiveBackgroundTask {
                task_id: text(task, "task_id"),
                label: text(task, "program"),
                state: "running".into(),
            });
        }
    }
    if let Some(records) = snapshot.get("background_tasks").and_then(Value::as_array) {
        for task in records {
            let task_id = text(task, "task_id");
            if tasks.iter().any(|item| item.task_id == task_id) {
                continue;
            }
            tasks.push(LiveBackgroundTask {
                task_id,
                label: text(task, "program"),
                state: text(task, "state"),
            });
        }
    }
    tasks
}

fn approval_from(request: &Value) -> Option<LiveApproval> {
    let request_id = text(request, "id");
    if request_id.is_empty() {
        return None;
    }
    let human = request
        .get("requires_human_consent")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let always = request
        .get("always_persists")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let project = request
        .pointer("/grant/project_identity")
        .and_then(Value::as_str)
        .is_some_and(|value| !value.is_empty())
        && request
            .pointer("/grant/bindings")
            .and_then(Value::as_array)
            .is_some_and(|items| !items.is_empty());
    let mut offered = vec![ApprovalDecision::ApproveOnce, ApprovalDecision::Deny];
    if !human {
        offered.insert(1, ApprovalDecision::ApproveSession);
        if project {
            offered.insert(2, ApprovalDecision::ApproveProject);
        }
        if always {
            offered.push(ApprovalDecision::ApproveAlways);
        }
    }
    Some(LiveApproval {
        request_id,
        tool: text(request, "tool"),
        summary: text(request, "summary"),
        command: text(request, "command"),
        risks: request
            .get("risks")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        options: offered
            .iter()
            .map(|decision| decision.as_str().to_string())
            .collect(),
        choices: offered.into_iter().map(ApprovalChoice::from).collect(),
    })
}

fn clarification_from(request: &Value) -> Option<LiveClarification> {
    let request_id = text(request, "id");
    if request_id.is_empty() {
        return None;
    }
    let questions = request
        .get("questions")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .map(|item| LiveQuestion {
                    header: text(item, "header"),
                    question: text(item, "question"),
                    kind: {
                        let kind = text(item, "kind");
                        if kind.is_empty() {
                            "single".into()
                        } else {
                            kind
                        }
                    },
                    options: item
                        .get("options")
                        .and_then(Value::as_array)
                        .map(|options| {
                            options
                                .iter()
                                .filter_map(Value::as_str)
                                .map(str::to_string)
                                .collect()
                        })
                        .unwrap_or_default(),
                    allow_other: item
                        .get("allow_other")
                        .and_then(Value::as_bool)
                        .unwrap_or(false),
                })
                .collect()
        })
        .unwrap_or_default();
    Some(LiveClarification {
        request_id,
        question: text(request, "question"),
        options: request
            .get("options")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default(),
        questions,
    })
}

fn assistant_key(event: &Value) -> String {
    let id = event
        .get("message_id")
        .and_then(Value::as_str)
        .unwrap_or("");
    format!("assistant:{id}")
}

fn text(value: &Value, key: &str) -> String {
    value
        .get(key)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

use serde::Deserialize;

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn message(id: &str, ordinal: u64, text: &str) -> Value {
        json!({"id": id, "role": "assistant", "text": text, "ordinal": ordinal})
    }

    #[test]
    fn snapshot_replace_ignores_unstable_ids_and_does_not_append() {
        let mut projection = Projection::default();
        projection.replace_snapshot(&json!({
            "id": "s",
            "status": "idle",
            "messages": [message("uuid-a", 0, "first"), message("uuid-b", 1, "second")],
            "last_sequence": 4
        }));
        projection.apply_event(&json!({
            "type": "assistant_text_delta",
            "message_id": "live-1",
            "delta": "tail"
        }));
        assert_eq!(projection.rows().len(), 3);
        projection.replace_snapshot(&json!({
            "id": "s",
            "status": "idle",
            "messages": [message("uuid-c", 0, "first"), message("uuid-d", 1, "second")],
            "last_sequence": 4
        }));
        let rows = projection.rows();
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].key, "ordinal:0");
        assert_eq!(rows[1].key, "ordinal:1");
        assert!(!rows.iter().any(|row| row.key.contains("uuid")));
    }

    #[test]
    fn identical_text_with_different_ordinals_both_stay() {
        let mut projection = Projection::default();
        projection.replace_snapshot(&json!({
            "messages": [message("a", 0, "same"), message("b", 1, "same")]
        }));
        assert_eq!(projection.rows().len(), 2);
    }

    #[test]
    fn delivered_input_uses_the_native_input_id() {
        let mut projection = Projection::default();
        projection.replace_snapshot(&json!({
            "messages": [{
                "id": "input-7",
                "role": "user",
                "text": "hello",
                "kind": "delivered_input"
            }]
        }));
        projection.apply_event(&json!({
            "type": "user_message_added",
            "message": {"id": "input-7", "role": "user", "text": "hello", "kind": "delivered_input"}
        }));
        assert_eq!(projection.rows().len(), 1);
        assert_eq!(projection.rows()[0].key, "input:input-7");
    }

    #[test]
    fn duplicate_event_payload_is_applied_once() {
        let mut projection = Projection::default();
        let event = json!({"type": "assistant_text_delta", "message_id": "m", "delta": "A"});
        assert!(projection.apply_event(&event));
        assert!(!projection.apply_event(&event));
        assert_eq!(projection.rows()[0].text, "A");
    }

    #[test]
    fn gap_does_not_invent_a_terminal_state() {
        let mut projection = Projection::default();
        projection.replace_snapshot(&json!({"status": "running", "messages": []}));
        assert!(projection.turn_running);
        let terminal = projection.task_terminal.clone();
        projection.mark_reconnecting(1, "stream_closed");
        assert_eq!(projection.connection, "reconnecting");
        assert!(projection.missed_deltas);
        assert!(projection.turn_running);
        assert_eq!(projection.task_terminal, terminal);
        assert_ne!(projection.native_status, "completed");
    }

    #[test]
    fn a_live_tool_marks_the_turn_running_until_the_turn_ends() {
        let mut projection = Projection::default();
        projection.replace_snapshot(&json!({"status": "idle", "messages": []}));
        assert!(!projection.turn_running);
        projection.apply_event(&json!({
            "type": "tool_call_started",
            "id": "call-1",
            "name": "run_command",
            "arguments": "{\"program\":\"sh\"}"
        }));
        assert!(projection.turn_running);
        assert!(projection
            .rows()
            .iter()
            .any(|row| row.tool_name == "run_command"));
        projection.apply_event(&json!({"type": "turn_answered"}));
        assert!(!projection.turn_running);
    }

    #[test]
    fn session_updated_advances_the_log_sequence() {
        let mut projection = Projection::default();
        projection
            .replace_snapshot(&json!({"status": "idle", "last_sequence": 15, "messages": []}));
        projection.apply_event(&json!({
            "type": "session_updated",
            "session": {"status": "completed", "last_sequence": 30, "messages": []}
        }));
        assert_eq!(projection.last_sequence, Some(30));
        assert_eq!(projection.native_status, "completed");
    }

    #[test]
    fn runtime_restart_drops_the_old_sequence() {
        let mut projection = Projection::default();
        projection.observe_instance("rt", 10);
        projection.replace_snapshot(&json!({"status": "idle", "last_sequence": 8, "messages": []}));
        assert_eq!(projection.last_sequence, Some(8));
        assert!(projection.observe_instance("rt", 11));
        assert_eq!(projection.last_sequence, None);
        assert!(projection.restarted);
    }

    #[test]
    fn delivery_committed_does_not_append_a_second_copy() {
        let mut projection = Projection::default();
        projection.apply_event(&json!({"type": "assistant_message_started", "message_id": "m"}));
        projection.apply_event(
            &json!({"type": "assistant_text_delta", "message_id": "m", "delta": "answer"}),
        );
        projection.apply_event(&json!({"type": "delivery_committed", "text": "answer"}));
        assert_eq!(projection.rows().len(), 1);
    }

    #[test]
    fn approval_options_follow_the_native_flags() {
        let mut projection = Projection::default();
        projection.apply_event(&json!({
            "type": "approval_requested",
            "request": {
                "id": "a1",
                "tool": "run_command",
                "summary": "list",
                "command": "ls",
                "risks": ["reads the worktree"],
                "requires_human_consent": true
            }
        }));
        let approval = projection.approval.clone().unwrap();
        assert_eq!(approval.options, vec!["approve_once", "deny"]);
        projection.apply_event(&json!({"type": "approval_resolved", "id": "other"}));
        assert!(projection.approval.is_some());
        projection.apply_event(&json!({"type": "approval_resolved", "id": "a1"}));
        assert!(projection.approval.is_none());
    }
}
