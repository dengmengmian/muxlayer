//! CodeLeveler 的 Session Controller。
//!
//! Runtime 仍是唯一执行者。这里只连接、订阅和转发命令。
//! 关闭桌面只停掉本客户端的订阅，不发送取消，也不结束 Runtime。
//!
//! 三件事分开：重连只恢复订阅；打开会话可能启动 Runtime，但不执行任务；
//! 继续任务才会执行。每条会改变会话的命令都先登记进台账再发送。

#![cfg_attr(not(unix), allow(unused_imports, dead_code))]

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use specta::Type;

use super::leveler_client::{self, is_conflict, is_outcome_unknown, is_session_missing};
use super::leveler_discover::{self, candidate_hashes, probe_one, CustomSocket, RuntimeProbe};
use super::leveler_ledger::{
    self, Ledger, OperationKind, OperationRecord, OperationState, SessionOperation, SessionScope,
};
use super::leveler_projection::{
    ApprovalDecision, ApprovalScope, LiveApproval, LiveBackgroundTask, LiveClarification,
    LiveMessage, LivePlanStep, Projection,
};
use super::leveler_wire::{deliver, response_kind, tagged, WireError};
use super::model::{
    AttentionReason, SessionAttention, SessionCapabilities, SessionListItem, SessionReadPage,
};
use crate::storage::db::DbPool;

const TIMEOUT: Duration = Duration::from_secs(2);
const AGENT: &str = "codeleveler";

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SessionRef {
    pub agent: String,
    pub native_session_id: String,
    pub namespace: String,
    pub project: String,
    /// 调用方看到的那一代连接。填了就会校验，连接已经换代时命令被拒绝。
    #[serde(default)]
    pub generation: Option<u32>,
}

