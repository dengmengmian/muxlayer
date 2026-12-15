//! CodeLeveler 的 Session Controller。
//!
//! Runtime 仍是唯一执行者。这里只连接、订阅和转发命令。
//! 关闭桌面只停掉本客户端的订阅，不发送取消，也不结束 Runtime。

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use specta::Type;

use super::leveler_client::{self, is_conflict, is_outcome_unknown, is_session_missing};
use super::leveler_discover::{self, candidate_hashes, probe_one, CustomSocket, RuntimeProbe};
use super::leveler_projection::{
    LiveApproval, LiveBackgroundTask, LiveClarification, LiveMessage, LivePlanStep, Projection,
};
use super::leveler_wire::{deliver, response_kind, tagged, WireError};
use super::model::{SessionCapabilities, SessionListItem, SessionReadPage};

const TIMEOUT: Duration = Duration::from_secs(2);
const AGENT: &str = "codeleveler";

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct SessionRef {
    pub agent: String,
    pub native_session_id: String,
    pub namespace: String,
    pub project: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct LiveSessionView {
    pub agent: String,
    pub native_session_id: String,
    pub namespace: String,
    pub project: String,
    pub socket: String,
    pub connection: String,
    pub runtime_online: bool,
    pub runtime_id: String,
    pub runtime_pid: u32,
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
}

#[derive(Debug, Clone, Serialize, Deserialize, Type)]
pub struct ControlOutcome {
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
    RuntimeOffline { socket: String },
    SessionMissing { session_id: String },
    OutcomeUnknown { command_id: String },
    Conflict { message: String },
    Rejected { message: String },
    Unsupported { message: String },
    Launch { message: String },
    Protocol { message: String },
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

struct Live {
    socket: PathBuf,
    project: String,
    attached: bool,
    generation: u64,
    stop: Arc<AtomicBool>,
    projection: Projection,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OperationState {
    InFlight,
    Accepted,
    Unknown,
}

#[derive(Debug, Clone)]
struct OperationRecord {
    command_id: String,
    fingerprint: String,
    state: OperationState,
    pre_sequence: Option<i64>,
    pre_user_count: usize,
    target: String,
}

struct Inner {
    home: PathBuf,
    probes: Vec<RuntimeProbe>,
    sessions: HashMap<String, Live>,
    operations: HashMap<String, OperationRecord>,
    launcher: Arc<dyn Fn(&LaunchRequest) -> Result<(), String> + Send + Sync>,
    spawn_count: u64,
}

#[derive(Clone)]
pub struct Controller {
    inner: Arc<Mutex<Inner>>,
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
                operations: HashMap::new(),
                launcher,
                spawn_count: 0,
            })),
        }
    }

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
        let info = self.runtime_info(&socket)?;
        let snapshot = self.snapshot(&socket, &session.native_session_id)?;
        if snapshot_id(&snapshot) != session.native_session_id {
            return Err(ControlError::SessionMissing {
                session_id: session.native_session_id.clone(),
            });
        }
        self.install(session, &socket, &info, &snapshot);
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
        let socket = self.ensure_runtime(Some(&workspace))?;
        let request_id = if request_id.is_empty() {
            new_id()
        } else {
            request_id.to_string()
        };
        let created = self.roundtrip(
            &socket,
            &tagged(
                "create_session_identified",
                Some(json!({
                    "request": {
                        "request_id": request_id,
                        "workspace": {"kind": "workspace", "path": workspace.display().to_string()},
                        "goal": instruction,
                        "model": null,
                        "mode": "assisted",
                        "approval_policy": "interactive",
                        "collaboration": collaboration,
                    },
                    "client_kind": "local_interactive"
                })),
            ),
            &request_id,
            None,
        )?;
        let snapshot =
            created
                .pointer("/body/session")
                .cloned()
                .ok_or_else(|| ControlError::Protocol {
                    message: "session bootstrap has no session".into(),
                })?;
        let session_id = snapshot_id(&snapshot);
        if session_id.is_empty() {
            return Err(ControlError::Protocol {
                message: "created session has no id".into(),
            });
        }
        let info = self.runtime_info(&socket)?;
        let session = SessionRef {
            agent: AGENT.into(),
            native_session_id: session_id,
            namespace: namespace_for(&self.lock().home, &workspace),
            project: workspace.display().to_string(),
        };
        self.install(&session, &socket, &info, &snapshot);
        if !instruction.trim().is_empty() {
            let command_id = new_id();
            self.roundtrip(
                &socket,
                &deliver(
                    &command_id,
                    &session.native_session_id,
                    None,
                    json!({
                        "type": "submit_message",
                        "session_id": session.native_session_id,
                        "content": instruction,
                        "attachments": []
                    }),
                ),
                &command_id,
                Some(&session.native_session_id),
            )?;
        }
        self.view_required(&session)
    }

    pub fn open_session(&self, session: &SessionRef) -> Result<LiveSessionView, ControlError> {
        self.require_codeleveler(session)?;
        let workspace = if session.project.is_empty() {
            None
        } else {
            Some(PathBuf::from(&session.project))
        };
        let socket = self.ensure_runtime(workspace.as_deref())?;
        let command_id = new_id();
        self.roundtrip(
            &socket,
            &deliver(
                &command_id,
                &session.native_session_id,
                None,
                json!({"type": "open_session", "session_id": session.native_session_id}),
            ),
            &command_id,
            Some(&session.native_session_id),
        )?;
        let info = self.runtime_info(&socket)?;
        let snapshot = self.snapshot(&socket, &session.native_session_id)?;
        if snapshot_id(&snapshot) != session.native_session_id {
            return Err(ControlError::SessionMissing {
                session_id: session.native_session_id.clone(),
            });
        }
        self.install(session, &socket, &info, &snapshot);
        self.view_required(session)
    }

    pub fn resume_task(
        &self,
        session: &SessionRef,
        content: &str,
    ) -> Result<ControlOutcome, ControlError> {
        let view = self.open_session(session)?;
        if view.turn_running {
            return Err(ControlError::Conflict {
                message: "a turn is already running".into(),
            });
        }
        let command_id = new_id();
        let socket = PathBuf::from(&view.socket);
        self.roundtrip(
            &socket,
            &deliver(
                &command_id,
                &session.native_session_id,
                view_sequence(&view),
                json!({
                    "type": "resume_task",
                    "session_id": session.native_session_id,
                    "content": content,
                }),
            ),
            &command_id,
            Some(&session.native_session_id),
        )?;
        Ok(ControlOutcome {
            outcome: "accepted".into(),
            command_id,
            message: String::new(),
            view: self.view_required(session)?,
        })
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
        let op_key = operation_key(session, &command_id);
        if let Some(record) = self.operation(&op_key) {
            if record.fingerprint != fingerprint {
                return Err(ControlError::Conflict {
                    message: "operation id was reused with different content".into(),
                });
            }
            return match record.state {
                OperationState::Accepted => Ok(ControlOutcome {
                    outcome: "accepted".into(),
                    command_id,
                    message: "operation was already accepted".into(),
                    view: self.view_required(session)?,
                }),
                OperationState::Unknown => {
                    // Outcome unknown: never send the command again. Query the
                    // authoritative snapshot and reconcile only when evidence proves it landed.
                    let (snapshot, _) = self.fetch_snapshot_fenced(session)?;
                    if send_applied_in_snapshot(
                        &snapshot,
                        &record.command_id,
                        &record.target,
                        record.pre_sequence,
                        record.pre_user_count,
                    ) {
                        self.update_operation_state(&op_key, OperationState::Accepted);
                        Ok(ControlOutcome {
                            outcome: "reconciled".into(),
                            command_id: record.command_id,
                            message: "operation was reconciled as accepted".into(),
                            view: self.view_required(session)?,
                        })
                    } else {
                        Err(ControlError::OutcomeUnknown {
                            command_id: record.command_id,
                        })
                    }
                }
                OperationState::InFlight => Err(ControlError::OutcomeUnknown { command_id }),
            };
        }
        let _view = if self.view(session).is_some() {
            self.view_required(session)?
        } else {
            self.attach(session)?
        };
        let (snapshot, view) = self.fetch_snapshot_fenced(session)?;
        let pre_sequence = view_sequence(&view);
        let pre_user_count = snapshot_user_count(&snapshot);
        let turn_running = view.turn_running;
        let command = if turn_running {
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
        self.insert_operation(
            op_key.clone(),
            OperationRecord {
                command_id: command_id.clone(),
                fingerprint: fingerprint.clone(),
                state: OperationState::InFlight,
                pre_sequence,
                pre_user_count,
                target: content.to_string(),
            },
        );
        let result = self.roundtrip(
            Path::new(&view.socket),
            &deliver(
                &command_id,
                &session.native_session_id,
                pre_sequence,
                command,
            ),
            &command_id,
            Some(&session.native_session_id),
        );
        match result {
            Ok(_) => {
                self.update_operation_state(&op_key, OperationState::Accepted);
                Ok(ControlOutcome {
                    outcome: "accepted".into(),
                    command_id,
                    message: String::new(),
                    view: self.view_required(session)?,
                })
            }
            Err(ControlError::OutcomeUnknown { .. }) => {
                self.update_operation_state(&op_key, OperationState::Unknown);
                Err(ControlError::OutcomeUnknown { command_id })
            }
            Err(err) => {
                self.clear_operation(&op_key);
                Err(err)
            }
        }
    }

    pub fn interrupt(&self, session: &SessionRef) -> Result<ControlOutcome, ControlError> {
        let interrupt_key = format!("{}\u{0}__interrupt", session_key(session));
        if let Some(record) = self.operation(&interrupt_key) {
            if matches!(
                record.state,
                OperationState::InFlight | OperationState::Unknown
            ) {
                let (snapshot, view) = self.fetch_snapshot_fenced(session)?;
                let still_running = turn_running_in_snapshot(&snapshot) || view.turn_running;
                if !still_running {
                    self.update_operation_state(&interrupt_key, OperationState::Accepted);
                    return Ok(ControlOutcome {
                        outcome: "reconciled".into(),
                        command_id: record.command_id,
                        message: "turn is no longer running".into(),
                        view,
                    });
                }
                return Err(ControlError::OutcomeUnknown {
                    command_id: record.command_id,
                });
            }
        }
        let view = self.refresh_snapshot(session, &self.view_required(session)?)?;
        let command_id = new_id();
        let pre_sequence = view_sequence(&view);
        self.insert_operation(
            interrupt_key.clone(),
            OperationRecord {
                command_id: command_id.clone(),
                fingerprint: operation_fingerprint(&["interrupt", &session.native_session_id]),
                state: OperationState::InFlight,
                pre_sequence,
                pre_user_count: 0,
                target: "interrupt".into(),
            },
        );
        let outcome = self.roundtrip(
            Path::new(&view.socket),
            &deliver(
                &command_id,
                &session.native_session_id,
                pre_sequence,
                json!({"type": "cancel_current_turn", "session_id": session.native_session_id}),
            ),
            &command_id,
            Some(&session.native_session_id),
        );
        match outcome {
            Ok(_) => {
                self.update_operation_state(&interrupt_key, OperationState::Accepted);
                Ok(ControlOutcome {
                    outcome: "accepted".into(),
                    command_id,
                    message: String::new(),
                    view: self.view_required(session)?,
                })
            }
            Err(ControlError::OutcomeUnknown { .. }) => {
                self.update_operation_state(&interrupt_key, OperationState::Unknown);
                Err(ControlError::OutcomeUnknown { command_id })
            }
            Err(err) => {
                self.clear_operation(&interrupt_key);
                Err(err)
            }
        }
    }

    pub fn approval(
        &self,
        session: &SessionRef,
        request_id: &str,
        decision: &str,
    ) -> Result<ControlOutcome, ControlError> {
        let fingerprint =
            operation_fingerprint(&["approval", &session.native_session_id, request_id, decision]);
        let command_id = format!("appr_{fingerprint}");
        let op_key = operation_key(session, &command_id);
        if let Some(record) = self.operation(&op_key) {
            if record.fingerprint != fingerprint {
                return Err(ControlError::Conflict {
                    message: "operation id was reused with different payload".into(),
                });
            }
            if record.state == OperationState::Accepted {
                return Ok(ControlOutcome {
                    outcome: "accepted".into(),
                    command_id,
                    message: "approval was already resolved".into(),
                    view: self.view_required(session)?,
                });
            }
            let (snapshot, view) = self.fetch_snapshot_fenced(session)?;
            if approval_pending_in_snapshot(&snapshot, request_id) {
                return Err(ControlError::OutcomeUnknown { command_id });
            }
            self.update_operation_state(&op_key, OperationState::Accepted);
            return Ok(ControlOutcome {
                outcome: "reconciled".into(),
                command_id,
                message: "approval is no longer pending".into(),
                view,
            });
        }
        let view = self.refresh_snapshot(session, &self.view_required(session)?)?;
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
        if !approval.options.iter().any(|option| option == decision) {
            return Err(ControlError::Rejected {
                message: "approval option is not offered".into(),
            });
        }
        self.insert_operation(
            op_key.clone(),
            OperationRecord {
                command_id: command_id.clone(),
                fingerprint: fingerprint.clone(),
                state: OperationState::InFlight,
                pre_sequence: view_sequence(&view),
                pre_user_count: 0,
                target: request_id.to_string(),
            },
        );
        let outcome = self.roundtrip(
            Path::new(&view.socket),
            &deliver(
                &command_id,
                &session.native_session_id,
                view_sequence(&view),
                json!({"type": "approval_decision", "request_id": request_id, "decision": decision}),
            ),
            &command_id,
            Some(&session.native_session_id),
        );
        match outcome {
            Ok(_) => {
                self.update_operation_state(&op_key, OperationState::Accepted);
                Ok(ControlOutcome {
                    outcome: "accepted".into(),
                    command_id,
                    message: String::new(),
                    view: self.view_required(session)?,
                })
            }
            Err(ControlError::OutcomeUnknown { .. }) => {
                self.update_operation_state(&op_key, OperationState::Unknown);
                Err(ControlError::OutcomeUnknown { command_id })
            }
            Err(err) => {
                self.clear_operation(&op_key);
                Err(err)
            }
        }
    }

    pub fn clarify(
        &self,
        session: &SessionRef,
        request_id: &str,
        answers: &[String],
    ) -> Result<ControlOutcome, ControlError> {
        let joined = answers.join("\u{1f}");
        let fingerprint =
            operation_fingerprint(&["clarify", &session.native_session_id, request_id, &joined]);
        let command_id = format!("clar_{fingerprint}");
        let op_key = operation_key(session, &command_id);
        if let Some(record) = self.operation(&op_key) {
            if record.fingerprint != fingerprint {
                return Err(ControlError::Conflict {
                    message: "operation id was reused with different payload".into(),
                });
            }
            if record.state == OperationState::Accepted {
                return Ok(ControlOutcome {
                    outcome: "accepted".into(),
                    command_id,
                    message: "clarification was already answered".into(),
                    view: self.view_required(session)?,
                });
            }
            let (snapshot, view) = self.fetch_snapshot_fenced(session)?;
            if clarification_pending_in_snapshot(&snapshot, request_id) {
                return Err(ControlError::OutcomeUnknown { command_id });
            }
            self.update_operation_state(&op_key, OperationState::Accepted);
            return Ok(ControlOutcome {
                outcome: "reconciled".into(),
                command_id,
                message: "clarification is no longer pending".into(),
                view,
            });
        }
        let view = self.refresh_snapshot(session, &self.view_required(session)?)?;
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
        let answer = compose_answer(clarification, answers);
        self.insert_operation(
            op_key.clone(),
            OperationRecord {
                command_id: command_id.clone(),
                fingerprint: fingerprint.clone(),
                state: OperationState::InFlight,
                pre_sequence: view_sequence(&view),
                pre_user_count: 0,
                target: request_id.to_string(),
            },
        );
        let outcome = self.roundtrip(
            Path::new(&view.socket),
            &deliver(
                &command_id,
                &session.native_session_id,
                view_sequence(&view),
                json!({
                    "type": "answer_clarification",
                    "request_id": request_id,
                    "answer": answer,
                    "session_id": session.native_session_id,
                }),
            ),
            &command_id,
            Some(&session.native_session_id),
        );
        match outcome {
            Ok(_) => {
                self.update_operation_state(&op_key, OperationState::Accepted);
                Ok(ControlOutcome {
                    outcome: "accepted".into(),
                    command_id,
                    message: String::new(),
                    view: self.view_required(session)?,
                })
            }
            Err(ControlError::OutcomeUnknown { .. }) => {
                self.update_operation_state(&op_key, OperationState::Unknown);
                Err(ControlError::OutcomeUnknown { command_id })
            }
            Err(err) => {
                self.clear_operation(&op_key);
                Err(err)
            }
        }
    }

    pub fn shutdown(&self) -> ShutdownReport {
        let inner = self.lock();
        let closed = inner.sessions.len() as u32;
        for live in inner.sessions.values() {
            live.stop.store(true, Ordering::Relaxed);
        }
        ShutdownReport {
            closed_subscriptions: closed,
            cancelled_turns: 0,
        }
    }

    pub fn view(&self, session: &SessionRef) -> Option<LiveSessionView> {
        let inner = self.lock();
        let live = find_live(&inner.sessions, session)?;
        Some(view_of(session, live))
    }

    /// 打开的详情每秒对一次权威 Snapshot。事件流可能丢掉终态，不能让「运行中」一直留着。
    /// 只更新头信息，不替换已经投影的消息。快照失败时保留缓存，不断成完成。
    pub fn reconcile_view(&self, session: &SessionRef) -> Option<LiveSessionView> {
        let key = session_key(session);
        let (socket, generation) = {
            let inner = self.lock();
            let live = find_live(&inner.sessions, session)?;
            (live.socket.clone(), live.generation)
        };
        if let Ok(snapshot) = self.snapshot(&socket, &session.native_session_id) {
            if snapshot_id(&snapshot) == session.native_session_id {
                // A delayed response from a previous installation must never
                // update a newer generation/re-attached runtime.
                self.update_if_current(&key, generation, &socket, |projection| {
                    projection.note_header(&snapshot);
                });
            }
        }
        self.view(session)
    }

    pub fn stamp_list(&self, items: &mut [SessionListItem]) {
        for item in items {
            self.stamp_item(item);
        }
    }

    pub fn stamp_item(&self, item: &mut SessionListItem) {
        if item.agent != AGENT {
            return;
        }
        let session = SessionRef {
            agent: item.agent.clone(),
            native_session_id: item.native_session_id.clone(),
            namespace: item.namespace.clone(),
            project: item.project.clone(),
        };
        let inner = self.lock();
        if let Some(live) = find_live(&inner.sessions, &session) {
            item.runtime_verified = true;
            item.runtime_status = runtime_label(&live.projection);
            item.capabilities = capabilities_for(live);
            return;
        }
        if inner.probes.iter().any(|probe| {
            probe.online && leveler_discover::matches_probe(&item.namespace, &item.project, probe)
        }) {
            item.runtime_verified = true;
            item.runtime_status = "online".into();
            return;
        }
        if inner.probes.iter().any(|probe| {
            !probe.online && leveler_discover::matches_probe(&item.namespace, &item.project, probe)
        }) {
            item.runtime_verified = true;
            item.runtime_status = "offline".into();
            item.capabilities.muxlayer_resume = true;
        }
    }

    pub fn stamp_read(&self, page: &mut SessionReadPage) {
        let session = SessionRef {
            agent: page.agent.clone(),
            native_session_id: page.native_session_id.clone(),
            namespace: page.namespace.clone(),
            project: String::new(),
        };
        let inner = self.lock();
        if let Some(live) = find_live(&inner.sessions, &session) {
            page.runtime_verified = true;
            page.runtime_status = runtime_label(&live.projection);
        }
    }

    fn require_codeleveler(&self, session: &SessionRef) -> Result<(), ControlError> {
        if session.agent != AGENT {
            return Err(ControlError::NotCodeleveler);
        }
        Ok(())
    }

    fn online_socket(&self, session: &SessionRef) -> Result<PathBuf, ControlError> {
        let noted = {
            let inner = self.lock();
            inner
                .probes
                .iter()
                .find(|probe| {
                    leveler_discover::matches_probe(&session.namespace, &session.project, probe)
                })
                .map(|probe| PathBuf::from(&probe.socket))
        };
        let mut candidates = Vec::new();
        if let Some(path) = noted {
            candidates.push(path);
        }
        let home = self.lock().home.clone();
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

    /// 发命令前重读 Snapshot。事件流不带日志序号，沿用 attach 时的
    /// last_sequence 会在下一轮被原生 runtime 判成 version conflict。
    fn refresh_snapshot(
        &self,
        session: &SessionRef,
        _view: &LiveSessionView,
    ) -> Result<LiveSessionView, ControlError> {
        let (_, view) = self.fetch_snapshot_fenced(session)?;
        Ok(view)
    }

    /// Fetch an authoritative snapshot and apply its header only when the live
    /// installation (generation + socket) has not changed while the response was delayed.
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
        let snapshot = self.snapshot(&socket, &session.native_session_id)?;
        if snapshot_id(&snapshot) != session.native_session_id {
            return Err(ControlError::SessionMissing {
                session_id: session.native_session_id.clone(),
            });
        }
        let accepted = self.update_if_current(&key, generation, &socket, |projection| {
            projection.note_header(&snapshot);
        });
        if !accepted {
            return Err(ControlError::Conflict {
                message: "session was reattached while refreshing snapshot".into(),
            });
        }
        let view = self.view_required(session)?;
        Ok((snapshot, view))
    }

    fn runtime_info(&self, socket: &Path) -> Result<Value, ControlError> {
        let body = leveler_client::call(socket, TIMEOUT, &tagged("runtime_info", None))
            .map_err(map_wire)?;
        Ok(body.get("body").cloned().unwrap_or_else(|| json!({})))
    }

    fn snapshot(&self, socket: &Path, session_id: &str) -> Result<Value, ControlError> {
        let body = leveler_client::call(
            socket,
            TIMEOUT,
            &tagged("snapshot", Some(json!({"session_id": session_id}))),
        )
        .map_err(map_wire)?;
        if response_kind(&body) != "snapshot" {
            return Err(ControlError::Protocol {
                message: "snapshot response is missing".into(),
            });
        }
        Ok(body.get("body").cloned().unwrap_or_else(|| json!({})))
    }

    fn roundtrip(
        &self,
        socket: &Path,
        request: &Value,
        command_id: &str,
        session_id: Option<&str>,
    ) -> Result<Value, ControlError> {
        match leveler_client::call(socket, TIMEOUT, request) {
            Ok(body) => Ok(body),
            Err(err) if is_outcome_unknown(&err) => Err(ControlError::OutcomeUnknown {
                command_id: command_id.to_string(),
            }),
            Err(err) if is_conflict(&err) => Err(ControlError::Conflict {
                message: err.to_string(),
            }),
            Err(err) if is_session_missing(&err) => Err(ControlError::SessionMissing {
                session_id: session_id
                    .map(str::to_string)
                    .or_else(|| {
                        request
                            .pointer("/body/body/session_id")
                            .and_then(Value::as_str)
                            .map(str::to_string)
                    })
                    .unwrap_or_default(),
            }),
            Err(WireError::Timeout { .. }) => Err(ControlError::OutcomeUnknown {
                command_id: command_id.to_string(),
            }),
            Err(err) => Err(map_wire(err)),
        }
    }

    fn install(&self, session: &SessionRef, socket: &Path, info: &Value, snapshot: &Value) {
        let key = session_key(session);
        let mut inner = self.lock();
        let generation = inner
            .sessions
            .get(&key)
            .map(|live| live.generation.saturating_add(1))
            .unwrap_or(1);
        if let Some(existing) = inner.sessions.get(&key) {
            existing.stop.store(true, Ordering::Relaxed);
        }
        let mut projection = inner
            .sessions
            .remove(&key)
            .map(|live| live.projection)
            .unwrap_or_default();
        let runtime_id = info.get("runtime_id").and_then(Value::as_str).unwrap_or("");
        let pid = info.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32;
        projection.observe_instance(runtime_id, pid);
        projection.replace_snapshot(snapshot);
        let stop = Arc::new(AtomicBool::new(false));
        inner.sessions.insert(
            key.clone(),
            Live {
                socket: socket.to_path_buf(),
                project: session.project.clone(),
                attached: true,
                generation,
                stop: Arc::clone(&stop),
                projection,
            },
        );
        drop(inner);
        let controller = self.clone();
        let socket = socket.to_path_buf();
        let session_id = session.native_session_id.clone();
        std::thread::spawn(move || controller.follow(key, socket, session_id, generation, stop));
    }

    fn follow(
        &self,
        key: String,
        socket: PathBuf,
        session_id: String,
        generation: u64,
        stop: Arc<AtomicBool>,
    ) {
        let mut subscription = match leveler_client::subscribe(&socket, TIMEOUT, Some(&session_id))
        {
            Ok(subscription) => subscription,
            Err(_) => {
                self.mark(&key, generation, |projection| projection.mark_gap());
                return;
            }
        };
        let _ = subscription.set_timeout(Duration::from_millis(400));
        while !stop.load(Ordering::Relaxed) && self.current_generation(&key) == Some(generation) {
            match subscription.recv() {
                Ok(Some(frame)) => {
                    if response_kind(&frame) == "event" {
                        if let Some(event) = frame.get("body") {
                            let event = event.clone();
                            self.mark(&key, generation, |projection| {
                                projection.apply_event(&event);
                            });
                        }
                    }
                }
                Err(WireError::Timeout { .. }) => {}
                Ok(None) | Err(_) => {
                    // Re-subscribe BEFORE taking the resync snapshot so no event
                    // emitted after the snapshot can fall into a gap.
                    let next = match leveler_client::subscribe(&socket, TIMEOUT, Some(&session_id))
                    {
                        Ok(next) => next,
                        Err(_) => {
                            self.mark(&key, generation, |projection| {
                                projection.connection = "offline".into();
                                projection.missed_deltas = true;
                            });
                            break;
                        }
                    };
                    if !self.resync(&key, &socket, &session_id, generation, &stop) {
                        break;
                    }
                    subscription = next;
                    let _ = subscription.set_timeout(Duration::from_millis(400));
                }
            }
        }
    }

    fn resync(
        &self,
        key: &str,
        socket: &Path,
        session_id: &str,
        generation: u64,
        stop: &AtomicBool,
    ) -> bool {
        if stop.load(Ordering::Relaxed) || self.current_generation(key) != Some(generation) {
            return false;
        }
        self.mark(key, generation, |projection| projection.mark_gap());
        let info = match self.runtime_info(socket) {
            Ok(info) => info,
            Err(_) => {
                self.mark(key, generation, |projection| {
                    projection.connection = "stale".into();
                    projection.missed_deltas = true;
                });
                return false;
            }
        };
        let snapshot = match self.snapshot(socket, session_id) {
            Ok(snapshot) => snapshot,
            Err(_) => {
                self.mark(key, generation, |projection| {
                    projection.connection = "stale".into();
                    projection.missed_deltas = true;
                });
                return false;
            }
        };
        self.mark(key, generation, |projection| {
            let runtime_id = info.get("runtime_id").and_then(Value::as_str).unwrap_or("");
            let pid = info.get("pid").and_then(Value::as_u64).unwrap_or(0) as u32;
            projection.observe_instance(runtime_id, pid);
            projection.replace_snapshot(&snapshot);
            projection.missed_deltas = true;
        });
        true
    }

    fn mark(&self, key: &str, generation: u64, update: impl FnOnce(&mut Projection)) {
        let mut inner = self.lock();
        if let Some(live) = inner.sessions.get_mut(key) {
            if live.generation == generation {
                update(&mut live.projection);
            }
        }
    }

    fn update_if_current(
        &self,
        key: &str,
        generation: u64,
        socket: &Path,
        update: impl FnOnce(&mut Projection),
    ) -> bool {
        let mut inner = self.lock();
        let Some(live) = inner.sessions.get_mut(key) else {
            return false;
        };
        if live.generation != generation || live.socket != socket {
            return false;
        }
        update(&mut live.projection);
        true
    }

    fn operation(&self, key: &str) -> Option<OperationRecord> {
        self.lock().operations.get(key).cloned()
    }

    fn insert_operation(&self, key: String, record: OperationRecord) {
        self.lock().operations.insert(key, record);
    }

    fn update_operation_state(&self, key: &str, state: OperationState) {
        if let Some(record) = self.lock().operations.get_mut(key) {
            record.state = state;
        }
    }

    fn clear_operation(&self, key: &str) {
        self.lock().operations.remove(key);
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

pub fn shared() -> Controller {
    static SHARED: OnceLock<Controller> = OnceLock::new();
    SHARED
        .get_or_init(|| Controller::new(leveler_discover::leveler_home(), Arc::new(launch_runtime)))
        .clone()
}

pub fn launch_runtime(request: &LaunchRequest) -> Result<(), String> {
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        use std::process::{Command, Stdio};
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
        let mut command =
            Command::new(std::env::var("LEVELER_BIN").unwrap_or_else(|_| "leveler".into()));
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

fn view_of(session: &SessionRef, live: &Live) -> LiveSessionView {
    let resumable = !live.projection.turn_running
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
        connection: live.projection.connection.clone(),
        runtime_online: live.projection.connection != "offline"
            && live.projection.connection != "unknown",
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
    }
}

fn view_sequence(view: &LiveSessionView) -> Option<i64> {
    view.has_sequence.then_some(view.last_sequence)
}

fn runtime_label(projection: &Projection) -> String {
    match projection.connection.as_str() {
        "reconnecting" => "reconnecting".into(),
        "offline" => "offline".into(),
        "stale" => "stale".into(),
        _ if projection.turn_running => "running".into(),
        _ => "idle".into(),
    }
}

fn capabilities_for(live: &Live) -> SessionCapabilities {
    let mut capabilities = SessionCapabilities::for_agent(AGENT);
    let connected = live.attached && live.projection.connection != "offline";
    capabilities.muxlayer_attach = connected;
    capabilities.muxlayer_submit = connected && !live.projection.turn_running;
    capabilities.muxlayer_steer = connected && live.projection.turn_running;
    capabilities.muxlayer_interrupt = connected && live.projection.turn_running;
    capabilities.muxlayer_approval = connected && live.projection.approval.is_some();
    capabilities.muxlayer_clarification = connected && live.projection.clarification.is_some();
    capabilities.muxlayer_resume = connected && !live.projection.turn_running;
    capabilities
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

fn compose_answer(clarification: &LiveClarification, answers: &[String]) -> String {
    if clarification.questions.len() <= 1 {
        return answers.first().cloned().unwrap_or_default();
    }
    clarification
        .questions
        .iter()
        .enumerate()
        .map(|(index, question)| {
            let header = if question.header.is_empty() {
                question.question.clone()
            } else {
                question.header.clone()
            };
            let value = answers
                .get(index)
                .cloned()
                .filter(|item| !item.is_empty())
                .unwrap_or_else(|| "(none)".into());
            format!("{header}: {value}")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

fn new_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn map_wire(err: WireError) -> ControlError {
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
            session_id: String::new(),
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

fn operation_key(session: &SessionRef, command_id: &str) -> String {
    format!("{}\u{0}{}", session_key(session), command_id)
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

fn send_applied_in_snapshot(
    snapshot: &Value,
    command_id: &str,
    content: &str,
    pre_sequence: Option<i64>,
    pre_user_count: usize,
) -> bool {
    if let Some(messages) = snapshot.get("messages").and_then(Value::as_array) {
        if messages.iter().any(|message| {
            message.get("role").and_then(Value::as_str) == Some("user")
                && message.get("id").and_then(Value::as_str) == Some(command_id)
        }) {
            return true;
        }
    }
    let user_count = snapshot_user_count(snapshot);
    let sequence_moved = match (
        pre_sequence,
        snapshot.get("last_sequence").and_then(Value::as_i64),
    ) {
        (Some(before), Some(after)) => after > before,
        _ => false,
    };
    (sequence_moved || user_count > pre_user_count) && snapshot_last_user_text(snapshot) == content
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

fn approval_pending_in_snapshot(snapshot: &Value, request_id: &str) -> bool {
    snapshot
        .get("pending_interactions")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items.iter().any(|item| {
                item.get("type").and_then(Value::as_str) == Some("approval")
                    && item.pointer("/request/id").and_then(Value::as_str) == Some(request_id)
            })
        })
}

fn clarification_pending_in_snapshot(snapshot: &Value, request_id: &str) -> bool {
    snapshot
        .get("pending_interactions")
        .and_then(Value::as_array)
        .is_some_and(|items| {
            items.iter().any(|item| {
                item.get("type").and_then(Value::as_str) == Some("clarification")
                    && item.pointer("/request/id").and_then(Value::as_str) == Some(request_id)
            })
        })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::session_host::leveler_client::script::{Reply, Script};
    use serde_json::json;
    use std::sync::atomic::{AtomicBool, AtomicI64, AtomicUsize};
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
            .approval(&session("/tmp/project-a"), "other", "deny")
            .unwrap_err();
        assert!(matches!(rejected, ControlError::Rejected { .. }));
        controller
            .approval(&session("/tmp/project-a"), "a1", "deny")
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
            controller.approval(&target, "a1", "deny").unwrap_err(),
            ControlError::OutcomeUnknown { .. }
        ));
        let reconciled = controller.approval(&target, "a1", "deny").unwrap();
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
        let script = Script::spawn(move |request| match request["type"].as_str() {
            Some("runtime_info") => Reply::Json(info()),
            Some("snapshot") => {
                let call = calls_handler.fetch_add(1, Ordering::SeqCst) + 1;
                if call == 2 {
                    std::thread::sleep(std::time::Duration::from_millis(180));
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
        std::thread::sleep(std::time::Duration::from_millis(40));
        // Reattach creates generation 2 while the old snapshot is still in flight.
        controller.attach(&target).unwrap();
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
            attached: true,
            generation: 1,
            stop: Arc::new(AtomicBool::new(false)),
            projection: Projection::default(),
        };
        let mut sessions = HashMap::new();
        sessions.insert("codeleveler\u{0}sess-1\u{0}ns-a".to_string(), live);
        let wrong = SessionRef {
            agent: AGENT.into(),
            native_session_id: "sess-1".into(),
            namespace: "ns-b".into(),
            project: "/tmp/project-a".into(),
        };
        assert!(find_live(&sessions, &wrong).is_none());
        let exact = session("/tmp/project-a");
        let mut exact_sessions = HashMap::new();
        exact_sessions.insert(
            session_key(&exact),
            Live {
                socket: PathBuf::from("/tmp/a.sock"),
                project: "/tmp/project-a".into(),
                attached: true,
                generation: 1,
                stop: Arc::new(AtomicBool::new(false)),
                projection: Projection::default(),
            },
        );
        assert!(find_live(&exact_sessions, &exact).is_some());
    }

    #[test]
    fn incompatible_protocol_major_is_reported_unsupported() {
        let err = map_wire(WireError::IncompatibleMajor { got: 9, ours: 1 });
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
}