impl SessionRef {
    fn scope(&self) -> SessionScope {
        SessionScope {
            agent: self.agent.clone(),
            native_session_id: self.native_session_id.clone(),
            namespace: self.namespace.clone(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LiveSessionView {
    pub agent: String,
    pub native_session_id: String,
    pub namespace: String,
    pub project: String,
    pub socket: String,
    /// 连接代次。每次重新接入加一，随命令带回可以防止旧页面误操作。
    pub generation: u32,
    /// `synced` / `reconnecting` / `offline` / `unknown`。
    pub connection: String,
    /// 正在进行第几次自动重连，0 表示没有在重连。
    pub reconnect_attempt: u32,
    pub reconnect_limit: u32,
    /// 最近一次断开的原因码，连着时为空。
    pub connection_error: String,
    pub runtime_online: bool,
    /// Runtime 自己报告还接不接新任务。
    pub accepting_work: bool,
    pub runtime_id: String,
    pub runtime_pid: u32,
    /// Runtime 在协议信封里声明的能力名，原样给出。
    pub runtime_capabilities: Vec<String>,
    pub turn_running: bool,
    pub native_status: String,
    pub task_terminal: String,
    pub goal: String,
    pub plan_steps: Vec<LivePlanStep>,
    pub messages: Vec<LiveMessage>,
    pub approval: Option<LiveApproval>,
    pub clarification: Option<LiveClarification>,
    pub background: Vec<LiveBackgroundTask>,
    pub omitted_turns: u32,
    pub missed_deltas: bool,
    pub restarted: bool,
    pub resumable_task: bool,
    pub last_sequence: i64,
    pub has_sequence: bool,
    pub capabilities: SessionCapabilities,
    /// 结果未知、用户还没确认过的命令。
    pub unresolved_operations: Vec<SessionOperation>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ControlOutcome {
    /// `accepted` 或 `reconciled`。
    pub outcome: String,
    pub command_id: String,
    pub message: String,
    pub view: LiveSessionView,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ShutdownReport {
    pub closed_subscriptions: u32,
    pub cancelled_turns: u32,
}

#[derive(Debug)]
pub enum ControlError {
    NotCodeleveler,
    RuntimeOffline {
        socket: String,
    },
    SessionMissing {
        session_id: String,
    },
    OutcomeUnknown {
        command_id: String,
    },
    Conflict {
        message: String,
    },
    Rejected {
        message: String,
    },
    Unsupported {
        message: String,
    },
    Launch {
        message: String,
    },
    Protocol {
        message: String,
    },
    /// 命令来自已经被替换的连接代次。
    StaleGeneration {
        expected: u64,
        current: u64,
    },
    /// Runtime 在线，但报告不再接新任务。
    NotAccepting,
    /// 有问题没有回答。序号从 0 开始。
    AnswerMissing {
        questions: Vec<usize>,
    },
    /// 长期授权没有带显式确认。
    ConfirmationRequired {
        decision: String,
    },
    /// 同一编号上次已经明确失败，原样返回，不再发送。
    AlreadyFailed {
        command_id: String,
        code: String,
    },
    /// 台账写不进去，命令没有发送。
    Ledger {
        message: String,
    },
}

impl ControlError {
    /// 给界面和台账用的错误码。
    pub fn code(&self) -> &'static str {
        match self {
            Self::NotCodeleveler | Self::Unsupported { .. } => "LEVELER_UNSUPPORTED",
            Self::RuntimeOffline { .. } => "LEVELER_RUNTIME_OFFLINE",
            Self::SessionMissing { .. } => "LEVELER_SESSION_MISSING",
            Self::OutcomeUnknown { .. } => "LEVELER_OUTCOME_UNKNOWN",
            Self::Conflict { .. } => "LEVELER_CONFLICT",
            Self::Rejected { .. } => "LEVELER_REJECTED",
            Self::Launch { .. } => "LEVELER_LAUNCH",
            Self::Protocol { .. } => "LEVELER_PROTOCOL",
            Self::StaleGeneration { .. } => "LEVELER_STALE_GENERATION",
            Self::NotAccepting => "LEVELER_NOT_ACCEPTING",
            Self::AnswerMissing { .. } => "LEVELER_ANSWER_MISSING",
            Self::ConfirmationRequired { .. } => "LEVELER_CONFIRMATION_REQUIRED",
            Self::AlreadyFailed { .. } => "LEVELER_ALREADY_FAILED",
            Self::Ledger { .. } => "LEVELER_LEDGER",
        }
    }
}

impl std::fmt::Display for ControlError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotCodeleveler => write!(f, "only CodeLeveler sessions can be controlled"),
            Self::RuntimeOffline { socket } => write!(f, "runtime is offline: {socket}"),
            Self::SessionMissing { session_id } => {
                write!(f, "session is not on this runtime: {session_id}")
            }
            Self::OutcomeUnknown { command_id } => {
                write!(f, "outcome unknown for {command_id}; not sent again")
            }
            Self::StaleGeneration { expected, current } => write!(
                f,
                "command belongs to connection {expected}, current connection is {current}; not sent"
            ),
            Self::NotAccepting => write!(f, "runtime is not accepting new work"),
            Self::AnswerMissing { questions } => {
                let numbers: Vec<String> = questions
                    .iter()
                    .map(|index| (index + 1).to_string())
                    .collect();
                write!(f, "unanswered question(s): {}", numbers.join(", "))
            }
            Self::ConfirmationRequired { decision } => {
                write!(f, "{decision} is a lasting grant and needs explicit confirmation")
            }
            Self::AlreadyFailed { command_id, code } => {
                write!(f, "operation {command_id} already failed: {code}")
            }
            Self::Ledger { message } => {
                write!(f, "operation ledger is unavailable, nothing was sent: {message}")
            }
            Self::Conflict { message }
            | Self::Rejected { message }
            | Self::Unsupported { message }
            | Self::Launch { message }
            | Self::Protocol { message } => write!(f, "{message}"),
        }
    }
}

pub struct LaunchRequest {
    pub home: PathBuf,
    pub workspace: Option<PathBuf>,
    pub socket: PathBuf,
}

/// 自动重连的节奏。第一次立刻重试，之后指数退避，到上限就停，等用户手动重连。
#[derive(Debug, Clone, Copy)]
pub struct ReconnectPolicy {
    pub initial: Duration,
    pub max_delay: Duration,
    pub max_attempts: u32,
    /// 连上之后稳定这么久才把次数清零，避免一连就断时无限重试。
    pub stable_after: Duration,
}

impl Default for ReconnectPolicy {
    fn default() -> Self {
        Self {
            initial: Duration::from_millis(500),
            max_delay: Duration::from_secs(15),
            max_attempts: 8,
            stable_after: Duration::from_secs(10),
        }
    }
}

impl ReconnectPolicy {
    fn delay(&self, attempt: u32) -> Duration {
        if attempt <= 1 {
            return Duration::ZERO;
        }
        self.initial
            .saturating_mul(1_u32 << (attempt - 2).min(16))
            .min(self.max_delay)
    }
}

#[derive(Default)]
struct StopSignal {
    stopped: Mutex<bool>,
    changed: Condvar,
}

impl StopSignal {
    fn stop(&self) {
        *self.lock() = true;
        self.changed.notify_all();
    }

    fn is_stopped(&self) -> bool {
        *self.lock()
    }

    /// 等待期间随时可以被取消。返回 `true` 表示已取消。
    fn wait(&self, duration: Duration) -> bool {
        let (stopped, _) = self
            .changed
            .wait_timeout_while(self.lock(), duration, |stopped| !*stopped)
            .unwrap_or_else(|err| err.into_inner());
        *stopped
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, bool> {
        self.stopped.lock().unwrap_or_else(|err| err.into_inner())
    }
}

struct Live {
    socket: PathBuf,
    project: String,
    generation: u64,
    stop: Arc<StopSignal>,
    accepting_work: bool,
    runtime_capabilities: Vec<String>,
    /// 已经应用的最新一次快照请求编号。
    snapshot_ticket: u64,
    projection: Projection,
}

/// `runtime_info` 里控制会话要用到的部分。
#[derive(Debug, Clone, Default)]
struct RuntimeInfo {
    runtime_id: String,
    pid: u32,
    accepting_work: bool,
    capabilities: Vec<String>,
}

/// 一份快照和它的请求编号。编号在请求发出时取，用来丢掉迟到的旧回应。
struct FetchedSnapshot {
    ticket: u64,
    body: Value,
}

/// 一条准备发出的命令。
struct Command {
    kind: OperationKind,
    operation_id: String,
    fingerprint: String,
    target: String,
    pre_sequence: Option<i64>,
    pre_user_count: usize,
    body: Value,
}

struct Inner {
    home: PathBuf,
    probes: Vec<RuntimeProbe>,
    sessions: HashMap<String, Live>,
    ledger: Ledger,
    policy: ReconnectPolicy,
    launcher: Arc<dyn Fn(&LaunchRequest) -> Result<(), String> + Send + Sync>,
    launch_available: Arc<dyn Fn() -> bool + Send + Sync>,
    spawn_count: u64,
    snapshot_tickets: u64,
}

#[derive(Clone)]
pub struct Controller {
    inner: Arc<Mutex<Inner>>,
}

enum StreamFailure {
    /// 可以再试。
    Retry(&'static str),
    /// 再试也没有用，例如会话已经不在这个 Runtime 上。
    Fatal(&'static str),
}

impl Controller {
    pub fn new(
        home: PathBuf,
        launcher: Arc<dyn Fn(&LaunchRequest) -> Result<(), String> + Send + Sync>,
    ) -> Self {
        Self {
            inner: Arc::new(Mutex::new(Inner {
                home,
                probes: Vec::new(),
                sessions: HashMap::new(),
                ledger: Ledger::in_memory(),
                policy: ReconnectPolicy::default(),
                launcher,
                launch_available: Arc::new(|| true),
                spawn_count: 0,
                snapshot_tickets: 0,
            })),
        }
    }

    /// 接入应用数据库里的操作台账。上一次运行没等到结果的命令会改记为结果未知。
    pub fn use_ledger(&self, pool: DbPool) -> Result<(), String> {
        let opened = Ledger::persistent(pool);
        let result = opened.as_ref().map(|_| ()).map_err(Clone::clone);
        self.lock().ledger = opened.unwrap_or_else(Ledger::unavailable);
        result
    }

    fn with_launch_check(self, available: Arc<dyn Fn() -> bool + Send + Sync>) -> Self {
        self.lock().launch_available = available;
        self
    }

    #[cfg(test)]
    fn with_reconnect_policy(self, policy: ReconnectPolicy) -> Self {
        self.lock().policy = policy;
        self
    }

    #[cfg(test)]
    pub fn spawn_count(&self) -> u64 {
        self.lock().spawn_count
    }

    pub fn note_probe(&self, probe: RuntimeProbe) {
        let mut inner = self.lock();
        note_probe(&mut inner.probes, probe);
    }

    pub fn probe(&self, custom: &[CustomSocket]) -> Vec<RuntimeProbe> {
        let home = self.lock().home.clone();
        let found = leveler_discover::probe(&home, custom, TIMEOUT);
        let mut inner = self.lock();
        for probe in &found {
            note_probe(&mut inner.probes, probe.clone());
        }
        found
    }

    pub fn attach(&self, session: &SessionRef) -> Result<LiveSessionView, ControlError> {
        self.require_codeleveler(session)?;
        let socket = self.online_socket(session)?;
        self.connect_to(session, &socket)
    }

    /// 手动重连。只恢复订阅和权威快照，不启动 Runtime，也不执行任何任务。
    /// 已经连着时直接返回当前状态。
    pub fn reconnect(&self, session: &SessionRef) -> Result<LiveSessionView, ControlError> {
        self.require_codeleveler(session)?;
        if let Some(view) = self.view(session) {
            if view.runtime_online {
                return Ok(view);
            }
        }
        self.attach(session)
    }

    /// 停止自动重连，停在离线状态，等用户手动重连。
    pub fn cancel_reconnect(&self, session: &SessionRef) -> Result<LiveSessionView, ControlError> {
        {
            let mut inner = self.lock();
            let live = find_live_mut(&mut inner.sessions, session).ok_or_else(|| {
                ControlError::SessionMissing {
                    session_id: session.native_session_id.clone(),
                }
            })?;
            if live.projection.connection == "reconnecting" {
                live.stop.stop();
                live.projection.mark_offline("reconnect_cancelled");
            }
        }
        self.view_required(session)
    }

    fn connect_to(
        &self,
        session: &SessionRef,
        socket: &Path,
    ) -> Result<LiveSessionView, ControlError> {
        let info = self.runtime_info(socket)?;
        let snapshot = self.session_snapshot(socket, &session.native_session_id)?;
        self.install(session, socket, &info, &snapshot)?;
        self.view_required(session)
    }

    pub fn create(
        &self,
        workspace: &Path,
        instruction: &str,
        collaboration: &str,
        request_id: &str,
    ) -> Result<LiveSessionView, ControlError> {
        let workspace = std::fs::canonicalize(workspace).map_err(|err| ControlError::Launch {
            message: err.to_string(),
        })?;
        if !workspace.is_dir() {
            return Err(ControlError::Rejected {
                message: "workspace is not a directory".into(),
            });
        }
        let collaboration = normalize_collaboration(collaboration)?;
        let request_id = if request_id.is_empty() {
            new_id()
        } else {
            request_id.to_string()
        };
        let workspace_text = workspace.display().to_string();
        let mut session = SessionRef {
            agent: AGENT.into(),
            native_session_id: String::new(),
            namespace: namespace_for(&self.lock().home, &workspace),
            project: workspace_text.clone(),
            generation: None,
        };
        let fingerprint = operation_fingerprint(&[
            "create_session",
            &session.namespace,
            collaboration,
            instruction,
        ]);
        let scope = session.scope();
        let ledger = self.ledger();
        match ledger.find(&scope, &request_id).map_err(ledger_error)? {
            // 会话已经建好，接着看首条消息，不再建第二个。
            Some(record) if record.fingerprint != fingerprint => return Err(reused_id()),
            Some(record) => match (record.state, record.result_session_id) {
                (OperationState::Confirmed, Some(session_id)) => {
                    session.native_session_id = session_id;
                    self.ensure_attached(&session)?;
                }
                (OperationState::Failed, _) => {
                    return Err(already_failed(&request_id, record.error_code))
                }
                _ => {
                    return Err(ControlError::OutcomeUnknown {
                        command_id: request_id,
                    })
                }
            },
            None => {
                let socket = self.ensure_runtime(Some(&workspace))?;
                let created = self.deliver_recorded(
                    &scope,
                    0,
                    &socket,
                    Command {
                        kind: OperationKind::CreateSession,
                        operation_id: request_id.clone(),
                        fingerprint,
                        target: String::new(),
                        pre_sequence: None,
                        pre_user_count: 0,
                        body: tagged(
                            "create_session_identified",
                            Some(json!({
                                "request": {
                                    "request_id": request_id,
                                    "workspace": {"kind": "workspace", "path": workspace_text},
                                    "goal": instruction,
                                    "model": null,
                                    "mode": "assisted",
                                    "approval_policy": "interactive",
                                    "collaboration": collaboration,
                                },
                                "client_kind": "local_interactive"
                            })),
                        ),
                    },
                    |body| {
                        let id = body
                            .pointer("/body/session")
                            .map(snapshot_id)
                            .unwrap_or_default();
                        // 应答里没有会话，说明不了建没建成。
                        (!id.is_empty()).then_some(Some(id))
                    },
                )?;
                let snapshot = created
                    .pointer("/body/session")
                    .cloned()
                    .unwrap_or_default();
                session.native_session_id = snapshot_id(&snapshot);
                let info = self.runtime_info(&socket)?;
                let ticket = self.next_ticket();
                self.install(
                    &session,
                    &socket,
                    &info,
                    &FetchedSnapshot {
                        ticket,
                        body: snapshot,
                    },
                )?;
            }
        }
        if !instruction.trim().is_empty() {
            // 首条消息有自己的固定编号，重复点击「新建」不会再发一遍。
            self.send(&session, instruction, &format!("{request_id}:first"))?;
        }
        self.view_required(&session)
    }

    /// 在 Runtime 里重新打开会话，必要时启动 Runtime。不执行任务。
    pub fn open_session(&self, session: &SessionRef) -> Result<LiveSessionView, ControlError> {
        self.require_codeleveler(session)?;
        let workspace = if session.project.is_empty() {
            None
        } else {
            Some(PathBuf::from(&session.project))
        };
        let socket = self.ensure_runtime(workspace.as_deref())?;
        let operation_id = new_id();
        self.deliver_recorded(
            &session.scope(),
            self.current_generation(&session_key(session)).unwrap_or(0),
            &socket,
            Command {
                kind: OperationKind::OpenSession,
                fingerprint: operation_fingerprint(&["open_session", &session.native_session_id]),
                target: String::new(),
                pre_sequence: None,
                pre_user_count: 0,
                body: deliver(
                    &operation_id,
                    &session.native_session_id,
                    None,
                    json!({"type": "open_session", "session_id": session.native_session_id}),
                ),
                operation_id,
            },
            |_| Some(None),
        )?;
        self.connect_to(session, &socket)
    }

    /// 接着执行停下的任务。会话必须已经连着；不会顺带启动 Runtime 或重开会话。
    pub fn resume_task(
        &self,
        session: &SessionRef,
        content: &str,
        operation_id: &str,
    ) -> Result<ControlOutcome, ControlError> {
        self.require_codeleveler(session)?;
        let fingerprint = operation_fingerprint(&[
            "resume_task",
            &session.native_session_id,
            &session.namespace,
            content,
        ]);
        let scope = session.scope();
        let ledger = self.ledger();
        let previous = if operation_id.is_empty() {
            // 没有编号时，上一条结果未知的「继续」会挡住新的，防止同一任务跑两遍。
            ledger
                .latest(&scope, OperationKind::ResumeTask, None)
                .map_err(ledger_error)?
                .filter(blocks_repeat)
        } else {
            ledger.find(&scope, operation_id).map_err(ledger_error)?
        };
        if let Some(record) = previous {
            if !operation_id.is_empty() && record.fingerprint != fingerprint {
                return Err(reused_id());
            }
            return match record.state {
                OperationState::Confirmed => {
                    self.settled_outcome(session, record, "task was already resumed")
                }
                OperationState::Failed => {
                    Err(already_failed(&record.operation_id, record.error_code))
                }
                OperationState::Submitted | OperationState::Unknown => {
                    Err(ControlError::OutcomeUnknown {
                        command_id: record.operation_id,
                    })
                }
            };
        }
        self.require_generation(session)?;
        self.ensure_attached(session)?;
        let (_, view) = self.fetch_snapshot_fenced(session)?;
        if view.turn_running {
            return Err(ControlError::Conflict {
                message: "a turn is already running".into(),
            });
        }
        require_accepting(&view)?;
        let operation_id = if operation_id.is_empty() {
            new_id()
        } else {
            operation_id.to_string()
        };
        self.dispatch(
            session,
            &view,
            OperationKind::ResumeTask,
            operation_id,
            fingerprint,
            String::new(),
            0,
            json!({
                "type": "resume_task",
                "session_id": session.native_session_id,
                "content": content,
            }),
        )
    }

    pub fn send(
        &self,
        session: &SessionRef,
        content: &str,
        message_id: &str,
    ) -> Result<ControlOutcome, ControlError> {
        if content.trim().is_empty() {
            return Err(ControlError::Rejected {
                message: "message is empty".into(),
            });
        }
        self.require_codeleveler(session)?;
        let command_id = if message_id.is_empty() {
            new_id()
        } else {
            message_id.to_string()
        };
        let fingerprint = operation_fingerprint(&[
            "send",
            &session.native_session_id,
            &session.namespace,
            content,
        ]);
        let ledger = self.ledger();
        if let Some(record) = ledger
            .find(&session.scope(), &command_id)
            .map_err(ledger_error)?
        {
            if record.fingerprint != fingerprint {
                return Err(reused_id());
            }
            return match record.state {
                OperationState::Confirmed => {
                    self.settled_outcome(session, record, "operation was already accepted")
                }
                OperationState::Failed => Err(already_failed(&command_id, record.error_code)),
                OperationState::Submitted => Err(ControlError::OutcomeUnknown { command_id }),
                OperationState::Unknown => {
                    // 结果未知：绝不重发，只查权威快照，有证据才改记为已确认。
                    self.ensure_attached(session)?;
                    let (snapshot, view) = self.fetch_snapshot_fenced(session)?;
                    let superseded = ledger.has_later_send(&record).map_err(ledger_error)?;
                    if send_applied_in_snapshot(&snapshot, &record, superseded) {
                        self.reconciled(session, &record, view, "operation was reconciled")
                    } else {
                        Err(ControlError::OutcomeUnknown { command_id })
                    }
                }
            };
        }
        self.require_generation(session)?;
        self.ensure_attached(session)?;
        let (snapshot, view) = self.fetch_snapshot_fenced(session)?;
        require_accepting(&view)?;
        let body = if view.turn_running {
            json!({
                "type": "steer_current_turn",
                "session_id": session.native_session_id,
                "content": content,
                "message_id": command_id,
            })
        } else {
            json!({
                "type": "submit_message",
                "session_id": session.native_session_id,
                "content": content,
                "attachments": [],
            })
        };
        self.dispatch(
            session,
            &view,
            OperationKind::Send,
            command_id,
            fingerprint,
            content_fingerprint(content),
            snapshot_user_count(&snapshot),
            body,
        )
    }

    pub fn interrupt(&self, session: &SessionRef) -> Result<ControlOutcome, ControlError> {
        self.require_codeleveler(session)?;
        let previous = self
            .ledger()
            .latest(&session.scope(), OperationKind::Interrupt, None)
            .map_err(ledger_error)?
            .filter(blocks_repeat);
        if let Some(record) = previous {
            return self.reconcile_by(session, record, "turn is no longer running", |snapshot| {
                !turn_running_in_snapshot(snapshot)
            });
        }
        self.require_generation(session)?;
        self.require_connected(session)?;
        let (_, view) = self.fetch_snapshot_fenced(session)?;
        self.dispatch(
            session,
            &view,
            OperationKind::Interrupt,
            new_id(),
            operation_fingerprint(&["interrupt", &session.native_session_id]),
            String::new(),
            0,
            json!({"type": "cancel_current_turn", "session_id": session.native_session_id}),
        )
    }

    /// 提交审批决定。长期授权必须带 `confirm_persistent`，否则不发送。
    pub fn approval(
        &self,
        session: &SessionRef,
        request_id: &str,
        decision: ApprovalDecision,
        confirm_persistent: bool,
    ) -> Result<ControlOutcome, ControlError> {
        self.require_codeleveler(session)?;
        if decision.scope() == ApprovalScope::Persistent && !confirm_persistent {
            return Err(ControlError::ConfirmationRequired {
                decision: decision.as_str().into(),
            });
        }
        let fingerprint = operation_fingerprint(&[
            "approval",
            &session.native_session_id,
            request_id,
            decision.as_str(),
        ]);
        let operation_id =
            match self.repeatable_id(session, OperationKind::Approval, &fingerprint)? {
                Attempt::New(id) => id,
                Attempt::Settled(record) => {
                    return self.settled_outcome(session, record, "approval was already resolved")
                }
                Attempt::Unresolved(record) => {
                    return self.reconcile_by(
                        session,
                        record,
                        "approval is no longer pending",
                        |snapshot| !interaction_pending(snapshot, "approval", request_id),
                    )
                }
            };
        self.require_generation(session)?;
        self.require_connected(session)?;
        let (_, view) = self.fetch_snapshot_fenced(session)?;
        let approval = view
            .approval
            .as_ref()
            .ok_or_else(|| ControlError::Rejected {
                message: "no pending approval".into(),
            })?;
        if approval.request_id != request_id {
            return Err(ControlError::Rejected {
                message: "approval request does not match".into(),
            });
        }
        if !approval
            .choices
            .iter()
            .any(|choice| choice.decision == decision)
        {
            return Err(ControlError::Rejected {
                message: "approval option is not offered".into(),
            });
        }
        self.dispatch(
            session,
            &view,
            OperationKind::Approval,
            operation_id,
            fingerprint,
            request_id.to_string(),
            0,
            json!({
                "type": "approval_decision",
                "request_id": request_id,
                "decision": decision.as_str(),
            }),
        )
    }

    /// 回答澄清。多个问题逐题作答，缺任何一题都不提交。
    pub fn clarify(
        &self,
        session: &SessionRef,
        request_id: &str,
        answers: &[String],
    ) -> Result<ControlOutcome, ControlError> {
        self.require_codeleveler(session)?;
        let joined = answers.join("\u{1f}");
        let fingerprint =
            operation_fingerprint(&["clarify", &session.native_session_id, request_id, &joined]);
        let operation_id =
            match self.repeatable_id(session, OperationKind::Clarification, &fingerprint)? {
                Attempt::New(id) => id,
                Attempt::Settled(record) => {
                    return self.settled_outcome(
                        session,
                        record,
                        "clarification was already answered",
                    )
                }
                Attempt::Unresolved(record) => {
                    return self.reconcile_by(
                        session,
                        record,
                        "clarification is no longer pending",
                        |snapshot| !interaction_pending(snapshot, "clarification", request_id),
                    )
                }
            };
        self.require_generation(session)?;
        self.require_connected(session)?;
        let (_, view) = self.fetch_snapshot_fenced(session)?;
        let clarification = view
            .clarification
            .as_ref()
            .ok_or_else(|| ControlError::Rejected {
                message: "no pending clarification".into(),
            })?;
        if clarification.request_id != request_id {
            return Err(ControlError::Rejected {
                message: "clarification request does not match".into(),
            });
        }
        let answer = compose_answer(clarification, answers)?;
        self.dispatch(
            session,
            &view,
            OperationKind::Clarification,
            operation_id,
            fingerprint,
            request_id.to_string(),
            0,
            json!({
                "type": "answer_clarification",
                "request_id": request_id,
                "answer": answer,
                "session_id": session.native_session_id,
            }),
        )
    }

    /// 这个会话最近的操作，新的在前。
    pub fn operations(
        &self,
        session: &SessionRef,
        limit: u32,
    ) -> Result<Vec<SessionOperation>, ControlError> {
        let records = self
            .ledger()
            .list(&session.scope(), limit)
            .map_err(ledger_error)?;
        Ok(records.iter().map(SessionOperation::from).collect())
    }

    /// 用户确认知道某条命令结果未知。之后它不再计入待处理，也不再挡住同类新操作。
    pub fn acknowledge_operation(
        &self,
        session: &SessionRef,
        operation_id: &str,
    ) -> Result<SessionOperation, ControlError> {
        let ledger = self.ledger();
        let scope = session.scope();
        if !ledger
            .acknowledge(&scope, operation_id)
            .map_err(ledger_error)?
        {
            return Err(ControlError::Rejected {
                message: "operation is not waiting for acknowledgement".into(),
            });
        }
        ledger
            .find(&scope, operation_id)
            .map_err(ledger_error)?
            .map(|record| SessionOperation::from(&record))
            .ok_or_else(|| ControlError::Rejected {
                message: "operation does not exist".into(),
            })
    }

    /// 需要用户处理的会话：等审批、等回答，或有命令结果未知。
    /// 等审批和等回答只对本次运行接入过的会话可知。
    pub fn attention(&self) -> Vec<SessionAttention> {
        let unresolved = self.unresolved(None);
        let mut found: Vec<SessionAttention> = Vec::new();
        {
            let inner = self.lock();
            for (key, live) in &inner.sessions {
                let reasons = pending_reasons(live);
                if reasons.is_empty() {
                    continue;
                }
                let mut parts = key.splitn(3, '\u{0}');
                let mut next = || parts.next().unwrap_or_default().to_string();
                found.push(SessionAttention {
                    agent: next(),
                    native_session_id: next(),
                    namespace: next(),
                    reasons,
                });
            }
        }
        for record in unresolved {
            let existing = found.iter_mut().find(|item| {
                item.agent == record.scope.agent
                    && item.native_session_id == record.scope.native_session_id
                    && item.namespace == record.scope.namespace
            });
            match existing {
                Some(item) if item.reasons.contains(&AttentionReason::OutcomeUnknown) => {}
                Some(item) => item.reasons.push(AttentionReason::OutcomeUnknown),
                None => found.push(SessionAttention {
                    agent: record.scope.agent,
                    native_session_id: record.scope.native_session_id,
                    namespace: record.scope.namespace,
                    reasons: vec![AttentionReason::OutcomeUnknown],
                }),
            }
        }
        found.sort_by(|left, right| {
            (&left.agent, &left.native_session_id, &left.namespace).cmp(&(
                &right.agent,
                &right.native_session_id,
                &right.namespace,
            ))
        });
        found
    }

    pub fn shutdown(&self) -> ShutdownReport {
        let inner = self.lock();
        let closed = inner.sessions.len() as u32;
        for live in inner.sessions.values() {
            live.stop.stop();
        }
        ShutdownReport {
            closed_subscriptions: closed,
            cancelled_turns: 0,
        }
    }

    pub fn view(&self, session: &SessionRef) -> Option<LiveSessionView> {
        let mut view = {
            let inner = self.lock();
            let live = find_live(&inner.sessions, session)?;
            view_of(session, live, &inner)
        };
        view.unresolved_operations = self
            .unresolved(Some(&session.scope()))
            .iter()
            .map(SessionOperation::from)
            .collect();
        Some(view)
    }

    /// 打开的详情每秒对一次权威 Snapshot。事件流可能丢掉终态，不能让「运行中」一直留着。
    /// 只更新头信息，不替换已经投影的消息。快照失败时保留缓存，不断成完成。
    /// 断线时不查：恢复连接由重连负责，不能一边显示离线一边刷新内容。
    pub fn reconcile_view(&self, session: &SessionRef) -> Option<LiveSessionView> {
        let key = session_key(session);
        let target = {
            let inner = self.lock();
            let live = find_live(&inner.sessions, session)?;
            live.projection
                .connected()
                .then(|| (live.socket.clone(), live.generation))
        };
        if let Some((socket, generation)) = target {
            if let Ok(info) = self.runtime_info(&socket) {
                self.update_current(&key, generation, |live| {
                    live.accepting_work = info.accepting_work;
                    live.runtime_capabilities = info.capabilities;
                });
            }
            if let Ok(snapshot) = self.session_snapshot(&socket, &session.native_session_id) {
                self.apply_header(&key, generation, &snapshot);
            }
        }
        self.view(session)
    }

    pub fn stamp_list(&self, items: &mut [SessionListItem]) {
        let unresolved = self.unresolved(None);
        let launchable = self.can_launch();
        for item in items {
            self.stamp_item(item, launchable);
            let waiting = unresolved.iter().any(|record| {
                record.scope.agent == item.agent
                    && record.scope.native_session_id == item.native_session_id
                    && record.scope.namespace == item.namespace
            });
            if waiting {
                item.attention.push(AttentionReason::OutcomeUnknown);
            }
        }
    }

    fn stamp_item(&self, item: &mut SessionListItem, launchable: bool) {
        if item.agent != AGENT {
            return;
        }
        let session = SessionRef {
            agent: item.agent.clone(),
            native_session_id: item.native_session_id.clone(),
            namespace: item.namespace.clone(),
            project: item.project.clone(),
            generation: None,
        };
        let inner = self.lock();
        if let Some(live) = find_live(&inner.sessions, &session) {
            item.runtime_verified = true;
            item.runtime_status = runtime_label(&live.projection);
            item.capabilities = capabilities_for(live, launchable);
            item.attention = pending_reasons(live);
            return;
        }
        let matching = |online: bool| {
            inner.probes.iter().any(|probe| {
                probe.online == online
                    && leveler_discover::matches_probe(&item.namespace, &item.project, probe)
            })
        };
        if matching(true) {
            item.runtime_verified = true;
            item.runtime_status = "online".into();
            item.capabilities.muxlayer_attach = true;
            item.capabilities.muxlayer_open = true;
        } else if matching(false) {
            item.runtime_verified = true;
            item.runtime_status = "offline".into();
            item.capabilities.muxlayer_open = launchable;
        } else {
            item.capabilities.muxlayer_open = launchable;
        }
    }

    pub fn stamp_read(&self, page: &mut SessionReadPage) {
        let session = SessionRef {
            agent: page.agent.clone(),
            native_session_id: page.native_session_id.clone(),
            namespace: page.namespace.clone(),
            project: String::new(),
            generation: None,
        };
        let inner = self.lock();
        if let Some(live) = find_live(&inner.sessions, &session) {
            page.runtime_verified = true;
            page.runtime_status = runtime_label(&live.projection);
        }
    }

    fn ledger(&self) -> Ledger {
        self.lock().ledger.clone()
    }

    fn unresolved(&self, scope: Option<&SessionScope>) -> Vec<OperationRecord> {
        self.ledger().unresolved(scope).unwrap_or_else(|err| {
            tracing::warn!("[session-host] cannot read the operation ledger: {err}");
            Vec::new()
        })
    }

    fn can_launch(&self) -> bool {
        let available = Arc::clone(&self.lock().launch_available);
        available()
    }

    /// 登记、发送、记结果。登记失败或编号已被占用时不发送。
    ///
    /// `accept` 检查成功应答，返回 `None` 表示应答说明不了有没有执行。
    fn deliver_recorded(
        &self,
        scope: &SessionScope,
        generation: u64,
        socket: &Path,
        command: Command,
        accept: impl FnOnce(&Value) -> Option<Option<String>>,
    ) -> Result<Value, ControlError> {
        let ledger = self.ledger();
        let operation_id = command.operation_id;
        let submitted_at = leveler_ledger::now();
        let registered = ledger
            .begin(&OperationRecord {
                scope: scope.clone(),
                operation_id: operation_id.clone(),
                kind: command.kind,
                generation,
                fingerprint: command.fingerprint,
                target: command.target,
                pre_sequence: command.pre_sequence,
                pre_user_count: command.pre_user_count,
                state: OperationState::Submitted,
                error_code: None,
                result_session_id: None,
                acknowledged: false,
                updated_at: submitted_at.clone(),
                submitted_at,
            })
            .map_err(ledger_error)?;
        if !registered {
            // 另一个线程刚登记了同一编号，以它的结果为准。
            return Err(ControlError::OutcomeUnknown {
                command_id: operation_id,
            });
        }
        let result = match leveler_client::command(socket, TIMEOUT, &command.body) {
            Ok(body) => match accept(&body) {
                Some(session_id) => Ok((body, session_id)),
                None => Err(ControlError::OutcomeUnknown {
                    command_id: operation_id.clone(),
                }),
            },
            Err(failure) if failure.maybe_sent => Err(ControlError::OutcomeUnknown {
                command_id: operation_id.clone(),
            }),
            Err(failure) => Err(match failure.error {
                WireError::Io(_) => {
                    self.note_unreachable(socket);
                    ControlError::RuntimeOffline {
                        socket: socket.display().to_string(),
                    }
                }
                error => map_wire(error, &scope.native_session_id),
            }),
        };
        let (state, code, session_id) = match &result {
            Ok((_, session_id)) => (OperationState::Confirmed, None, session_id.as_deref()),
            Err(ControlError::OutcomeUnknown { .. }) => (OperationState::Unknown, None, None),
            Err(err) => (OperationState::Failed, Some(err.code()), None),
        };
        if let Err(err) = ledger.settle(scope, &operation_id, state, code, session_id) {
            // 结果已知但没记下来：这一行停在「已提交」，重启后按结果未知处理，不会重发。
            tracing::warn!("[session-host] cannot record an operation result: {err}");
        }
        result.map(|(body, _)| body)
    }

    /// 在当前连接上发一条命令。连接已经换代时拒绝。
    #[allow(clippy::too_many_arguments)]
    fn dispatch(
        &self,
        session: &SessionRef,
        view: &LiveSessionView,
        kind: OperationKind,
        operation_id: String,
        fingerprint: String,
        target: String,
        pre_user_count: usize,
        body: Value,
    ) -> Result<ControlOutcome, ControlError> {
        let generation = u64::from(view.generation);
        let current = self
            .current_generation(&session_key(session))
            .unwrap_or_default();
        if current != generation {
            return Err(ControlError::StaleGeneration {
                expected: generation,
                current,
            });
        }
        let pre_sequence = view_sequence(view);
        self.deliver_recorded(
            &session.scope(),
            generation,
            Path::new(&view.socket),
            Command {
                kind,
                fingerprint,
                target,
                pre_sequence,
                pre_user_count,
                body: deliver(
                    &operation_id,
                    &session.native_session_id,
                    pre_sequence,
                    body,
                ),
                operation_id: operation_id.clone(),
            },
            |_| Some(None),
        )?;
        Ok(ControlOutcome {
            outcome: "accepted".into(),
            command_id: operation_id,
            message: String::new(),
            view: self.view_required(session)?,
        })
    }

    /// 审批和澄清没有调用方给的编号，用内容指纹。明确失败过或用户已确认知道结果未知的，
    /// 允许用新编号再交一次；其余情况返回上一次的结果。
    fn repeatable_id(
        &self,
        session: &SessionRef,
        kind: OperationKind,
        fingerprint: &str,
    ) -> Result<Attempt, ControlError> {
        let previous = self
            .ledger()
            .latest(&session.scope(), kind, Some(fingerprint))
            .map_err(ledger_error)?;
        let prefix = match kind {
            OperationKind::Approval => "appr",
            _ => "clar",
        };
        Ok(match previous {
            None => Attempt::New(format!("{prefix}_{fingerprint}")),
            Some(record) if record.state == OperationState::Confirmed => Attempt::Settled(record),
            Some(record) if blocks_repeat(&record) => Attempt::Unresolved(record),
            Some(_) => Attempt::New(format!("{prefix}_{}", new_id())),
        })
    }

    /// 结果未知的操作只查权威快照，`applied` 为真才改记为已确认。
    fn reconcile_by(
        &self,
        session: &SessionRef,
        record: OperationRecord,
        message: &str,
        applied: impl FnOnce(&Value) -> bool,
    ) -> Result<ControlOutcome, ControlError> {
        if record.state == OperationState::Unknown {
            self.ensure_attached(session)?;
            let (snapshot, view) = self.fetch_snapshot_fenced(session)?;
            if applied(&snapshot) {
                return self.reconciled(session, &record, view, message);
            }
        }
        Err(ControlError::OutcomeUnknown {
            command_id: record.operation_id,
        })
    }

    fn reconciled(
        &self,
        session: &SessionRef,
        record: &OperationRecord,
        view: LiveSessionView,
        message: &str,
    ) -> Result<ControlOutcome, ControlError> {
        self.ledger()
            .settle(
                &record.scope,
                &record.operation_id,
                OperationState::Confirmed,
                None,
                None,
            )
            .map_err(ledger_error)?;
        Ok(ControlOutcome {
            outcome: "reconciled".into(),
            command_id: record.operation_id.clone(),
            message: message.into(),
            view: self.view(session).unwrap_or(view),
        })
    }

    fn settled_outcome(
        &self,
        session: &SessionRef,
        record: OperationRecord,
        message: &str,
    ) -> Result<ControlOutcome, ControlError> {
        let view = match self.view(session) {
            Some(view) => view,
            None => self.attach(session)?,
        };
        Ok(ControlOutcome {
            outcome: "accepted".into(),
            command_id: record.operation_id,
            message: message.into(),
            view,
        })
    }

    fn require_codeleveler(&self, session: &SessionRef) -> Result<(), ControlError> {
        if session.agent != AGENT {
            return Err(ControlError::NotCodeleveler);
        }
        Ok(())
    }

    fn require_generation(&self, session: &SessionRef) -> Result<(), ControlError> {
        let Some(expected) = session.generation.map(u64::from) else {
            return Ok(());
        };
        let current = self
            .current_generation(&session_key(session))
            .unwrap_or_default();
        if current != expected {
            return Err(ControlError::StaleGeneration { expected, current });
        }
        Ok(())
    }

    fn require_connected(&self, session: &SessionRef) -> Result<(), ControlError> {
        let inner = self.lock();
        let live =
            find_live(&inner.sessions, session).ok_or_else(|| ControlError::SessionMissing {
                session_id: session.native_session_id.clone(),
            })?;
        if !live.projection.connected() {
            return Err(ControlError::RuntimeOffline {
                socket: live.socket.display().to_string(),
            });
        }
        Ok(())
    }

    /// 本次运行还没接入过就先接入；接入过但断着，不在这里悄悄重连。
    fn ensure_attached(&self, session: &SessionRef) -> Result<(), ControlError> {
        let known = find_live(&self.lock().sessions, session).is_some();
        if known {
            return self.require_connected(session);
        }
        self.attach(session).map(|_| ())
    }

    fn online_socket(&self, session: &SessionRef) -> Result<PathBuf, ControlError> {
        let (home, mut candidates) = {
            let inner = self.lock();
            let current = find_live(&inner.sessions, session).map(|live| live.socket.clone());
            let noted = inner
                .probes
                .iter()
                .find(|probe| {
                    leveler_discover::matches_probe(&session.namespace, &session.project, probe)
                })
                .map(|probe| PathBuf::from(&probe.socket));
            let known: Vec<PathBuf> = current.into_iter().chain(noted).collect();
            (inner.home.clone(), known)
        };
        for hash in candidate_hashes(&session.namespace, &session.project) {
            candidates.push(leveler_discover::socket_for_hash(&home, &hash));
        }
        candidates.sort();
        candidates.dedup();
        let mut last = String::new();
        for socket in candidates {
            let probe = probe_one(&socket, &session.project, TIMEOUT);
            last = probe.socket.clone();
            let online = probe.online;
            self.note_probe(probe);
            if online {
                return Ok(socket);
            }
        }
        Err(ControlError::RuntimeOffline { socket: last })
    }

    fn ensure_runtime(&self, workspace: Option<&Path>) -> Result<PathBuf, ControlError> {
        let home = self.lock().home.clone();
        let socket = match workspace {
            Some(workspace) => {
                let canonical =
                    std::fs::canonicalize(workspace).unwrap_or_else(|_| workspace.to_path_buf());
                leveler_discover::socket_for_hash(
                    &home,
                    &leveler_discover::path_hash(&canonical.to_string_lossy()),
                )
            }
            None => leveler_discover::socket_for_hash(
                &home,
                &leveler_discover::path_hash(leveler_discover::NO_WORKSPACE),
            ),
        };
        let workspace_text = workspace
            .map(|path| path.display().to_string())
            .unwrap_or_default();
        if let Some(noted) = self.lock().probes.iter().find(|probe| {
            probe.online
                && (probe.socket == socket.display().to_string()
                    || (!workspace_text.is_empty() && probe.workspace == workspace_text))
        }) {
            let path = PathBuf::from(&noted.socket);
            if probe_one(&path, &workspace_text, TIMEOUT).online {
                return Ok(path);
            }
        }
        if probe_one(&socket, &workspace_text, TIMEOUT).online {
            return Ok(socket);
        }
        let request = LaunchRequest {
            home,
            workspace: workspace.map(Path::to_path_buf),
            socket: socket.clone(),
        };
        let launcher = Arc::clone(&self.lock().launcher);
        {
            let mut inner = self.lock();
            inner.spawn_count += 1;
        }
        launcher(&request).map_err(|message| ControlError::Launch { message })?;
        let deadline = std::time::Instant::now() + Duration::from_secs(15);
        while std::time::Instant::now() < deadline {
            if probe_one(&socket, &workspace_text, Duration::from_millis(200)).online {
                return Ok(socket);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        Err(ControlError::Launch {
            message: format!("runtime did not answer on {}", socket.display()),
        })
    }

    /// 重读权威快照并应用头信息。等回应期间连接换了代，就拒绝继续。
    fn fetch_snapshot_fenced(
        &self,
        session: &SessionRef,
    ) -> Result<(Value, LiveSessionView), ControlError> {
        let key = session_key(session);
        let (socket, generation) = {
            let inner = self.lock();
            let live = find_live(&inner.sessions, session).ok_or_else(|| {
                ControlError::SessionMissing {
                    session_id: session.native_session_id.clone(),
                }
            })?;
            (live.socket.clone(), live.generation)
        };
        let snapshot = self.session_snapshot(&socket, &session.native_session_id)?;
        if !self.apply_header(&key, generation, &snapshot) {
            return Err(ControlError::Conflict {
                message: "session was reattached while refreshing snapshot".into(),
            });
        }
        let view = self.view_required(session)?;
        Ok((snapshot.body, view))
    }

    fn runtime_info(&self, socket: &Path) -> Result<RuntimeInfo, ControlError> {
        let frame = leveler_client::request(socket, TIMEOUT, &tagged("runtime_info", None))
            .map_err(|err| map_wire(err, ""))?;
        if let Some(err) = super::leveler_wire::response_error(&frame.body) {
            return Err(ControlError::Protocol {
                message: err.message,
            });
        }
        let info = frame.body.get("body").cloned().unwrap_or_default();
        Ok(RuntimeInfo {
            runtime_id: info
                .get("runtime_id")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string(),
            pid: info.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32,
            // 没有报告就不算可用，和发现阶段的口径一致。
            accepting_work: info
                .pointer("/health/accepting_work")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            capabilities: frame.capabilities,
        })
    }

    fn next_ticket(&self) -> u64 {
        let mut inner = self.lock();
        inner.snapshot_tickets += 1;
        inner.snapshot_tickets
    }

    /// 读这个会话的权威快照，并确认回来的就是它。
    fn session_snapshot(
        &self,
        socket: &Path,
        session_id: &str,
    ) -> Result<FetchedSnapshot, ControlError> {
        let ticket = self.next_ticket();
        let frame = leveler_client::call(
            socket,
            TIMEOUT,
            &tagged("snapshot", Some(json!({"session_id": session_id}))),
        )
        .map_err(|err| map_wire(err, session_id))?;
        if response_kind(&frame) != "snapshot" {
            return Err(ControlError::Protocol {
                message: "snapshot response is missing".into(),
            });
        }
        let body = frame.get("body").cloned().unwrap_or_default();
        if snapshot_id(&body) != session_id {
            return Err(ControlError::SessionMissing {
                session_id: session_id.to_string(),
            });
        }
        Ok(FetchedSnapshot { ticket, body })
    }

    /// 装上一代新连接。比它更晚发出的快照已经装好时，保留那一份。
    fn install(
        &self,
        session: &SessionRef,
        socket: &Path,
        info: &RuntimeInfo,
        snapshot: &FetchedSnapshot,
    ) -> Result<(), ControlError> {
        let key = session_key(session);
        // 重启后代次接着台账里的往上走，旧命令不会和新连接撞号。
        let recorded = self
            .ledger()
            .max_generation(&session.scope())
            .map_err(ledger_error)?;
        let mut inner = self.lock();
        let previous = match inner.sessions.remove(&key) {
            Some(live) if live.snapshot_ticket > snapshot.ticket && live.projection.connected() => {
                inner.sessions.insert(key, live);
                return Ok(());
            }
            other => other,
        };
        let generation = previous
            .as_ref()
            .map(|live| live.generation)
            .unwrap_or(0)
            .max(recorded)
            + 1;
        let mut projection = Projection::default();
        if let Some(live) = previous {
            live.stop.stop();
            projection = live.projection;
        }
        projection.observe_instance(&info.runtime_id, info.pid);
        projection.replace_snapshot(&snapshot.body);
        let stop = Arc::new(StopSignal::default());
        inner.sessions.insert(
            key.clone(),
            Live {
                socket: socket.to_path_buf(),
                project: session.project.clone(),
                generation,
                stop: Arc::clone(&stop),
                accepting_work: info.accepting_work,
                runtime_capabilities: info.capabilities.clone(),
                snapshot_ticket: snapshot.ticket,
                projection,
            },
        );
        drop(inner);
        let follower = Follower {
            controller: self.clone(),
            key,
            socket: socket.to_path_buf(),
            session_id: session.native_session_id.clone(),
            generation,
            stop,
        };
        std::thread::spawn(move || follower.run());
        Ok(())
    }

    fn note_unreachable(&self, socket: &Path) {
        let path = socket.display().to_string();
        let mut inner = self.lock();
        if let Some(probe) = inner.probes.iter_mut().find(|probe| probe.socket == path) {
            probe.online = false;
            probe.accepting_work = false;
            probe.active_turns = 0;
            probe.error = "runtime stopped answering".into();
        }
    }

    fn update_current(&self, key: &str, generation: u64, update: impl FnOnce(&mut Live)) -> bool {
        let mut inner = self.lock();
        match inner.sessions.get_mut(key) {
            Some(live) if live.generation == generation => {
                update(live);
                true
            }
            _ => false,
        }
    }

    /// 应用快照的头信息。同一代里后发先至时，旧回应不覆盖新的。
    /// 返回 `false` 只表示连接已经换代。
    fn apply_header(&self, key: &str, generation: u64, snapshot: &FetchedSnapshot) -> bool {
        self.update_current(key, generation, |live| {
            if snapshot.ticket > live.snapshot_ticket {
                live.snapshot_ticket = snapshot.ticket;
                live.projection.note_header(&snapshot.body);
            }
        })
    }

    fn current_generation(&self, key: &str) -> Option<u64> {
        self.lock().sessions.get(key).map(|live| live.generation)
    }

    fn view_required(&self, session: &SessionRef) -> Result<LiveSessionView, ControlError> {
        self.view(session)
            .ok_or_else(|| ControlError::SessionMissing {
                session_id: session.native_session_id.clone(),
            })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|err| err.into_inner())
    }
}

/// 上一次同样的操作怎么样了。
enum Attempt {
    New(String),
    Settled(OperationRecord),
    Unresolved(OperationRecord),
}

/// 还没有定论、用户也没确认过的操作，挡住同类新操作。
fn blocks_repeat(record: &OperationRecord) -> bool {
    match record.state {
        OperationState::Submitted => true,
        OperationState::Unknown => !record.acknowledged,
        OperationState::Confirmed | OperationState::Failed => false,
    }
}

/// 跟住一代连接的事件流。断开后自动重连，到上限停在离线。
struct Follower {
    controller: Controller,
    key: String,
    socket: PathBuf,
    session_id: String,
    generation: u64,
    stop: Arc<StopSignal>,
}

impl Follower {
    fn run(self) {
        let policy = self.controller.lock().policy;
        let mut attempt = 0_u32;
        // 第一次订阅时快照刚装好，不用再读；之后每次重连都要先订阅再读快照，
        // 这样快照之后的事件不会漏。
        let mut stream = leveler_client::subscribe(&self.socket, TIMEOUT, Some(&self.session_id))
            .map_err(|_| StreamFailure::Retry("runtime_offline"));
        loop {
            let reason = match stream {
                Ok(subscription) => {
                    let connected_at = Instant::now();
                    self.pump(subscription);
                    if connected_at.elapsed() >= policy.stable_after {
                        attempt = 0;
                    }
                    "stream_closed"
                }
                Err(StreamFailure::Retry(reason)) => reason,
                Err(StreamFailure::Fatal(reason)) => {
                    self.mark(|projection| projection.mark_offline(reason));
                    return;
                }
            };
            if self.ended() {
                return;
            }
            attempt += 1;
            if attempt > policy.max_attempts {
                self.mark(|projection| projection.mark_offline(reason));
                self.controller.note_unreachable(&self.socket);
                return;
            }
            self.mark(|projection| projection.mark_reconnecting(attempt, reason));
            if self.stop.wait(policy.delay(attempt)) || self.ended() {
                return;
            }
            stream = self.reopen();
        }
    }

    /// 读事件直到对端关闭或被停止。
    fn pump(&self, mut subscription: leveler_client::Subscription) {
        let _ = subscription.set_timeout(Duration::from_millis(400));
        while !self.ended() {
            match subscription.recv() {
                Ok(Some(frame)) => {
                    if response_kind(&frame) != "event" {
                        continue;
                    }
                    if let Some(event) = frame.get("body") {
                        self.mark(|projection| {
                            projection.apply_event(event);
                        });
                    }
                }
                Err(WireError::Timeout { .. }) => {}
                Ok(None) | Err(_) => return,
            }
        }
    }

    fn reopen(&self) -> Result<leveler_client::Subscription, StreamFailure> {
        let subscription = leveler_client::subscribe(&self.socket, TIMEOUT, Some(&self.session_id))
            .map_err(|err| stream_failure(map_wire(err, &self.session_id)))?;
        let info = self
            .controller
            .runtime_info(&self.socket)
            .map_err(stream_failure)?;
        let snapshot = self
            .controller
            .session_snapshot(&self.socket, &self.session_id)
            .map_err(stream_failure)?;
        self.controller
            .update_current(&self.key, self.generation, |live| {
                if self.stop.is_stopped() {
                    return;
                }
                live.accepting_work = info.accepting_work;
                live.runtime_capabilities = info.capabilities;
                live.snapshot_ticket = live.snapshot_ticket.max(snapshot.ticket);
                live.projection.observe_instance(&info.runtime_id, info.pid);
                live.projection.replace_snapshot(&snapshot.body);
                live.projection.missed_deltas = true;
            });
        Ok(subscription)
    }

    fn ended(&self) -> bool {
        self.stop.is_stopped()
            || self.controller.current_generation(&self.key) != Some(self.generation)
    }

    /// 已经被停掉的连接不能再改状态，否则会盖掉「已取消」或新一代的结果。
    fn mark(&self, update: impl FnOnce(&mut Projection)) {
        self.controller
            .update_current(&self.key, self.generation, |live| {
                if !self.stop.is_stopped() {
                    update(&mut live.projection);
                }
            });
    }
}

fn stream_failure(error: ControlError) -> StreamFailure {
    match error {
        ControlError::SessionMissing { .. } => StreamFailure::Fatal("session_missing"),
        ControlError::Unsupported { .. } => StreamFailure::Fatal("unsupported_protocol"),
        _ => StreamFailure::Retry("runtime_offline"),
    }
}

pub fn shared() -> Controller {
    static SHARED: OnceLock<Controller> = OnceLock::new();
    SHARED
        .get_or_init(|| {
            Controller::new(leveler_discover::leveler_home(), Arc::new(launch_runtime))
                .with_launch_check(Arc::new(runtime_binary_available))
        })
        .clone()
}

fn runtime_binary() -> PathBuf {
    std::env::var_os("LEVELER_BIN")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("leveler"))
}

/// 本机能不能启动 Runtime。找不到可执行文件时，不把「打开会话」报成可用。
fn runtime_binary_available() -> bool {
    if !cfg!(unix) {
        return false;
    }
    let binary = runtime_binary();
    if binary.components().count() > 1 {
        return binary.is_file();
    }
    std::env::var_os("PATH").is_some_and(|path| {
        std::env::split_paths(&path).any(|directory| directory.join(&binary).is_file())
    })
}

pub fn launch_runtime(request: &LaunchRequest) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        use std::process::Stdio;
        let ready = std::env::temp_dir().join(format!(
            "muxlayer-leveler-{}-{}.json",
            std::process::id(),
            READY_SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let log_path = request.home.join("run").join("muxlayer-serve.log");
        if let Some(parent) = log_path.parent() {
            std::fs::create_dir_all(parent).map_err(|err| err.to_string())?;
        }
        let log = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&log_path)
            .map_err(|err| err.to_string())?;
        let mut command = std::process::Command::new(runtime_binary());
        command
            .env("LEVELER_HOME", &request.home)
            .stdin(Stdio::null())
            .stdout(Stdio::from(log.try_clone().map_err(|err| err.to_string())?))
            .stderr(Stdio::from(log));
        if let Some(workspace) = &request.workspace {
            command.arg("--repo").arg(workspace).arg("serve");
        } else {
            command.arg("serve").arg("--no-workspace");
        }
        // 不传 --config-dir。二进制会按自己的规则解析配置，避免指到错误目录。
        command.arg("--ready-json").arg(&ready);
        let _ = std::fs::remove_file(&ready);
        command.process_group(0);
        let mut child = command.spawn().map_err(|err| err.to_string())?;
        std::thread::spawn(move || {
            let _ = child.wait();
        });
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = request;
        Err("launching a CodeLeveler runtime requires a unix socket".into())
    }
}

static READY_SEQ: AtomicU64 = AtomicU64::new(0);

fn note_probe(probes: &mut Vec<RuntimeProbe>, probe: RuntimeProbe) {
    if let Some(existing) = probes.iter_mut().find(|item| item.socket == probe.socket) {
        *existing = probe;
    } else {
        probes.push(probe);
    }
}

fn session_key(session: &SessionRef) -> String {
    format!(
        "{}\u{0}{}\u{0}{}",
        session.agent, session.native_session_id, session.namespace
    )
}

fn find_live<'a>(sessions: &'a HashMap<String, Live>, session: &SessionRef) -> Option<&'a Live> {
    let exact = session_key(session);
    if let Some(live) = sessions.get(&exact) {
        return Some(live);
    }
    // Only an empty namespace may fall back to a unique agent+session match.
    // Never match by project or substring: two namespaces can share a project.
    if !session.namespace.is_empty() {
        return None;
    }
    let mut matches = sessions.iter().filter(|(key, _)| key_matches(key, session));
    let first = matches.next()?;
    if matches.next().is_some() {
        return None;
    }
    Some(first.1)
}

fn key_matches(key: &str, session: &SessionRef) -> bool {
    let mut parts = key.split('\u{0}');
    parts.next() == Some(session.agent.as_str())
        && parts.next() == Some(session.native_session_id.as_str())
        && (session.namespace.is_empty() || parts.next() == Some(session.namespace.as_str()))
}

fn find_live_mut<'a>(
    sessions: &'a mut HashMap<String, Live>,
    session: &SessionRef,
) -> Option<&'a mut Live> {
    sessions.get_mut(&session_key(session))
}

fn view_of(session: &SessionRef, live: &Live, inner: &Inner) -> LiveSessionView {
    let resumable = live.projection.connected()
        && !live.projection.turn_running
        && (!live.projection.task_terminal.is_empty()
            || live.projection.native_status == "interrupted");
    LiveSessionView {
        agent: session.agent.clone(),
        native_session_id: session.native_session_id.clone(),
        namespace: session.namespace.clone(),
        project: if session.project.is_empty() {
            live.project.clone()
        } else {
            session.project.clone()
        },
        socket: live.socket.display().to_string(),
        generation: live.generation as u32,
        connection: live.projection.connection.clone(),
        reconnect_attempt: live.projection.reconnect_attempt,
        reconnect_limit: inner.policy.max_attempts,
        connection_error: live.projection.connection_error.clone(),
        runtime_online: live.projection.connected(),
        accepting_work: live.accepting_work,
        runtime_capabilities: live.runtime_capabilities.clone(),
        runtime_id: live.projection.runtime_id.clone(),
        runtime_pid: live.projection.pid,
        turn_running: live.projection.turn_running,
        native_status: live.projection.native_status.clone(),
        task_terminal: live.projection.task_terminal.clone(),
        goal: live.projection.goal.clone(),
        plan_steps: live.projection.plan_steps.clone(),
        messages: live.projection.rows(),
        approval: live.projection.approval.clone(),
        clarification: live.projection.clarification.clone(),
        background: live.projection.background.clone(),
        omitted_turns: live.projection.omitted_turns,
        missed_deltas: live.projection.missed_deltas,
        restarted: live.projection.restarted,
        resumable_task: resumable,
        last_sequence: live.projection.last_sequence.unwrap_or(0),
        has_sequence: live.projection.last_sequence.is_some(),
        capabilities: capabilities_for(live, (inner.launch_available)()),
        unresolved_operations: Vec::new(),
    }
}

fn view_sequence(view: &LiveSessionView) -> Option<i64> {
    view.has_sequence.then_some(view.last_sequence)
}

fn runtime_label(projection: &Projection) -> String {
    match projection.connection.as_str() {
        "reconnecting" => "reconnecting".into(),
        "offline" => "offline".into(),
        _ if projection.turn_running => "running".into(),
        _ => "idle".into(),
    }
}

/// 只报当前真能操作的。断着时只剩重连和打开；Runtime 不接新任务时不能发消息或继续任务。
fn capabilities_for(live: &Live, launchable: bool) -> SessionCapabilities {
    let projection = &live.projection;
    let connected = projection.connected();
    let idle = connected && !projection.turn_running;
    let running = connected && projection.turn_running;
    SessionCapabilities {
        muxlayer_attach: connected,
        muxlayer_reconnect: !connected,
        muxlayer_open: connected || launchable,
        muxlayer_submit: idle && live.accepting_work,
        muxlayer_resume: idle && live.accepting_work,
        muxlayer_steer: running && live.accepting_work,
        muxlayer_interrupt: running,
        muxlayer_approval: connected && projection.approval.is_some(),
        muxlayer_clarification: connected && projection.clarification.is_some(),
        ..SessionCapabilities::for_agent(AGENT)
    }
}

/// 断着时看到的待审批可能早就处理掉了，不计入待处理。
fn pending_reasons(live: &Live) -> Vec<AttentionReason> {
    if !live.projection.connected() {
        return Vec::new();
    }
    let approval = live.projection.approval.as_ref();
    let clarification = live.projection.clarification.as_ref();
    approval
        .map(|_| AttentionReason::Approval)
        .into_iter()
        .chain(clarification.map(|_| AttentionReason::Clarification))
        .collect()
}

fn require_accepting(view: &LiveSessionView) -> Result<(), ControlError> {
    if view.accepting_work {
        Ok(())
    } else {
        Err(ControlError::NotAccepting)
    }
}

fn reused_id() -> ControlError {
    ControlError::Conflict {
        message: "operation id was reused with different content".into(),
    }
}

fn already_failed(command_id: &str, code: Option<String>) -> ControlError {
    ControlError::AlreadyFailed {
        command_id: command_id.to_string(),
        code: code.unwrap_or_else(|| "LEVELER_PROTOCOL".into()),
    }
}

fn ledger_error(message: String) -> ControlError {
    ControlError::Ledger { message }
}

fn snapshot_id(snapshot: &Value) -> String {
    snapshot
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

fn namespace_for(home: &Path, workspace: &Path) -> String {
    let canonical_home = std::fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    let path = workspace.to_string_lossy();
    let slug: String = path
        .chars()
        .map(|ch| if ch.is_ascii_alphanumeric() { ch } else { '-' })
        .collect();
    format!(
        "{}:{slug}-{}",
        canonical_home.display(),
        leveler_discover::path_hash(&path)
    )
}

fn normalize_collaboration(value: &str) -> Result<&'static str, ControlError> {
    match value {
        "" | "chat" => Ok("chat"),
        "plan" => Ok("plan"),
        "goal" => Ok("goal"),
        _ => Err(ControlError::Unsupported {
            message: "collaboration must be chat, plan, or goal".into(),
        }),
    }
}

/// 协议只有一个回答字段，多个问题按「标题: 回答」逐行拼。缺答绝不代填。
fn compose_answer(
    clarification: &LiveClarification,
    answers: &[String],
) -> Result<String, ControlError> {
    let expected = clarification.questions.len().max(1);
    if answers.len() > expected {
        return Err(ControlError::Rejected {
            message: format!("{expected} answer(s) expected, got {}", answers.len()),
        });
    }
    let missing: Vec<usize> = (0..expected)
        .filter(|index| {
            answers
                .get(*index)
                .is_none_or(|answer| answer.trim().is_empty())
        })
        .collect();
    if !missing.is_empty() {
        return Err(ControlError::AnswerMissing { questions: missing });
    }
    if expected == 1 {
        return Ok(answers[0].clone());
    }
    Ok(clarification
        .questions
        .iter()
        .zip(answers)
        .map(|(question, answer)| {
            let title = if question.header.is_empty() {
                &question.question
            } else {
                &question.header
            };
            format!("{title}: {answer}")
        })
        .collect::<Vec<_>>()
        .join("\n"))
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn map_wire(err: WireError, session_id: &str) -> ControlError {
    if is_outcome_unknown(&err) {
        return ControlError::OutcomeUnknown {
            command_id: String::new(),
        };
    }
    if is_conflict(&err) {
        return ControlError::Conflict {
            message: err.to_string(),
        };
    }
    if is_session_missing(&err) {
        return ControlError::SessionMissing {
            session_id: session_id.to_string(),
        };
    }
    match err {
        WireError::IncompatibleMajor { got, ours } => ControlError::Unsupported {
            message: format!(
                "incompatible CodeLeveler protocol major: runtime {got}, MuxLayer {ours}"
            ),
        },
        WireError::Timeout { operation } => ControlError::Protocol {
            message: format!("{operation} timed out"),
        },
        other => ControlError::Protocol {
            message: other.to_string(),
        },
    }
}

fn content_fingerprint(content: &str) -> String {
    operation_fingerprint(&["content", content])
}

fn operation_fingerprint(parts: &[&str]) -> String {
    let mut hasher = Sha256::new();
    for part in parts {
        hasher.update((part.len() as u64).to_be_bytes());
        hasher.update(part.as_bytes());
    }
    format!("{:x}", hasher.finalize())
}

fn snapshot_user_count(snapshot: &Value) -> usize {
    snapshot
        .get("messages")
        .and_then(Value::as_array)
        .map(|messages| {
            messages
                .iter()
                .filter(|message| message.get("role").and_then(Value::as_str) == Some("user"))
                .count()
        })
        .unwrap_or(0)
}

fn snapshot_last_user_text(snapshot: &Value) -> String {
    snapshot
        .get("messages")
        .and_then(Value::as_array)
        .and_then(|messages| {
            messages
                .iter()
                .rev()
                .find(|message| message.get("role").and_then(Value::as_str) == Some("user"))
        })
        .and_then(|message| message.get("text").and_then(Value::as_str))
        .unwrap_or("")
        .to_string()
}

/// 权威快照能不能证明这条消息已经送达。编号对得上最可靠；
/// 否则要求会话往前走了，且最后一条用户消息正文一致，并且之后没有再发过别的消息。
fn send_applied_in_snapshot(snapshot: &Value, record: &OperationRecord, superseded: bool) -> bool {
    let same_id = snapshot
        .get("messages")
        .and_then(Value::as_array)
        .is_some_and(|messages| {
            messages.iter().any(|message| {
                message.get("role").and_then(Value::as_str) == Some("user")
                    && message.get("id").and_then(Value::as_str) == Some(&record.operation_id)
            })
        });
    if same_id {
        return true;
    }
    if superseded {
        return false;
    }
    let sequence = snapshot.get("last_sequence").and_then(Value::as_i64);
    let sequence_moved = match (record.pre_sequence, sequence) {
        (Some(before), Some(after)) => after > before,
        _ => false,
    };
    (sequence_moved || snapshot_user_count(snapshot) > record.pre_user_count)
        && content_fingerprint(&snapshot_last_user_text(snapshot)) == record.target
}

fn turn_running_in_snapshot(snapshot: &Value) -> bool {
    snapshot
        .pointer("/execution_task/running")
        .and_then(Value::as_bool)
        == Some(true)
        || snapshot
            .get("finalization_stage")
            .is_some_and(|value| !value.is_null())
        || snapshot
            .get("active_tools")
            .and_then(Value::as_array)
            .is_some_and(|tools| !tools.is_empty())
        || snapshot.get("status").and_then(Value::as_str) == Some("running")
}

fn interaction_pending(snapshot: &Value, kind: &str, request_id: &str) -> bool {
    snapshot
        .get("pending_interactions")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items.iter().any(|item| {
                item.get("type").and_then(Value::as_str) == Some(kind)
                    && item.pointer("/request/id").and_then(Value::as_str) == Some(request_id)
            })
        })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::session_host::leveler_client::script::{Reply, Script};
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize, Ordering};
    use std::sync::Arc;

    fn info() -> Value {
        json!({
            "type": "runtime_info",
            "body": {"runtime_id": "rt-1", "pid": 9, "version": "1.0.27", "health": {"accepting_work": true, "active_turns": 1}}
        })
    }

    fn snapshot(id: &str, status: &str) -> Value {
        json!({
            "type": "snapshot",
            "body": {"id": id, "status": status, "goal": "watch the file", "messages": [], "last_sequence": 3}
        })
    }

    fn script_for(status: &'static str) -> Script {
        Script::spawn(move |request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => Reply::Json(snapshot(
                request["body"]["session_id"].as_str().unwrap_or("sess"),
                status,
            )),
            Some("subscribe") => Reply::Subscribe(vec![]),
            Some("deliver") | Some("create_session_identified") => {
                Reply::Json(json!({"type": "ack"}))
            }
            _ => Reply::Json(json!({"type": "error", "body": {"message": "unexpected"}})),
        })
    }

    fn session(project: &str) -> SessionRef {
        SessionRef {
            agent: AGENT.into(),
            native_session_id: "sess-1".into(),
            namespace: format!("home:{project}"),
            project: project.into(),
            generation: None,
        }
    }

    fn controller(script: &Script, project: &str) -> Controller {
        let controller =
            Controller::new(PathBuf::from("/tmp/muxlayer-p2-home"), Arc::new(|_| Ok(())));
        controller.note_probe(RuntimeProbe {
            socket: script.path().display().to_string(),
            workspace: project.into(),
            online: true,
            runtime_id: "rt-1".into(),
            pid: 9,
            version: "1.0.27".into(),
            config_fingerprint: String::new(),
            accepting_work: true,
            active_turns: 1,
            error: String::new(),
        });
        controller
    }

    fn command_types(script: &Script) -> Vec<String> {
        script
            .requests()
            .iter()
            .filter_map(|request| {
                if request["type"] == "deliver" {
                    request
                        .pointer("/body/body/command/type")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                } else {
                    request["type"].as_str().map(str::to_string)
                }
            })
            .collect()
    }

    #[test]
    fn attach_does_not_create_or_launch_a_runtime() {
        let script = script_for("running");
        let controller = controller(&script, "/tmp/project-a");
        let view = controller.attach(&session("/tmp/project-a")).unwrap();
        assert_eq!(view.native_session_id, "sess-1");
        assert!(view.turn_running);
        assert_eq!(controller.spawn_count(), 0);
        let types = command_types(&script);
        assert!(types.contains(&"snapshot".to_string()));
        assert!(!types.iter().any(|item| item.contains("create")));
    }

    #[test]
    fn running_send_is_steer_and_idle_send_is_submit() {
        let running = script_for("running");
        let running_controller = controller(&running, "/tmp/project-a");
        running_controller
            .attach(&session("/tmp/project-a"))
            .unwrap();
        running_controller
            .send(&session("/tmp/project-a"), "use the other module", "msg-1")
            .unwrap();
        assert!(command_types(&running).contains(&"steer_current_turn".to_string()));

        let idle = script_for("idle");
        let idle_controller = controller(&idle, "/tmp/project-b");
        idle_controller.attach(&session("/tmp/project-b")).unwrap();
        idle_controller
            .send(&session("/tmp/project-b"), "next task", "")
            .unwrap();
        assert!(command_types(&idle).contains(&"submit_message".to_string()));
        assert!(!command_types(&idle).contains(&"steer_current_turn".to_string()));
    }

    #[test]
    fn a_later_send_uses_the_sequence_after_the_log_advanced() {
        let sequence = AtomicI64::new(15);
        let script = Script::spawn(move |request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => Reply::Json(json!({
                "type": "snapshot",
                "body": {
                    "id": "sess-1",
                    "status": "idle",
                    "messages": [],
                    "last_sequence": sequence.load(Ordering::Relaxed)
                }
            })),
            Some("subscribe") => Reply::Subscribe(vec![]),
            Some("deliver") => {
                let expected = request
                    .pointer("/body/body/expected_version")
                    .and_then(Value::as_i64);
                let current = sequence.load(Ordering::Relaxed);
                if expected != Some(current) {
                    Reply::Json(json!({
                        "type": "error",
                        "body": {"message": format!("version conflict: expected {expected:?}, log is {current}")}
                    }))
                } else {
                    sequence.fetch_add(15, Ordering::Relaxed);
                    Reply::Json(json!({"type": "ack"}))
                }
            }
            _ => Reply::Json(json!({"type": "error", "body": {"message": "unexpected"}})),
        });
        let controller = controller(&script, "/tmp/project-a");
        controller.attach(&session("/tmp/project-a")).unwrap();
        controller
            .send(&session("/tmp/project-a"), "first", "msg-1")
            .unwrap();
        controller
            .send(&session("/tmp/project-a"), "second", "msg-2")
            .unwrap();
        let versions: Vec<i64> = script
            .requests()
            .iter()
            .filter(|request| request["type"] == "deliver")
            .filter_map(|request| {
                request
                    .pointer("/body/body/expected_version")
                    .and_then(Value::as_i64)
            })
            .collect();
        assert_eq!(versions, vec![15, 30]);
    }

    #[test]
    fn an_idle_snapshot_clears_a_running_flag_the_event_stream_left_behind() {
        let script = Script::spawn(|request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => Reply::Json(json!({
                "type": "snapshot",
                "body": {
                    "id": "sess-1",
                    "status": "completed",
                    "messages": [],
                    "active_tools": [],
                    "last_sequence": 40
                }
            })),
            Some("subscribe") => Reply::Subscribe(vec![json!({
                "type": "tool_call_started",
                "id": "call-1",
                "name": "run_command",
                "arguments": "{}"
            })]),
            _ => Reply::Json(json!({"type": "error", "body": {"message": "no"}})),
        });
        let controller = controller(&script, "/tmp/project-a");
        let target = session("/tmp/project-a");
        controller.attach(&target).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        while controller
            .view(&target)
            .is_some_and(|view| !view.turn_running)
        {
            if std::time::Instant::now() > deadline {
                panic!("tool event did not mark the turn running");
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        let view = controller.reconcile_view(&target).unwrap();
        assert!(!view.turn_running);
        assert_eq!(view.native_status, "completed");
        assert_eq!(view.last_sequence, 40);
    }

    #[test]
    fn outcome_unknown_is_not_sent_again() {
        let script = Script::spawn(|request| {
            if request["type"] == "deliver" {
                Reply::Json(json!({
                    "type": "error",
                    "body": {"message": "lost", "outcome_unknown": true}
                }))
            } else if request["type"] == "subscribe" {
                Reply::Subscribe(vec![])
            } else if request["type"] == "snapshot" {
                Reply::Json(snapshot("sess-1", "running"))
            } else {
                Reply::Json(info())
            }
        });
        let controller = controller(&script, "/tmp/project-a");
        controller.attach(&session("/tmp/project-a")).unwrap();
        let err = controller
            .send(&session("/tmp/project-a"), "again", "msg-1")
            .unwrap_err();
        assert!(matches!(err, ControlError::OutcomeUnknown { .. }));
        assert_eq!(
            command_types(&script)
                .iter()
                .filter(|item| *item == "steer_current_turn")
                .count(),
            1
        );
    }

    #[test]
    fn approval_reject_does_not_apply_twice_or_cross_sessions() {
        let script = Script::spawn(|request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => Reply::Json(json!({
                "type": "snapshot",
                "body": {
                    "id": "sess-1",
                    "status": "running",
                    "messages": [],
                    "pending_interactions": [{
                        "type": "approval",
                        "request": {"id": "a1", "tool": "run_command", "summary": "list", "command": "ls", "risks": [], "requires_human_consent": true}
                    }]
                }
            })),
            Some("subscribe") => Reply::Subscribe(vec![]),
            Some("deliver") => Reply::Json(json!({"type": "ack"})),
            _ => Reply::Json(json!({"type": "error", "body": {"message": "no"}})),
        });
        let controller = controller(&script, "/tmp/project-a");
        controller.attach(&session("/tmp/project-a")).unwrap();
        let rejected = controller
            .approval(
                &session("/tmp/project-a"),
                "other",
                ApprovalDecision::Deny,
                false,
            )
            .unwrap_err();
        assert!(matches!(rejected, ControlError::Rejected { .. }));
        controller
            .approval(
                &session("/tmp/project-a"),
                "a1",
                ApprovalDecision::Deny,
                false,
            )
            .unwrap();
        let decisions: Vec<_> = script
            .requests()
            .iter()
            .filter(|request| {
                request
                    .pointer("/body/body/command/type")
                    .and_then(Value::as_str)
                    == Some("approval_decision")
            })
            .cloned()
            .collect();
        assert_eq!(decisions.len(), 1);
        assert_eq!(
            decisions[0]
                .pointer("/body/body/command/decision")
                .and_then(Value::as_str),
            Some("deny")
        );
    }

    #[test]
    fn clarification_answer_is_forwarded_once() {
        let script = Script::spawn(|request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => Reply::Json(json!({
                "type": "snapshot",
                "body": {
                    "id": "sess-1",
                    "status": "running",
                    "messages": [],
                    "pending_interactions": [{
                        "type": "clarification",
                        "request": {"id": "c1", "question": "which file?", "options": ["a.rs", "b.rs"]}
                    }]
                }
            })),
            Some("subscribe") => Reply::Subscribe(vec![]),
            Some("deliver") => Reply::Json(json!({"type": "ack"})),
            _ => Reply::Json(json!({"type": "error", "body": {"message": "no"}})),
        });
        let controller = controller(&script, "/tmp/project-a");
        controller.attach(&session("/tmp/project-a")).unwrap();
        controller
            .clarify(&session("/tmp/project-a"), "c1", &["a.rs".into()])
            .unwrap();
        let requests = script.requests();
        let answers: Vec<_> = requests
            .iter()
            .filter(|request| {
                request
                    .pointer("/body/body/command/type")
                    .and_then(Value::as_str)
                    == Some("answer_clarification")
            })
            .collect();
        assert_eq!(answers.len(), 1);
        assert_eq!(
            answers[0]
                .pointer("/body/body/command/answer")
                .and_then(Value::as_str),
            Some("a.rs")
        );
    }

    #[test]
    fn shutdown_closes_subscriptions_without_cancelling() {
        let script = script_for("running");
        let controller = controller(&script, "/tmp/project-a");
        controller.attach(&session("/tmp/project-a")).unwrap();
        let report = controller.shutdown();
        assert_eq!(report.closed_subscriptions, 1);
        assert_eq!(report.cancelled_turns, 0);
        assert!(!command_types(&script)
            .iter()
            .any(|item| item.contains("cancel")));
    }

    #[test]
    fn two_clients_see_one_execution() {
        let seen = Arc::new(AtomicUsize::new(0));
        let seen_handler = Arc::clone(&seen);
        let script = Script::spawn(move |request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => Reply::Json(snapshot("sess-1", "running")),
            Some("subscribe") => Reply::Subscribe(vec![
                json!({"type": "assistant_text_delta", "message_id": "m", "delta": "same-output"}),
            ]),
            Some("deliver") => {
                seen_handler.fetch_add(1, Ordering::Relaxed);
                Reply::Json(json!({"type": "ack"}))
            }
            _ => Reply::Json(json!({"type": "error", "body": {"message": "no"}})),
        });
        let first = controller(&script, "/tmp/project-a");
        let second = controller(&script, "/tmp/project-a");
        first.attach(&session("/tmp/project-a")).unwrap();
        second.attach(&session("/tmp/project-a")).unwrap();
        first
            .send(&session("/tmp/project-a"), "continue", "msg")
            .unwrap();
        std::thread::sleep(Duration::from_millis(200));
        let left = first.view(&session("/tmp/project-a")).unwrap();
        let right = second.view(&session("/tmp/project-a")).unwrap();
        assert!(left
            .messages
            .iter()
            .any(|message| message.text.contains("same-output")));
        assert!(right
            .messages
            .iter()
            .any(|message| message.text.contains("same-output")));
        assert_eq!(seen.load(Ordering::Relaxed), 1);
    }

    #[test]
    fn offline_attach_does_not_launch() {
        let launches = Arc::new(AtomicUsize::new(0));
        let counted = Arc::clone(&launches);
        let controller = Controller::new(
            PathBuf::from("/tmp/muxlayer-p2-empty-home"),
            Arc::new(move |_| {
                counted.fetch_add(1, Ordering::Relaxed);
                Ok(())
            }),
        );
        let err = controller
            .attach(&session("/tmp/missing-project"))
            .unwrap_err();
        assert!(matches!(err, ControlError::RuntimeOffline { .. }));
        assert_eq!(launches.load(Ordering::Relaxed), 0);
    }

    #[test]
    fn claude_and_codex_are_rejected() {
        let controller = Controller::new(PathBuf::from("/tmp"), Arc::new(|_| Ok(())));
        let mut foreign = session("/tmp/project-a");
        foreign.agent = "codex".into();
        assert!(matches!(
            controller.attach(&foreign).unwrap_err(),
            ControlError::NotCodeleveler
        ));
    }

    #[test]
    fn reused_message_id_with_different_content_is_rejected() {
        let script = script_for("idle");
        let controller = controller(&script, "/tmp/project-a");
        let target = session("/tmp/project-a");
        controller.attach(&target).unwrap();
        controller.send(&target, "first", "msg-stable").unwrap();
        let err = controller
            .send(&target, "changed", "msg-stable")
            .unwrap_err();
        assert!(matches!(err, ControlError::Conflict { .. }));
        let deliveries = script
            .requests()
            .iter()
            .filter(|request| request["type"] == "deliver")
            .count();
        assert_eq!(deliveries, 1, "conflicting replay must not send again");
    }

    #[test]
    fn outcome_unknown_reconciles_from_snapshot_without_resent_send() {
        let snapshots = Arc::new(AtomicUsize::new(0));
        let snapshots_in_handler = Arc::clone(&snapshots);
        let script = Script::spawn(move |request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => {
                let count = snapshots_in_handler.fetch_add(1, Ordering::SeqCst) + 1;
                Reply::Json(json!({
                    "type": "snapshot",
                    "body": {
                        "id": "sess-1",
                        "status": "running",
                        "last_sequence": count,
                        "messages": if count >= 3 {
                            vec![json!({
                                "id": "msg-1",
                                "role": "user",
                                "text": "retry me",
                                "kind": "delivered_input"
                            })]
                        } else { vec![] }
                    }
                }))
            }
            Some("subscribe") => Reply::Subscribe(vec![]),
            Some("deliver") => Reply::Json(json!({
                "type": "error",
                "body": {"message": "lost", "outcome_unknown": true}
            })),
            _ => Reply::Json(json!({"type": "error", "body": {"message": "no"}})),
        });
        let controller = controller(&script, "/tmp/project-a");
        let target = session("/tmp/project-a");
        controller.attach(&target).unwrap();
        let first = controller.send(&target, "retry me", "msg-1").unwrap_err();
        assert!(matches!(first, ControlError::OutcomeUnknown { .. }));
        let reconciled = controller.send(&target, "retry me", "msg-1").unwrap();
        assert_eq!(reconciled.outcome, "reconciled");
        assert_eq!(
            script
                .requests()
                .iter()
                .filter(|request| request["type"] == "deliver")
                .count(),
            1,
            "unknown outcome must be reconciled, never sent twice"
        );
    }

    #[test]
    fn outcome_unknown_without_snapshot_evidence_stays_unknown() {
        let script = Script::spawn(|request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => Reply::Json(snapshot("sess-1", "idle")),
            Some("subscribe") => Reply::Subscribe(vec![]),
            Some("deliver") => Reply::Json(json!({
                "type": "error",
                "body": {"message": "lost", "outcome_unknown": true}
            })),
            _ => Reply::Json(json!({"type": "error", "body": {"message": "no"}})),
        });
        let controller = controller(&script, "/tmp/project-a");
        let target = session("/tmp/project-a");
        controller.attach(&target).unwrap();
        assert!(matches!(
            controller.send(&target, "once", "msg-a").unwrap_err(),
            ControlError::OutcomeUnknown { .. }
        ));
        assert!(matches!(
            controller.send(&target, "once", "msg-a").unwrap_err(),
            ControlError::OutcomeUnknown { .. }
        ));
        assert_eq!(
            command_types(&script)
                .iter()
                .filter(|kind| *kind == "submit_message")
                .count(),
            1
        );
    }

    #[test]
    fn approval_outcome_unknown_reconciles_when_pending_card_is_gone() {
        let resolved = Arc::new(AtomicBool::new(false));
        let resolved_flag = Arc::clone(&resolved);
        let script = Script::spawn(move |request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => {
                let pending = if resolved_flag.load(Ordering::SeqCst) {
                    json!([])
                } else {
                    json!([{
                        "type": "approval",
                        "request": {"id": "a1", "tool": "run_command", "summary": "list", "command": "ls", "risks": [], "requires_human_consent": true}
                    }])
                };
                Reply::Json(json!({
                    "type": "snapshot",
                    "body": {
                        "id": "sess-1",
                        "status": "running",
                        "messages": [],
                        "pending_interactions": pending
                    }
                }))
            }
            Some("subscribe") => Reply::Subscribe(vec![]),
            Some("deliver") => {
                resolved_flag.store(true, Ordering::SeqCst);
                Reply::Json(json!({
                    "type": "error",
                    "body": {"message": "lost", "outcome_unknown": true}
                }))
            }
            _ => Reply::Json(json!({"type": "error", "body": {"message": "no"}})),
        });
        let controller = controller(&script, "/tmp/project-a");
        let target = session("/tmp/project-a");
        controller.attach(&target).unwrap();
        assert!(matches!(
            controller
                .approval(&target, "a1", ApprovalDecision::Deny, false)
                .unwrap_err(),
            ControlError::OutcomeUnknown { .. }
        ));
        let reconciled = controller
            .approval(&target, "a1", ApprovalDecision::Deny, false)
            .unwrap();
        assert_eq!(reconciled.outcome, "reconciled");
        assert_eq!(
            script
                .requests()
                .iter()
                .filter(|request| request["type"] == "deliver")
                .count(),
            1
        );
    }

    #[test]
    fn stale_snapshot_response_cannot_overwrite_new_generation() {
        let calls = Arc::new(AtomicUsize::new(0));
        let calls_handler = Arc::clone(&calls);
        // 旧快照的应答一直扣着，直到新一代装好才放行。不靠睡眠猜先后。
        let released = Arc::new(StopSignal::default());
        let release_handler = Arc::clone(&released);
        let script = Script::spawn(move |request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => {
                let call = calls_handler.fetch_add(1, Ordering::SeqCst) + 1;
                if call == 2 {
                    release_handler.wait(Duration::from_secs(1));
                    return Reply::Json(json!({
                        "type": "snapshot",
                        "body": {
                            "id": "sess-1",
                            "status": "running",
                            "messages": [],
                            "last_sequence": 99
                        }
                    }));
                }
                let status = if call >= 3 { "completed" } else { "running" };
                let seq = if call >= 3 { 2 } else { 1 };
                Reply::Json(json!({
                    "type": "snapshot",
                    "body": {"id": "sess-1", "status": status, "messages": [], "last_sequence": seq}
                }))
            }
            Some("subscribe") => Reply::Subscribe(vec![]),
            _ => Reply::Json(json!({"type": "error", "body": {"message": "no"}})),
        });
        let controller = controller(&script, "/tmp/project-a");
        let target = session("/tmp/project-a");
        controller.attach(&target).unwrap();
        let reconciler = controller.clone();
        let target_for_thread = target.clone();
        let handle = std::thread::spawn(move || reconciler.reconcile_view(&target_for_thread));
        // 必须等旧请求真的到了对端再重新接入，否则高负载下两次请求会对调。
        let deadline = Instant::now() + Duration::from_secs(10);
        while calls.load(Ordering::SeqCst) < 2 {
            assert!(
                Instant::now() < deadline,
                "old snapshot was never requested"
            );
            std::thread::sleep(Duration::from_millis(2));
        }
        // Reattach creates generation 2 while the old snapshot is still in flight.
        controller.attach(&target).unwrap();
        released.stop();
        let view = handle.join().unwrap().unwrap();
        assert_eq!(view.native_status, "completed");
        assert_eq!(view.last_sequence, 2);
        assert!(!view.turn_running);
    }

    #[test]
    fn find_live_does_not_cross_namespaces_or_projects() {
        let live = Live {
            socket: PathBuf::from("/tmp/a.sock"),
            project: "/tmp/project-a".into(),
            generation: 1,
            stop: Arc::new(StopSignal::default()),
            accepting_work: true,
            runtime_capabilities: Vec::new(),
            snapshot_ticket: 0,
            projection: Projection::default(),
        };
        let mut sessions = HashMap::new();
        sessions.insert("codeleveler\u{0}sess-1\u{0}ns-a".to_string(), live);
        let wrong = SessionRef {
            agent: AGENT.into(),
            native_session_id: "sess-1".into(),
            namespace: "ns-b".into(),
            project: "/tmp/project-a".into(),
            generation: None,
        };
        assert!(find_live(&sessions, &wrong).is_none());
        let exact = session("/tmp/project-a");
        let mut exact_sessions = HashMap::new();
        exact_sessions.insert(
            session_key(&exact),
            Live {
                socket: PathBuf::from("/tmp/a.sock"),
                project: "/tmp/project-a".into(),
                generation: 1,
                stop: Arc::new(StopSignal::default()),
                accepting_work: true,
                runtime_capabilities: Vec::new(),
                snapshot_ticket: 0,
                projection: Projection::default(),
            },
        );
        assert!(find_live(&exact_sessions, &exact).is_some());
    }

    #[test]
    fn incompatible_protocol_major_is_reported_unsupported() {
        let err = map_wire(WireError::IncompatibleMajor { got: 9, ours: 1 }, "");
        assert!(matches!(err, ControlError::Unsupported { .. }));
        assert!(err.to_string().contains("incompatible"));
    }

    #[test]
    fn ensure_runtime_uses_an_answering_socket_without_spawning() {
        let script = script_for("idle");
        let controller = controller(&script, "/tmp/project-a");
        let socket = controller
            .ensure_runtime(Some(Path::new("/tmp/project-a")))
            .unwrap();
        assert_eq!(socket, script.path());
        assert_eq!(controller.spawn_count(), 0);
    }

    // ── 连接、台账与能力 ──────────────────────────────────────────

    fn fast_policy() -> ReconnectPolicy {
        ReconnectPolicy {
            initial: Duration::from_millis(5),
            max_delay: Duration::from_millis(20),
            max_attempts: 4,
            stable_after: Duration::from_secs(30),
        }
    }

    fn wait_for(
        controller: &Controller,
        target: &SessionRef,
        what: &str,
        ready: impl Fn(&LiveSessionView) -> bool,
    ) -> LiveSessionView {
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            let view = controller.view(target).unwrap();
            if ready(&view) {
                return view;
            }
            assert!(Instant::now() < deadline, "{what}: {}", view.connection);
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn count(script: &Script, kind: &str) -> usize {
        command_types(script)
            .iter()
            .filter(|item| *item == kind)
            .count()
    }

    /// 可以随时断开、恢复的假 Runtime。`down` 时不接订阅，现有订阅也立刻断开。
    fn switchable_script(down: Arc<AtomicBool>, sequence: Arc<AtomicI64>) -> Script {
        Script::spawn(move |request| {
            if down.load(Ordering::SeqCst) {
                return Reply::Close;
            }
            match request["type"].as_str() {
                Some("runtime_info") => Reply::Json(info()),
                Some("snapshot") => Reply::Json(json!({
                    "type": "snapshot",
                    "body": {
                        "id": "sess-1",
                        "status": "idle",
                        "messages": [],
                        "last_sequence": sequence.load(Ordering::SeqCst)
                    }
                })),
                Some("subscribe") => {
                    let down = Arc::clone(&down);
                    Reply::SubscribeUntil(Box::new(move || down.load(Ordering::SeqCst)))
                }
                _ => Reply::Json(json!({"type": "ack"})),
            }
        })
    }

    #[test]
    fn a_dropped_stream_reconnects_and_takes_a_fresh_snapshot() {
        let down = Arc::new(AtomicBool::new(false));
        let sequence = Arc::new(AtomicI64::new(3));
        let script = switchable_script(Arc::clone(&down), Arc::clone(&sequence));
        let controller =
            controller(&script, "/tmp/project-a").with_reconnect_policy(ReconnectPolicy {
                max_attempts: 1000,
                ..fast_policy()
            });
        let target = session("/tmp/project-a");
        controller.attach(&target).unwrap();
        down.store(true, Ordering::SeqCst);
        let view = wait_for(&controller, &target, "never noticed the drop", |view| {
            view.connection == "reconnecting" && view.reconnect_attempt >= 2
        });
        assert!(!view.runtime_online);
        assert!(!view.capabilities.muxlayer_submit);
        sequence.store(8, Ordering::SeqCst);
        down.store(false, Ordering::SeqCst);
        let view = wait_for(&controller, &target, "never reconnected", |view| {
            view.runtime_online
        });
        assert_eq!(view.last_sequence, 8);
        assert_eq!(view.reconnect_attempt, 0);
        assert_eq!(view.connection_error, "");
        assert!(view.missed_deltas);
        assert_eq!(count(&script, "open_session"), 0);
        assert_eq!(count(&script, "resume_task"), 0);
    }

    #[test]
    fn reconnecting_stops_at_the_limit_and_can_be_restarted_by_hand() {
        let down = Arc::new(AtomicBool::new(false));
        let script = switchable_script(Arc::clone(&down), Arc::new(AtomicI64::new(3)));
        let controller = controller(&script, "/tmp/project-a").with_reconnect_policy(fast_policy());
        let target = session("/tmp/project-a");
        let first = controller.attach(&target).unwrap();
        down.store(true, Ordering::SeqCst);
        let view = wait_for(&controller, &target, "never gave up", |view| {
            view.connection == "offline"
        });
        assert!(view.capabilities.muxlayer_reconnect);
        assert!(!view.capabilities.muxlayer_attach);
        assert!(!view.capabilities.muxlayer_submit);
        assert!(!view.capabilities.muxlayer_resume);
        assert!(!view.capabilities.muxlayer_interrupt);
        assert_eq!(view.connection_error, "runtime_offline");
        let attempts = count(&script, "subscribe");
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(count(&script, "subscribe"), attempts, "kept retrying");
        assert!(matches!(
            controller.reconnect(&target).unwrap_err(),
            ControlError::RuntimeOffline { .. }
        ));
        assert!(matches!(
            controller.send(&target, "hello", "m-1").unwrap_err(),
            ControlError::RuntimeOffline { .. }
        ));

        down.store(false, Ordering::SeqCst);
        let view = controller.reconnect(&target).unwrap();
        assert!(view.runtime_online);
        assert!(view.generation > first.generation);
        assert_eq!(controller.spawn_count(), 0, "reconnect must not launch");
        assert!(!command_types(&script).iter().any(|kind| [
            "open_session",
            "resume_task",
            "submit_message"
        ]
        .contains(&kind.as_str())));
    }

    #[test]
    fn a_waiting_reconnect_can_be_cancelled() {
        let down = Arc::new(AtomicBool::new(false));
        let script = switchable_script(Arc::clone(&down), Arc::new(AtomicI64::new(3)));
        let controller =
            controller(&script, "/tmp/project-a").with_reconnect_policy(ReconnectPolicy {
                initial: Duration::from_secs(60),
                max_delay: Duration::from_secs(60),
                ..fast_policy()
            });
        let target = session("/tmp/project-a");
        controller.attach(&target).unwrap();
        down.store(true, Ordering::SeqCst);
        wait_for(&controller, &target, "never waited", |view| {
            view.connection == "reconnecting" && view.reconnect_attempt == 2
        });
        let view = controller.cancel_reconnect(&target).unwrap();
        assert_eq!(view.connection, "offline");
        assert_eq!(view.connection_error, "reconnect_cancelled");
        let attempts = count(&script, "subscribe");
        down.store(false, Ordering::SeqCst);
        std::thread::sleep(Duration::from_millis(100));
        assert_eq!(count(&script, "subscribe"), attempts);
        assert_eq!(controller.view(&target).unwrap().connection, "offline");
        assert!(controller.reconnect(&target).unwrap().runtime_online);
    }

    #[test]
    fn reconnect_delay_grows_to_the_cap() {
        let policy = ReconnectPolicy::default();
        let delays: Vec<u64> = (1..=8)
            .map(|attempt| policy.delay(attempt).as_millis() as u64)
            .collect();
        assert_eq!(delays, vec![0, 500, 1000, 2000, 4000, 8000, 15000, 15000]);
    }

    /// 一个问题清单：两题，第二题没有标题。
    fn two_question_script() -> Script {
        Script::spawn(|request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => Reply::Json(json!({
                "type": "snapshot",
                "body": {
                    "id": "sess-1",
                    "status": "running",
                    "messages": [],
                    "pending_interactions": [{
                        "type": "clarification",
                        "request": {"id": "c1", "question": "", "questions": [
                            {"header": "Module", "question": "which module?", "options": ["a", "b"]},
                            {"question": "keep tests?", "options": ["yes", "no"]}
                        ]}
                    }]
                }
            })),
            Some("subscribe") => Reply::Subscribe(vec![]),
            _ => Reply::Json(json!({"type": "ack"})),
        })
    }

    #[test]
    fn every_clarification_question_needs_its_own_answer() {
        let script = two_question_script();
        let controller = controller(&script, "/tmp/project-a");
        let target = session("/tmp/project-a");
        controller.attach(&target).unwrap();
        for answers in [vec!["a".to_string()], vec!["a".to_string(), " ".into()]] {
            match controller.clarify(&target, "c1", &answers).unwrap_err() {
                ControlError::AnswerMissing { questions } => assert_eq!(questions, vec![1]),
                other => panic!("unexpected {other}"),
            }
        }
        assert!(matches!(
            controller.clarify(&target, "c1", &[]).unwrap_err(),
            ControlError::AnswerMissing { questions } if questions == vec![0, 1]
        ));
        assert!(matches!(
            controller
                .clarify(&target, "c1", &["a".into(), "yes".into(), "extra".into()])
                .unwrap_err(),
            ControlError::Rejected { .. }
        ));
        assert_eq!(count(&script, "answer_clarification"), 0);
        controller
            .clarify(&target, "c1", &["a".into(), "yes".into()])
            .unwrap();
        let answer = script
            .requests()
            .iter()
            .find_map(|request| {
                request
                    .pointer("/body/body/command/answer")
                    .and_then(Value::as_str)
                    .map(str::to_string)
            })
            .unwrap();
        assert_eq!(answer, "Module: a\nkeep tests?: yes");
        assert!(!answer.contains("(none)"));
    }

    /// 命令写出去之后对端直接断开。
    fn closing_on_deliver() -> Script {
        Script::spawn(|request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => Reply::Json(snapshot("sess-1", "idle")),
            Some("subscribe") => Reply::Subscribe(vec![]),
            _ => Reply::Close,
        })
    }

    #[test]
    fn a_connection_lost_after_sending_is_unknown_not_failed() {
        let script = closing_on_deliver();
        let controller = controller(&script, "/tmp/project-a");
        let target = session("/tmp/project-a");
        controller.attach(&target).unwrap();
        for _ in 0..3 {
            assert!(matches!(
                controller.send(&target, "once", "m-1").unwrap_err(),
                ControlError::OutcomeUnknown { .. }
            ));
        }
        assert_eq!(count(&script, "submit_message"), 1);
        let view = controller.view(&target).unwrap();
        assert_eq!(view.unresolved_operations.len(), 1);
        assert_eq!(view.unresolved_operations[0].state, OperationState::Unknown);
        let attention = controller.attention();
        assert_eq!(attention.len(), 1);
        assert_eq!(attention[0].reasons, vec![AttentionReason::OutcomeUnknown]);
        controller.acknowledge_operation(&target, "m-1").unwrap();
        assert!(controller.attention().is_empty());
        assert!(matches!(
            controller.send(&target, "once", "m-1").unwrap_err(),
            ControlError::OutcomeUnknown { .. }
        ));
        assert_eq!(count(&script, "submit_message"), 1);
    }

    fn database(dir: &Path) -> DbPool {
        crate::storage::db::init_database(&dir.to_path_buf()).unwrap()
    }

    #[test]
    fn commands_without_a_result_become_unknown_after_a_restart_and_are_never_resent() {
        let dir = tempfile::tempdir().unwrap();
        let script = script_for("idle");
        let target = session("/tmp/project-a");
        let secret = "deploy with token hunter2";
        {
            let before = controller(&script, "/tmp/project-a");
            before.use_ledger(database(dir.path())).unwrap();
            before.attach(&target).unwrap();
            before.send(&target, "finished", "m-done").unwrap();
            // 应用在发出之后、收到结果之前退出。
            let fingerprint = operation_fingerprint(&["send", "sess-1", &target.namespace, secret]);
            assert!(before
                .ledger()
                .begin(&OperationRecord {
                    scope: target.scope(),
                    operation_id: "m-lost".into(),
                    kind: OperationKind::Send,
                    generation: 7,
                    fingerprint,
                    target: content_fingerprint(secret),
                    pre_sequence: Some(3),
                    pre_user_count: 0,
                    state: OperationState::Submitted,
                    error_code: None,
                    result_session_id: None,
                    acknowledged: false,
                    submitted_at: leveler_ledger::now(),
                    updated_at: leveler_ledger::now(),
                })
                .unwrap());
            before.shutdown();
        }
        let delivered = count(&script, "submit_message");
        let after = controller(&script, "/tmp/project-a");
        after.use_ledger(database(dir.path())).unwrap();
        let operations = after.operations(&target, 10).unwrap();
        assert_eq!(operations[0].operation_id, "m-lost");
        assert_eq!(operations[0].state, OperationState::Unknown);
        assert_eq!(operations[1].state, OperationState::Confirmed);
        assert!(matches!(
            after.send(&target, secret, "m-lost").unwrap_err(),
            ControlError::OutcomeUnknown { .. }
        ));
        let repeated = after.send(&target, "finished", "m-done").unwrap();
        assert_eq!(repeated.outcome, "accepted");
        assert_eq!(count(&script, "submit_message"), delivered);
        // 旧连接的代次不会在重启后被重新用上。
        assert!(repeated.view.generation > 7);
        for entry in std::fs::read_dir(dir.path()).unwrap().flatten() {
            let bytes = std::fs::read(entry.path()).unwrap_or_default();
            assert!(
                !bytes.windows(7).any(|window| window == b"hunter2"),
                "plaintext reached {:?}",
                entry.path()
            );
        }
    }

    #[test]
    fn a_rejected_operation_returns_its_original_failure() {
        let script = Script::spawn(|request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => Reply::Json(snapshot("sess-1", "idle")),
            Some("subscribe") => Reply::Subscribe(vec![]),
            _ => Reply::Json(json!({"type": "error", "body": {"message": "version conflict"}})),
        });
        let controller = controller(&script, "/tmp/project-a");
        let target = session("/tmp/project-a");
        controller.attach(&target).unwrap();
        assert!(matches!(
            controller.send(&target, "hello", "m-1").unwrap_err(),
            ControlError::Conflict { .. }
        ));
        match controller.send(&target, "hello", "m-1").unwrap_err() {
            ControlError::AlreadyFailed { code, .. } => assert_eq!(code, "LEVELER_CONFLICT"),
            other => panic!("unexpected {other}"),
        }
        assert_eq!(count(&script, "submit_message"), 1);
    }

    #[test]
    fn a_command_from_a_replaced_connection_is_rejected() {
        let script = script_for("running");
        let controller = controller(&script, "/tmp/project-a");
        let target = session("/tmp/project-a");
        let first = controller.attach(&target).unwrap();
        let second = controller.attach(&target).unwrap();
        let stale = SessionRef {
            generation: Some(first.generation),
            ..target.clone()
        };
        assert!(matches!(
            controller.interrupt(&stale).unwrap_err(),
            ControlError::StaleGeneration { .. }
        ));
        assert!(matches!(
            controller.send(&stale, "late", "m-1").unwrap_err(),
            ControlError::StaleGeneration { .. }
        ));
        assert_eq!(count(&script, "cancel_current_turn"), 0);
        assert_eq!(count(&script, "steer_current_turn"), 0);
        let current = SessionRef {
            generation: Some(second.generation),
            ..target
        };
        controller.interrupt(&current).unwrap();
        assert_eq!(count(&script, "cancel_current_turn"), 1);
    }

    #[test]
    fn a_lasting_grant_needs_explicit_confirmation() {
        let script = Script::spawn(|request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => Reply::Json(json!({
                "type": "snapshot",
                "body": {
                    "id": "sess-1",
                    "status": "running",
                    "messages": [],
                    "pending_interactions": [{
                        "type": "approval",
                        "request": {"id": "a1", "tool": "run_command", "always_persists": true}
                    }]
                }
            })),
            Some("subscribe") => Reply::Subscribe(vec![]),
            _ => Reply::Json(json!({"type": "ack"})),
        });
        let controller = controller(&script, "/tmp/project-a");
        let target = session("/tmp/project-a");
        let view = controller.attach(&target).unwrap();
        let choices = view.approval.unwrap().choices;
        let lasting: Vec<_> = choices
            .iter()
            .filter(|choice| choice.requires_confirmation)
            .map(|choice| choice.decision)
            .collect();
        assert_eq!(lasting, vec![ApprovalDecision::ApproveAlways]);
        assert!(matches!(
            controller
                .approval(&target, "a1", ApprovalDecision::ApproveAlways, false)
                .unwrap_err(),
            ControlError::ConfirmationRequired { .. }
        ));
        assert_eq!(count(&script, "approval_decision"), 0);
        controller
            .approval(&target, "a1", ApprovalDecision::ApproveAlways, true)
            .unwrap();
        assert_eq!(count(&script, "approval_decision"), 1);
    }

    #[test]
    fn a_draining_runtime_is_not_offered_new_work() {
        let script = Script::spawn(|request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(json!({
                "type": "runtime_info",
                "body": {"runtime_id": "rt-1", "pid": 9, "health": {"accepting_work": false}}
            })),
            Some("snapshot") => Reply::Json(snapshot("sess-1", "idle")),
            Some("subscribe") => Reply::Subscribe(vec![]),
            _ => Reply::Json(json!({"type": "ack"})),
        });
        let controller = controller(&script, "/tmp/project-a");
        let target = session("/tmp/project-a");
        let view = controller.attach(&target).unwrap();
        assert!(view.runtime_online);
        assert!(!view.capabilities.muxlayer_submit);
        assert!(!view.capabilities.muxlayer_resume);
        assert!(matches!(
            controller.send(&target, "hello", "m-1").unwrap_err(),
            ControlError::NotAccepting
        ));
        assert_eq!(count(&script, "submit_message"), 0);
    }

    #[test]
    fn continuing_a_task_neither_opens_the_session_nor_runs_twice() {
        let script = script_for("idle");
        let controller = controller(&script, "/tmp/project-a");
        let target = session("/tmp/project-a");
        controller.attach(&target).unwrap();
        controller.resume_task(&target, "", "r-1").unwrap();
        controller.resume_task(&target, "", "r-1").unwrap();
        assert_eq!(count(&script, "resume_task"), 1);
        assert_eq!(count(&script, "open_session"), 0);
        assert_eq!(controller.spawn_count(), 0);
        controller.open_session(&target).unwrap();
        assert_eq!(count(&script, "open_session"), 1);
        assert_eq!(count(&script, "resume_task"), 1);
    }

    #[test]
    fn an_unresolved_continue_blocks_a_second_one_until_acknowledged() {
        let script = closing_on_deliver();
        let controller = controller(&script, "/tmp/project-a");
        let target = session("/tmp/project-a");
        controller.attach(&target).unwrap();
        let first = match controller.resume_task(&target, "", "").unwrap_err() {
            ControlError::OutcomeUnknown { command_id } => command_id,
            other => panic!("unexpected {other}"),
        };
        match controller.resume_task(&target, "", "").unwrap_err() {
            ControlError::OutcomeUnknown { command_id } => assert_eq!(command_id, first),
            other => panic!("unexpected {other}"),
        }
        assert_eq!(count(&script, "resume_task"), 1);
        controller.acknowledge_operation(&target, &first).unwrap();
        let _ = controller.resume_task(&target, "", "");
        assert_eq!(count(&script, "resume_task"), 2);
    }

    #[test]
    fn creating_twice_with_one_id_makes_one_session_and_one_message() {
        let workspace = tempfile::tempdir().unwrap();
        let script = Script::spawn(|request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => Reply::Json(snapshot("sess-new", "idle")),
            Some("subscribe") => Reply::Subscribe(vec![]),
            Some("create_session_identified") => Reply::Json(json!({
                "type": "session_bootstrap",
                "body": {"session": {"id": "sess-new", "status": "idle", "messages": []}}
            })),
            _ => Reply::Json(json!({"type": "ack"})),
        });
        let canonical = std::fs::canonicalize(workspace.path()).unwrap();
        let controller = controller(&script, &canonical.display().to_string());
        for _ in 0..2 {
            let view = controller
                .create(workspace.path(), "fix the bug", "chat", "req-1")
                .unwrap();
            assert_eq!(view.native_session_id, "sess-new");
        }
        assert_eq!(count(&script, "create_session_identified"), 1);
        assert_eq!(count(&script, "submit_message"), 1);
    }

    #[test]
    fn a_late_snapshot_does_not_roll_back_a_newer_one_in_the_same_connection() {
        let script = script_for("idle");
        let controller = controller(&script, "/tmp/project-a");
        let target = session("/tmp/project-a");
        let view = controller.attach(&target).unwrap();
        let key = session_key(&target);
        let older = controller.next_ticket();
        let newer = controller.next_ticket();
        let fetched = |ticket, status: &str, sequence: i64| FetchedSnapshot {
            ticket,
            body: json!({"id": "sess-1", "status": status, "last_sequence": sequence}),
        };
        let generation = u64::from(view.generation);
        controller.apply_header(&key, generation, &fetched(newer, "completed", 9));
        controller.apply_header(&key, generation, &fetched(older, "running", 4));
        let view = controller.view(&target).unwrap();
        assert_eq!(view.native_status, "completed");
        assert_eq!(view.last_sequence, 9);
    }
}
