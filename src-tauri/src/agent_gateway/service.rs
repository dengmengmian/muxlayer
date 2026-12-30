//! Orchestration over a write-through store. TaskRecord/SessionRecord are storage DTOs;
//! adapters, workers, locks, channels and JoinHandles must never be persisted.
//! SQLite (see `store.rs`) is the single source of truth for Task / Session state.
use super::policy::{self, CallerContext};
use super::protocol::*;
use super::registry::{AgentProvider, RegistryRuntime, ResolvedAgent, MAX_RECURSION_DEPTH};
use super::store::{MemoryStore, TaskStore};
use super::workspace::{self, WorkspaceBaseline};
use serde_json::{json, Map, Value};
use std::{
    collections::{HashMap, HashSet},
    hash::{Hash, Hasher},
    path::{Path, PathBuf},
    sync::{Arc, Mutex, Weak},
    time::Duration,
};
use tokio::sync::watch;
use tokio::task::JoinHandle;

pub const MAX_WAIT_SECS: u64 = 45;
pub const MAX_EVENTS_WAIT_MS: u64 = 30_000;
pub const MAX_EVENT_PAGE: u32 = 500;
pub const DEFAULT_EVENT_PAGE: u32 = 100;
const MAX_PROMPT_BYTES: usize = 1024 * 1024;
const MAX_LEGACY_MEMORY_EVENTS: usize = 2000;
const MAX_PERSISTED_EVENTS_PER_TASK: u32 = 10_000;

pub struct AgentService {
    inner: Arc<Inner>,
}
struct Inner {
    provider: Arc<dyn AgentProvider>,
    registry: Option<Arc<RegistryRuntime>>,
    store: Arc<dyn TaskStore>,
    state: Mutex<State>,
    data_dir: PathBuf,
    /// 串行化幂等检查 + 提交，避免相同 request_id 并发创建多个任务。
    idempotency: Mutex<()>,
    /// 单调递增的变更通知：任务提交/运行/事件/终态都会 bump。
    /// 供 agent_wait / agent_events 做事件驱动等待，不轮询数据库。
    changes: watch::Sender<u64>,
}
#[derive(Default)]
struct State {
    closed: bool,
    /// 已确认空闲并准备停止，不再接新任务。
    draining: bool,
    initializing: HashSet<String>,
    sessions: HashMap<String, Session>,
    tasks: HashMap<String, TaskRecord>,
    /// 无法提交的终态必须以错误暴露，不能让未落库的缓存冒充已完成。
    persistence_errors: HashMap<String, AgentError>,
    workers: Vec<JoinHandle<()>>,
    /// 重启时被判定为 `interrupted` 但可以继续用官方协议对账的任务。
    pending_reconcile: Vec<String>,
    /// 每个 task 的事件序号高水位与计数（持久化失败不阻断任务）。
    event_seq: HashMap<String, u64>,
    event_count: HashMap<String, u32>,
    /// Tasks whose event stream already received the truncation marker.
    events_truncated: HashSet<String>,
    /// Live adapter (thread_id, turn_id) for each running task. The durable
    /// task/session thread_id may advance to the provider-native session id
    /// while the connected adapter still expects the gateway thread id.
    adapter_turns: HashMap<String, (String, String)>,
    // ---- R1 ----
    /// task_id → scoped caller token（仅存活任务；终态/取消后撤销）。
    caller_tokens: HashMap<String, String>,
    /// task_id → 执行前工作区基线（内存；重启后缺失时如实标注）。
    baselines: HashMap<String, WorkspaceBaseline>,
    approvals: HashMap<String, ApprovalRequestRecord>,
    /// task_id → 已授予「当前任务内」免重复询问的操作键。
    task_grants: HashMap<String, Vec<String>>,
    controls: HashMap<String, ControlRecord>,
    leases: HashMap<String, WorkspaceLeaseRecord>,
}
impl State {
    fn rejects_work(&self) -> bool {
        self.closed || self.draining
    }
}
struct Session {
    record: SessionRecord,
    adapter: Option<Arc<dyn AgentAdapter>>,
    cleanup_error: Option<AgentError>,
}
impl Drop for Inner {
    fn drop(&mut self) {
        // Aborting drops the worker's adapter Arc; adapter Drop owns process cleanup.
        if let Ok(state) = self.state.get_mut() {
            for worker in &state.workers {
                worker.abort();
            }
        }
    }
}
fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}
fn id() -> String {
    uuid::Uuid::new_v4().to_string()
}
fn error(code: ErrorCode, message: impl Into<String>) -> AgentError {
    AgentError::new(code, message)
}
fn validate_prompt(prompt: &str) -> Result<(), AgentError> {
    if prompt.trim().is_empty() {
        Err(error(ErrorCode::InvalidRequest, "prompt must not be empty"))
    } else if prompt.len() > MAX_PROMPT_BYTES {
        Err(error(
            ErrorCode::InvalidRequest,
            format!("prompt exceeds {MAX_PROMPT_BYTES} bytes"),
        ))
    } else {
        Ok(())
    }
}
const MAX_TIMEOUT_SECS: u64 = 24 * 60 * 60;
fn validate_timeout(timeout_secs: Option<u64>) -> Result<(), AgentError> {
    match timeout_secs {
        Some(secs) if !(1..=MAX_TIMEOUT_SECS).contains(&secs) => Err(AgentError::new(
            ErrorCode::InvalidRequest,
            format!("timeout_secs must be between 1 and {MAX_TIMEOUT_SECS}"),
        )),
        _ => Ok(()),
    }
}
fn validate_request_id(request_id: Option<&str>) -> Result<(), AgentError> {
    if let Some(request_id) = request_id {
        if request_id.is_empty()
            || request_id.len() > 128
            || request_id
                .chars()
                .any(|c| c.is_control() || c.is_whitespace())
        {
            return Err(error(
                ErrorCode::InvalidRequest,
                "request_id must be 1..=128 non-whitespace characters",
            ));
        }
    }
    Ok(())
}
fn validate_selection_value(label: &str, value: Option<&str>) -> Result<(), AgentError> {
    let Some(value) = value else {
        return Ok(());
    };
    if value.is_empty()
        || value.len() > 200
        || value.starts_with('-')
        || !value.chars().all(|c| {
            c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | '/' | ':' | '@' | '+')
        })
    {
        return Err(error(
            ErrorCode::InvalidRequest,
            format!(
                "{label} must be 1..=200 characters of [A-Za-z0-9._/:@+-] and must not start with '-'"
            ),
        ));
    }
    Ok(())
}

const RESTART_REASON: &str = "service restarted before the task reached a terminal state; provider execution state is unknown until reconciled";

fn bump(inner: &Inner) {
    inner.changes.send_modify(|rev| *rev = rev.wrapping_add(1));
}

fn fingerprint(parts: &Value) -> String {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    parts.to_string().hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

fn identity_record(
    requested_model: Option<&str>,
    requested_provider: Option<&str>,
    requested_effort: Option<&str>,
    profile: Option<&str>,
    resolved_model: Option<&str>,
    resolved_provider: Option<&str>,
    resolved_effort: Option<&str>,
) -> IdentityRecord {
    let mut requested = Map::new();
    if let Some(profile) = profile {
        requested.insert("profile".into(), json!(profile));
    }
    if let Some(model) = requested_model {
        requested.insert("model".into(), json!(model));
    }
    if let Some(provider) = requested_provider {
        requested.insert("provider".into(), json!(provider));
    }
    if let Some(effort) = requested_effort {
        requested.insert("reasoning_effort".into(), json!(effort));
    }
    let mut resolved = Map::new();
    if let Some(model) = resolved_model {
        resolved.insert("model".into(), json!(model));
    }
    if let Some(provider) = resolved_provider {
        resolved.insert("provider".into(), json!(provider));
    }
    if let Some(effort) = resolved_effort {
        resolved.insert("reasoning_effort".into(), json!(effort));
    }
    resolved.insert(
        "mode".into(),
        json!(if requested.is_empty() {
            "native_config"
        } else {
            "explicit"
        }),
    );
    IdentityRecord {
        requested: Value::Object(requested),
        resolved: Value::Object(resolved),
        reported: json!({}),
        verification: "unverified".into(),
    }
}

fn apply_identity_report(task: &mut TaskRecord, report: Option<IdentityReport>) {
    let Some(identity) = task.identity.as_mut() else {
        return;
    };
    let Some(report) = report else {
        return;
    };
    let mut reported = Map::new();
    if let Some(model) = &report.model {
        reported.insert("model".into(), json!(model));
    }
    if let Some(provider) = &report.provider {
        reported.insert("provider".into(), json!(provider));
    }
    if let Some(effort) = &report.reasoning_effort {
        reported.insert("reasoning_effort".into(), json!(effort));
    }
    reported.insert("source".into(), json!(report.source));
    identity.reported = Value::Object(reported);
    let requested_model = identity
        .requested
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string);
    let resolved_model = identity
        .resolved
        .get("model")
        .and_then(Value::as_str)
        .map(str::to_string);
    if let Some(expected) = requested_model.or(resolved_model) {
        identity.verification = match report.model.as_deref() {
            Some(actual) if actual == expected => "verified".into(),
            Some(_) => "mismatch".into(),
            None => "unverified".into(),
        };
    } else if report.model.is_some() {
        identity.verification = "native_config".into();
    } else {
        identity.verification = "unverified".into();
    }
}

impl AgentService {
    /// 由被 Gateway 启动的子 Agent 携带的 scoped 凭据（env → MCP/CLI → IPC）。
    /// 不接受请求体里的 caller/parent/budget 参数作为身份依据。
    fn resolve_caller(
        &self,
        auth: Option<&CallerAuth>,
    ) -> Result<Option<CallerContext>, AgentError> {
        let state = self.inner.state.lock().unwrap();
        resolve_caller_state(&state, auth)
    }
}

/// 请求中携带的调用方凭据（由 IPC 层从受信任环境/参数解析后传入）。
#[derive(Debug, Clone)]
pub struct CallerAuth {
    pub task_id: String,
    pub token: String,
}

fn resolve_caller_state(
    state: &State,
    auth: Option<&CallerAuth>,
) -> Result<Option<CallerContext>, AgentError> {
    let Some(auth) = auth else {
        return Ok(None);
    };
    let Some(expected) = state.caller_tokens.get(&auth.task_id) else {
        return Err(error(
            ErrorCode::Unauthorized,
            "caller task token is missing, expired or revoked",
        ));
    };
    if expected != &auth.token {
        return Err(error(ErrorCode::Unauthorized, "invalid caller token"));
    }
    let Some(task) = state.tasks.get(&auth.task_id) else {
        return Err(error(
            ErrorCode::Unauthorized,
            "caller task no longer exists",
        ));
    };
    if task.state.is_terminal() {
        return Err(error(
            ErrorCode::Unauthorized,
            "caller task is no longer active; its caller token is revoked",
        ));
    }
    let Some(session) = state.sessions.get(&task.session_id) else {
        return Err(error(ErrorCode::Unauthorized, "caller session is missing"));
    };
    let root = task
        .root_task_id
        .clone()
        .unwrap_or_else(|| task.task_id.clone());
    let budget = state
        .tasks
        .get(&root)
        .and_then(|root_task| root_task.budget.clone())
        .or_else(|| task.budget.clone());
    Ok(Some(CallerContext {
        task_id: task.task_id.clone(),
        root_task_id: Some(root),
        session_id: task.session_id.clone(),
        agent_id: session.record.agent.clone(),
        permission: task.permission,
        depth: task.delegation_depth,
        budget,
    }))
}

fn caller_can_control(state: &State, caller: &CallerContext, target_task_id: &str) -> bool {
    let mut current = Some(target_task_id.to_string());
    while let Some(task_id) = current {
        if task_id == caller.task_id {
            return true;
        }
        current = state
            .tasks
            .get(&task_id)
            .and_then(|task| task.parent_task_id.clone());
    }
    false
}

impl AgentService {
    /// Must be used inside a Tokio runtime. Register only factories whose executable
    /// discovery succeeded; authentication and source validation happen on connect.
    /// In-memory store: tests only. Production hosts must use [`AgentService::with_store`].
    pub fn new(factories: Vec<Arc<dyn AdapterFactory>>) -> Result<Self, AgentError> {
        Self::with_store(factories, MemoryStore::new())
    }

    /// Durable variant. Loads persisted Session / Task state and reconciles it before
    /// accepting new work: a task that was `queued` / `running` when the service died can
    /// never be reported as successful, because the provider process did not survive.
    pub fn with_store(
        factories: Vec<Arc<dyn AdapterFactory>>,
        store: Arc<dyn TaskStore>,
    ) -> Result<Self, AgentError> {
        let provider = StaticProvider::new(factories)?;
        Self::build(
            provider,
            None,
            store,
            std::env::temp_dir().join("muxlayer-agent-gateway"),
        )
    }

    /// 生产入口：动态 Registry + SQLite。
    pub fn with_registry(
        registry: Arc<RegistryRuntime>,
        store: Arc<dyn TaskStore>,
    ) -> Result<Self, AgentError> {
        let data_dir = registry.data_dir().to_path_buf();
        let provider: Arc<dyn AgentProvider> = registry.clone();
        Self::build(provider, Some(registry), store, data_dir)
    }

    fn build(
        provider: Arc<dyn AgentProvider>,
        registry: Option<Arc<RegistryRuntime>>,
        store: Arc<dyn TaskStore>,
        data_dir: PathBuf,
    ) -> Result<Self, AgentError> {
        let (changes, _) = watch::channel(0u64);
        let service = Self {
            inner: Arc::new(Inner {
                provider,
                registry,
                store,
                state: Mutex::new(State::default()),
                data_dir,
                idempotency: Mutex::new(()),
                changes,
            }),
        };
        service.load_persisted_state()?;
        Ok(service)
    }

    pub fn registry(&self) -> Option<Arc<RegistryRuntime>> {
        self.inner.registry.clone()
    }

    /// 启动恢复：装载持久化状态，并把重启时仍未终态的任务降为 `interrupted`。
    /// 不确定的旧状态不允许保留为 `running`，否则会留下僵死任务。
    fn load_persisted_state(&self) -> Result<(), AgentError> {
        let (sessions, tasks) = self.inner.store.load()?;
        let mut state = self.inner.state.lock().unwrap();
        for session in sessions {
            state.sessions.insert(
                session.session_id.clone(),
                Session {
                    record: session,
                    adapter: None,
                    cleanup_error: None,
                },
            );
        }
        for mut task in tasks {
            if !task.state.is_terminal() {
                task.state = TaskState::Interrupted;
                task.finished_at = Some(now());
                task.error = Some(error(ErrorCode::ProcessExited, RESTART_REASON));
                let session_id = task.session_id.clone();
                if let Some(session) = state.sessions.get_mut(&session_id) {
                    if session.record.active_task_id.as_deref() == Some(&task.task_id) {
                        session.record.active_task_id = None;
                    }
                }
                let session = state
                    .sessions
                    .get(&session_id)
                    .ok_or_else(|| error(ErrorCode::Storage, "task without persisted session"))?
                    .record
                    .clone();
                self.inner.store.finish_task(&task, &session)?;
            }
            // 对账前再次退出也不能丢失待查证身份；恢复错误本身已持久化。
            if task.state == TaskState::Interrupted
                && task.error.as_ref().is_some_and(|e| {
                    e.code == ErrorCode::ProcessExited && e.message == RESTART_REASON
                })
            {
                state.pending_reconcile.push(task.task_id.clone());
            }
            let seq = self.inner.store.max_event_seq(&task.task_id).unwrap_or(0);
            state.event_seq.insert(task.task_id.clone(), seq);
            state
                .event_count
                .insert(task.task_id.clone(), seq.min(u32::MAX as u64) as u32);
            state.tasks.insert(task.task_id.clone(), task);
        }
        // R1 恢复：未决审批过期、待执行控制输入失效、旧实例 Lease 标记 orphaned。
        for mut approval in self.inner.store.approvals().unwrap_or_default() {
            if approval.status.is_pending() {
                approval.status = ApprovalStatus::Expired;
                approval.decided_at = Some(now());
                let _ = self.inner.store.save_approval(&approval);
            }
            state
                .approvals
                .insert(approval.approval_id.clone(), approval);
        }
        for mut control in self.inner.store.controls().unwrap_or_default() {
            if matches!(control.status.as_str(), "queued" | "accepted") {
                control.status = "expired".into();
                control.updated_at = now();
                let _ = self.inner.store.save_control(&control);
            }
            state.controls.insert(control.control_id.clone(), control);
        }
        for mut lease in self.inner.store.leases().unwrap_or_default() {
            if lease.state == "active" {
                lease.state = "orphaned".into();
                let _ = self.inner.store.save_lease(&lease);
            }
            state.leases.insert(lease.lease_id.clone(), lease);
        }
        bump(&self.inner);
        Ok(())
    }

    /// 用官方协议查证重启前未终态的任务。只有 provider 明确确认 `completed` 且带完整
    /// 最终回答时才升级为 `completed`；否则保留 `interrupted`。绝不重新执行任务。
    pub async fn reconcile_interrupted(&self) -> Result<usize, AgentError> {
        let pending: Vec<String> = {
            let mut state = self.inner.state.lock().unwrap();
            std::mem::take(&mut state.pending_reconcile)
        };
        let mut upgraded = 0;
        let mut first_error = None;
        for task_id in pending {
            let (session, task, factory) = {
                let state = self.inner.state.lock().unwrap();
                let Some(task) = state.tasks.get(&task_id).cloned() else {
                    continue;
                };
                let Some(session) = state
                    .sessions
                    .get(&task.session_id)
                    .map(|s| s.record.clone())
                else {
                    continue;
                };
                let agent = session.agent.clone();
                let canonical = self
                    .inner
                    .provider
                    .canonical_id(&agent)
                    .unwrap_or(agent.clone());
                let options = RunOptions {
                    agent_id: canonical.clone(),
                    task_id: task_id.clone(),
                    thread_id: session.thread_id.clone(),
                    cwd: session.cwd.clone(),
                    model: task.model.clone().or_else(|| session.model.clone()),
                    provider: task.provider.clone().or_else(|| session.provider.clone()),
                    reasoning_effort: task
                        .reasoning_effort
                        .clone()
                        .or_else(|| session.reasoning_effort.clone()),
                    session_dir: self
                        .inner
                        .data_dir
                        .join("agent-sessions")
                        .join(&canonical)
                        .join(&session.session_id),
                    depth: 0,
                    permission: session.permission,
                    approval_sink: None,
                    caller_token: None,
                    gateway_mcp: None,
                };
                let Ok(factory) = self.inner.provider.build_factory(&canonical, &options) else {
                    continue;
                };
                (session, task, factory)
            };
            let recovered = match factory.reconcile(&session, &task).await {
                Ok(value) => value,
                Err(e) => {
                    // 查证失败不改变终态，只记录，避免把无法确认的任务伪装成完成。
                    first_error.get_or_insert(e);
                    continue;
                }
            };
            let Some(recovered) = recovered else {
                continue;
            };
            let (state_now, err) = match recovered.outcome {
                TurnOutcome::Completed
                    if recovered.error.is_none()
                        && recovered
                            .final_answer
                            .as_ref()
                            .is_some_and(|a| !a.trim().is_empty()) =>
                {
                    (TaskState::Completed, None)
                }
                TurnOutcome::Completed => (
                    TaskState::Failed,
                    Some(error(
                        ErrorCode::Protocol,
                        "reconciled turn reports success but has no final answer",
                    )),
                ),
                TurnOutcome::Failed => (
                    TaskState::Failed,
                    Some(
                        recovered
                            .error
                            .unwrap_or_else(|| error(ErrorCode::Adapter, "turn failed")),
                    ),
                ),
                TurnOutcome::Cancelled => (TaskState::Cancelled, recovered.error),
                TurnOutcome::Interrupted => (TaskState::Interrupted, recovered.error),
                TurnOutcome::Unknown => (
                    TaskState::Interrupted,
                    Some(error(
                        ErrorCode::Protocol,
                        "reconciled turn outcome is unknown",
                    )),
                ),
            };
            let applied = {
                let mut state = self.inner.state.lock().unwrap();
                let Some(mut task) = state.tasks.get(&task_id).cloned() else {
                    continue;
                };
                task.state = state_now;
                task.final_answer = recovered.final_answer;
                task.error = err;
                task.finished_at = Some(now());
                let session = state
                    .sessions
                    .get(&session.session_id)
                    .map(|s| s.record.clone());
                session.map(|session| {
                    self.inner.store.finish_task(&task, &session)?;
                    state.tasks.insert(task_id.clone(), task.clone());
                    let _ = append_event_locked(
                        &self.inner,
                        &mut state,
                        &task,
                        terminal_event_kind(state_now),
                        json!({"state": task.state, "reconciled": true}),
                    );
                    bump(&self.inner);
                    Ok(())
                })
            };
            match applied {
                Some(Ok(())) => upgraded += 1,
                Some(Err(e)) => {
                    first_error.get_or_insert(e);
                }
                None => {}
            }
        }
        match first_error {
            Some(e) => Err(e),
            None => Ok(upgraded),
        }
    }

    pub fn list(&self) -> Vec<AgentDescriptor> {
        self.inner.provider.list()
    }

    fn resolve_profile_and_identity(
        &self,
        profile_id: Option<&str>,
        request_agent: &str,
        model: Option<&str>,
        provider: Option<&str>,
        reasoning_effort: Option<&str>,
    ) -> Result<
        (
            Option<String>,
            Option<String>,
            Option<String>,
            Option<String>,
        ),
        AgentError,
    > {
        let mut resolved_profile = None;
        let mut merged_model = model.map(str::to_string);
        let mut merged_provider = provider.map(str::to_string);
        let mut merged_effort = reasoning_effort.map(str::to_string);
        if let Some(profile_id) = profile_id {
            let profile = self
                .inner
                .provider
                .resolve_profile(profile_id)
                .ok_or_else(|| {
                    error(
                        ErrorCode::InvalidRequest,
                        format!("unknown profile `{profile_id}`"),
                    )
                })?;
            let requested_canonical = self
                .inner
                .provider
                .canonical_id(request_agent)
                .ok_or_else(|| error(ErrorCode::UnknownAgent, "unknown agent"))?;
            let profile_canonical = self
                .inner
                .provider
                .canonical_id(&profile.agent)
                .ok_or_else(|| {
                    error(
                        ErrorCode::SessionMismatch,
                        format!(
                            "profile `{profile_id}` refers to unknown agent `{}`",
                            profile.agent
                        ),
                    )
                })?;
            if profile_canonical != requested_canonical {
                return Err(error(
                    ErrorCode::SessionMismatch,
                    format!(
                        "profile `{profile_id}` belongs to agent `{profile_canonical}`, not `{requested_canonical}`"
                    ),
                ));
            }
            for (label, explicit, profile_value, merged) in [
                ("model", model, profile.model.as_deref(), &mut merged_model),
                (
                    "provider",
                    provider,
                    profile.provider.as_deref(),
                    &mut merged_provider,
                ),
                (
                    "reasoning_effort",
                    reasoning_effort,
                    profile.reasoning_effort.as_deref(),
                    &mut merged_effort,
                ),
            ] {
                if let (Some(explicit), Some(profile_value)) = (explicit, profile_value) {
                    if explicit != profile_value {
                        return Err(error(
                            ErrorCode::InvalidRequest,
                            format!(
                                "profile `{profile_id}` sets {label} `{profile_value}` but the request explicitly requested `{explicit}`"
                            ),
                        ));
                    }
                }
                if merged.is_none() {
                    *merged = profile_value.map(str::to_string);
                }
            }
            resolved_profile = Some(profile.id);
        }
        validate_selection_value("model", merged_model.as_deref())?;
        validate_selection_value("provider", merged_provider.as_deref())?;
        validate_selection_value("reasoning_effort", merged_effort.as_deref())?;
        Ok((
            resolved_profile,
            merged_model,
            merged_provider,
            merged_effort,
        ))
    }

    fn check_idempotent(
        &self,
        request_id: Option<&str>,
        fingerprint: &str,
        agent: &str,
    ) -> Result<Option<Submission>, AgentError> {
        let Some(request_id) = request_id else {
            return Ok(None);
        };
        let Some(existing) = self.inner.store.request(request_id)? else {
            return Ok(None);
        };
        if existing.fingerprint != fingerprint {
            return Err(error(
                ErrorCode::IdempotencyConflict,
                "request_id was already used for a different request",
            ));
        }
        let state = self.inner.state.lock().unwrap();
        let (run_id, state_now) = state
            .tasks
            .get(&existing.task_id)
            .map(|t| (t.run_id.clone(), t.state))
            .unwrap_or((String::new(), TaskState::Queued));
        Ok(Some(Submission {
            task_id: existing.task_id,
            session_id: existing.session_id,
            run_id,
            agent: agent.to_string(),
            state: state_now,
        }))
    }

    pub fn run(&self, request: RunRequest) -> Result<Submission, AgentError> {
        self.run_with_caller(request, None)
    }

    pub fn run_with_caller(
        &self,
        request: RunRequest,
        caller_auth: Option<CallerAuth>,
    ) -> Result<Submission, AgentError> {
        validate_prompt(&request.prompt)?;
        validate_timeout(request.timeout_secs)?;
        validate_request_id(request.request_id.as_deref())?;
        let caller = self.resolve_caller(caller_auth.as_ref())?;
        // 先做调用方权限上限校验（Execute 永远不可用）；目标 Agent 能力随后由
        // resolve_agent 做真实交集。
        policy::effective_permission(request.permission, caller.as_ref(), true, true)?;
        let legacy_depth = request.caller_depth.unwrap_or(0);
        if caller.is_none() && legacy_depth >= MAX_RECURSION_DEPTH {
            return Err(error(
                ErrorCode::RecursionDetected,
                format!(
                    "delegation depth {legacy_depth} reached the limit ({MAX_RECURSION_DEPTH}); refusing recursive agent delegation"
                ),
            ));
        }
        let (profile_id, model, provider, reasoning_effort) = self.resolve_profile_and_identity(
            request.profile.as_deref(),
            &request.agent,
            request.model.as_deref(),
            request.provider.as_deref(),
            request.reasoning_effort.as_deref(),
        )?;
        let fingerprint = fingerprint(&json!({
            "method": "run",
            "agent": request.agent,
            "cwd": request.cwd.to_string_lossy(),
            "prompt": request.prompt,
            "permission": request.permission,
            "workspace_mode": request.workspace_mode,
            "profile": profile_id,
            "model": model,
            "provider": provider,
            "reasoning_effort": reasoning_effort,
            "timeout_secs": request.timeout_secs,
        }));
        let _idempotency_guard = self.inner.idempotency.lock().unwrap();
        if let Some(existing) =
            self.check_idempotent(request.request_id.as_deref(), &fingerprint, &request.agent)?
        {
            return Ok(existing);
        }
        let resolved = self.inner.provider.resolve_agent(
            &request.agent,
            request.permission,
            model.as_deref(),
            provider.as_deref(),
            reasoning_effort.as_deref(),
        )?;
        let manifest_timeout = request.timeout_secs.or_else(|| {
            self.inner
                .provider
                .default_timeout_secs(&resolved.canonical_id)
        });
        let requested_cwd = std::fs::canonicalize(&request.cwd)
            .map_err(|e| AgentError::new(ErrorCode::InvalidRequest, format!("invalid cwd: {e}")))?;
        if !requested_cwd.is_dir() {
            return Err(error(ErrorCode::InvalidRequest, "cwd must be a directory"));
        }
        if let Some(caller) = &caller {
            let caller_cwd = {
                let state = self.inner.state.lock().unwrap();
                state
                    .sessions
                    .get(&caller.session_id)
                    .map(|session| session.record.cwd.clone())
            };
            if let Some(caller_cwd) = caller_cwd {
                let root = std::fs::canonicalize(&caller_cwd).unwrap_or(caller_cwd);
                if !requested_cwd.starts_with(&root) {
                    return Err(error(
                        ErrorCode::WorkspaceDenied,
                        format!(
                            "delegated cwd {} is outside the caller task workspace {}",
                            requested_cwd.display(),
                            root.display()
                        ),
                    ));
                }
            }
        }
        let task_id = id();
        // ---- 预算、血缘、递归与并发上限 ----
        let (root_task_id, parent_task_id, delegation_depth, budget, remaining) =
            if let Some(caller) = &caller {
                let root = caller
                    .root_task_id
                    .clone()
                    .unwrap_or_else(|| caller.task_id.clone());
                let budget = caller
                    .budget
                    .clone()
                    .unwrap_or_else(|| policy::root_budget(None));
                let depth = caller.depth.saturating_add(1);
                if depth > budget.max_depth {
                    return Err(error(
                        ErrorCode::RecursionDetected,
                        format!(
                            "delegation depth {depth} exceeds the root budget max_depth {}",
                            budget.max_depth
                        ),
                    ));
                }
                {
                    let state = self.inner.state.lock().unwrap();
                    let total = state
                        .tasks
                        .values()
                        .filter(|t| t.root_task_id.as_deref() == Some(root.as_str()))
                        .count() as u32;
                    if total >= budget.max_total_tasks {
                        return Err(error(
                            ErrorCode::BudgetExceeded,
                            format!(
                                "root task budget exhausted: {total}/{} tasks",
                                budget.max_total_tasks
                            ),
                        ));
                    }
                    let children = state
                        .tasks
                        .values()
                        .filter(|t| t.parent_task_id.as_deref() == Some(caller.task_id.as_str()))
                        .count() as u32;
                    if children >= budget.max_children {
                        return Err(error(
                            ErrorCode::BudgetExceeded,
                            format!(
                                "task child budget exhausted: {children}/{} children",
                                budget.max_children
                            ),
                        ));
                    }
                }
                let remaining = policy::remaining_root_seconds(&budget)?;
                (
                    Some(root),
                    Some(caller.task_id.clone()),
                    depth,
                    budget,
                    remaining,
                )
            } else {
                let budget = policy::root_budget(request.budget.as_ref());
                let remaining = policy::remaining_root_seconds(&budget)?;
                (Some(task_id.clone()), None, legacy_depth, budget, remaining)
            };
        let effective_timeout = match (manifest_timeout, remaining) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (None, Some(b)) => Some(b),
            (a, None) => a,
        };
        // ---- 工作区：当前目录或隔离 Git Worktree ----
        let (cwd, workspace_mode, worktree_path, worktree_branch, base_commit, base_tree) =
            match request.workspace_mode {
                WorkspaceMode::IsolatedWorktree => {
                    if request.permission != PermissionMode::WorkspaceWrite {
                        return Err(error(
                            ErrorCode::InvalidRequest,
                            "isolated_worktree requires permission = workspace_write",
                        ));
                    }
                    let repo = workspace::repo_root(&requested_cwd)?;
                    let worktrees_dir = self.inner.data_dir.join("worktrees");
                    let (wt_path, branch, base) =
                        workspace::create_worktree(&repo, &worktrees_dir, &task_id)?;
                    let base_tree = workspace::git_stdout(&wt_path, &["rev-parse", "HEAD^{tree}"])
                        .ok()
                        .map(|s| s.trim().to_string());
                    (
                        wt_path.clone(),
                        WorkspaceMode::IsolatedWorktree,
                        Some(wt_path.to_string_lossy().to_string()),
                        Some(branch),
                        Some(base),
                        base_tree,
                    )
                }
                WorkspaceMode::Current => {
                    let identity = workspace::detect_identity(&requested_cwd);
                    (
                        requested_cwd,
                        WorkspaceMode::Current,
                        None,
                        None,
                        identity.base_commit,
                        identity.base_tree,
                    )
                }
            };
        let identity = workspace::detect_identity(&cwd);
        let workspace_id = identity.workspace_id.clone();
        let lease_mode = if request.permission == PermissionMode::ReadOnly {
            "shared_read"
        } else if workspace_mode == WorkspaceMode::IsolatedWorktree {
            "isolated_worktree"
        } else {
            "exclusive_write"
        };
        let lease = self.acquire_lease(
            &workspace_id,
            &cwd,
            lease_mode,
            &task_id,
            root_task_id.as_deref(),
            worktree_path.clone(),
            worktree_branch.clone(),
        )?;
        let session_id = id();
        if self.inner.state.lock().unwrap().rejects_work() {
            let _ = self.release_lease_by_id(&lease.lease_id);
            return Err(error(ErrorCode::Closed, "service is shut down"));
        }
        // 先落库再改内存：持久化失败时不能返回一个只在内存里存在的 Session。
        let session_record = SessionRecord {
            session_id: session_id.clone(),
            agent: resolved.canonical_id.clone(),
            cwd: cwd.clone(),
            permission: request.permission,
            thread_id: None,
            active_task_id: None,
            task_ids: vec![],
            created_at: now(),
            installation_id: resolved.installation_id.clone(),
            adapter_id: Some(resolved.adapter_id.clone()),
            profile_id: profile_id.clone(),
            workspace_id: Some(workspace_id.clone()),
            workspace_mode,
            ..Default::default()
        };
        if let Err(e) = self.inner.store.upsert_session(&session_record) {
            let _ = self.release_lease_by_id(&lease.lease_id);
            return Err(e);
        }
        let mut state = self.inner.state.lock().unwrap();
        if state.rejects_work() {
            drop(state);
            let _ = self.release_lease_by_id(&lease.lease_id);
            return Err(error(ErrorCode::Closed, "service is shut down"));
        }
        state.sessions.insert(
            session_id.clone(),
            Session {
                record: session_record,
                adapter: None,
                cleanup_error: None,
            },
        );
        state.leases.insert(lease.lease_id.clone(), lease.clone());
        let identity_record = identity_record(
            model.as_deref(),
            provider.as_deref(),
            reasoning_effort.as_deref(),
            profile_id.as_deref(),
            model.as_deref(),
            provider.as_deref(),
            reasoning_effort.as_deref(),
        );
        let caller_token = uuid::Uuid::new_v4().simple().to_string();
        let submission = self.submit(
            &mut state,
            session_id.clone(),
            request.prompt,
            effective_timeout,
            SubmitMeta {
                agent: resolved.canonical_id.clone(),
                profile_id,
                model,
                provider,
                reasoning_effort,
                request_id: request.request_id.clone(),
                caller: request.caller.clone(),
                caller_depth: Some(delegation_depth),
                identity: Some(identity_record),
                fingerprint: Some(fingerprint),
                task_id: Some(task_id),
                permission: request.permission,
                root_task_id,
                parent_task_id,
                delegation_depth,
                workspace_id: Some(workspace_id),
                workspace_mode,
                worktree_path,
                worktree_branch,
                base_commit,
                base_tree,
                budget: Some(budget),
                caller_token: Some(caller_token),
                lease_id: Some(lease.lease_id.clone()),
            },
        )?;
        let created_task = state.tasks[&submission.task_id].clone();
        let _ = append_event_locked(
            &self.inner,
            &mut state,
            &created_task,
            "session.created",
            json!({
                "agent": resolved.canonical_id,
                "adapter": resolved.adapter_id,
                "installation_id": resolved.installation_id,
                "profile_id": created_task.profile_id,
            }),
        );
        let _ = append_event_locked(
            &self.inner,
            &mut state,
            &created_task,
            "workspace.leased",
            json!({
                "lease_id": lease.lease_id,
                "workspace_id": lease.workspace_id,
                "mode": lease.mode,
                "worktree_path": lease.worktree_path,
                "branch": lease.branch,
            }),
        );
        let _ = append_event_locked(
            &self.inner,
            &mut state,
            &created_task,
            "task.created",
            json!({
                "agent": resolved.canonical_id,
                "permission": request.permission.as_str(),
                "workspace_mode": workspace_mode.as_str(),
                "parent_task_id": created_task.parent_task_id,
                "delegation_depth": delegation_depth,
            }),
        );
        bump(&self.inner);
        Ok(submission)
    }

    pub fn continue_session(&self, request: ContinueRequest) -> Result<Submission, AgentError> {
        self.continue_with_caller(request, None)
    }

    pub fn continue_with_caller(
        &self,
        request: ContinueRequest,
        caller_auth: Option<CallerAuth>,
    ) -> Result<Submission, AgentError> {
        validate_prompt(&request.prompt)?;
        validate_timeout(request.timeout_secs)?;
        validate_request_id(request.request_id.as_deref())?;
        let caller = self.resolve_caller(caller_auth.as_ref())?;
        let legacy_depth = request.caller_depth.unwrap_or(0);
        if caller.is_none() && legacy_depth >= MAX_RECURSION_DEPTH {
            return Err(error(
                ErrorCode::RecursionDetected,
                format!(
                    "delegation depth {legacy_depth} reached the limit ({MAX_RECURSION_DEPTH})"
                ),
            ));
        }
        let fingerprint = fingerprint(&json!({
            "method": "continue",
            "session_id": request.session_id,
            "prompt": request.prompt,
            "timeout_secs": request.timeout_secs,
            "permission": request.permission,
        }));
        let _idempotency_guard = self.inner.idempotency.lock().unwrap();
        if let Some(existing) =
            self.check_idempotent(request.request_id.as_deref(), &fingerprint, "")?
        {
            return Ok(existing);
        }
        let task_id = id();
        let mut state = self.inner.state.lock().unwrap();
        if state.rejects_work() {
            return Err(error(ErrorCode::Closed, "service is shut down"));
        }
        let session = state
            .sessions
            .get(&request.session_id)
            .ok_or_else(|| error(ErrorCode::SessionNotFound, "session not found"))?;
        if let Some(err) = &session.cleanup_error {
            return Err(err.clone());
        }
        if session.record.active_task_id.is_some() {
            return Err(error(ErrorCode::Busy, "session already has an active task"));
        }
        // 工作区一致性：持久化目录必须仍然存在且规范化后与记录一致。
        let stored_cwd = session.record.cwd.clone();
        let actual = std::fs::canonicalize(&stored_cwd).map_err(|_| {
            error(
                ErrorCode::WorkspaceDenied,
                "session workspace no longer exists; refusing to continue in a different directory",
            )
        })?;
        if actual != stored_cwd {
            return Err(error(
                ErrorCode::SessionMismatch,
                "session workspace path changed (symlink retarget or move); refusing to continue",
            ));
        }
        let session_permission = session.record.permission;
        let session_workspace_id = session.record.workspace_id.clone();
        let session_workspace_mode = session.record.workspace_mode;
        let effective_permission = policy::continuation_permission(
            request.permission,
            session_permission,
            caller.as_ref(),
        )?;
        let stored_agent = session.record.agent.clone();
        let canonical = self
            .inner
            .provider
            .canonical_id(&stored_agent)
            .ok_or_else(|| error(ErrorCode::UnknownAgent, "session agent is not registered"))?;
        let session_identity = state.sessions.get(&request.session_id).map(|s| {
            (
                s.record.model.clone(),
                s.record.provider.clone(),
                s.record.reasoning_effort.clone(),
                s.record.profile_id.clone(),
            )
        });
        let (mut sess_model, mut sess_provider, mut sess_effort, mut sess_profile) =
            session_identity.unwrap_or((None, None, None, None));
        // 旧版本创建的 Session 没有记录身份：从该 Session 最近一次显式配置的任务继承。
        if sess_model.is_none() && sess_provider.is_none() && sess_effort.is_none() {
            let latest = state
                .tasks
                .values()
                .filter(|t| t.session_id == request.session_id)
                .max_by(|a, b| a.created_at.cmp(&b.created_at));
            if let Some(task) = latest {
                sess_model = task.model.clone();
                sess_provider = task.provider.clone();
                sess_effort = task.reasoning_effort.clone();
                if sess_profile.is_none() {
                    sess_profile = task.profile_id.clone();
                }
            }
        }
        // 续跑时重新核实当前有效权限与目标能力（权限收紧时必须拒绝或降级）。
        let resolved = self.inner.provider.resolve_agent(
            &canonical,
            effective_permission,
            sess_model.as_deref(),
            sess_provider.as_deref(),
            sess_effort.as_deref(),
        )?;
        if !resolved.descriptor.supports_continuation {
            return Err(error(
                ErrorCode::UnsupportedCapability,
                "agent does not support continuation",
            ));
        }
        let manifest_timeout = request.timeout_secs.or_else(|| {
            self.inner
                .provider
                .default_timeout_secs(&resolved.canonical_id)
        });
        // ---- 预算、血缘 ----
        let (root_task_id, parent_task_id, delegation_depth, budget, remaining) =
            if let Some(caller) = &caller {
                let root = caller
                    .root_task_id
                    .clone()
                    .unwrap_or_else(|| caller.task_id.clone());
                let budget = caller
                    .budget
                    .clone()
                    .unwrap_or_else(|| policy::root_budget(None));
                let depth = caller.depth.saturating_add(1);
                if depth > budget.max_depth {
                    return Err(error(
                        ErrorCode::RecursionDetected,
                        format!(
                            "delegation depth {depth} exceeds the root budget max_depth {}",
                            budget.max_depth
                        ),
                    ));
                }
                let total = state
                    .tasks
                    .values()
                    .filter(|t| t.root_task_id.as_deref() == Some(root.as_str()))
                    .count() as u32;
                if total >= budget.max_total_tasks {
                    return Err(error(
                        ErrorCode::BudgetExceeded,
                        format!(
                            "root task budget exhausted: {total}/{} tasks",
                            budget.max_total_tasks
                        ),
                    ));
                }
                let children = state
                    .tasks
                    .values()
                    .filter(|t| t.parent_task_id.as_deref() == Some(caller.task_id.as_str()))
                    .count() as u32;
                if children >= budget.max_children {
                    return Err(error(
                        ErrorCode::BudgetExceeded,
                        format!(
                            "task child budget exhausted: {children}/{} children",
                            budget.max_children
                        ),
                    ));
                }
                let remaining = policy::remaining_root_seconds(&budget)?;
                (
                    Some(root),
                    Some(caller.task_id.clone()),
                    depth,
                    budget,
                    remaining,
                )
            } else {
                let budget = policy::root_budget(None);
                let remaining = policy::remaining_root_seconds(&budget)?;
                (Some(task_id.clone()), None, legacy_depth, budget, remaining)
            };
        let effective_timeout = match (manifest_timeout, remaining) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (None, Some(b)) => Some(b),
            (a, None) => a,
        };
        // 旧会话里的别名 ID 在续跑时收敛为规范 ID（不丢失历史）。
        if stored_agent != canonical {
            let session = state.sessions.get_mut(&request.session_id).unwrap();
            session.record.agent = canonical.clone();
            let record = session.record.clone();
            self.inner.store.upsert_session(&record)?;
        }
        // ---- 工作区 Lease（续跑重新申请；父任务持有同一写 Lease 时拒绝以防死锁）----
        let identity = workspace::detect_identity(&stored_cwd);
        let workspace_id = session_workspace_id
            .clone()
            .unwrap_or_else(|| identity.workspace_id.clone());
        let lease_mode = if effective_permission == PermissionMode::ReadOnly {
            "shared_read"
        } else if session_workspace_mode == WorkspaceMode::IsolatedWorktree {
            "isolated_worktree"
        } else {
            "exclusive_write"
        };
        let worktree_path = (session_workspace_mode == WorkspaceMode::IsolatedWorktree)
            .then(|| stored_cwd.to_string_lossy().to_string());
        let latest_worktree = state
            .tasks
            .values()
            .filter(|t| t.session_id == request.session_id && t.base_commit.is_some())
            .max_by(|a, b| a.created_at.cmp(&b.created_at))
            .cloned();
        let worktree_branch = latest_worktree
            .as_ref()
            .and_then(|t| t.worktree_branch.clone())
            .or_else(|| {
                (session_workspace_mode == WorkspaceMode::IsolatedWorktree)
                    .then(|| identity.branch.clone())
                    .flatten()
            });
        let base_commit = latest_worktree
            .as_ref()
            .and_then(|t| t.base_commit.clone())
            .or_else(|| identity.base_commit.clone());
        let base_tree = latest_worktree
            .as_ref()
            .and_then(|t| t.base_tree.clone())
            .or_else(|| identity.base_tree.clone());
        let lease = {
            // acquire_lease 需要 state 锁之外的状态检查；释放锁后重新获取以避免死锁。
            drop(state);
            self.acquire_lease(
                &workspace_id,
                &stored_cwd,
                lease_mode,
                &task_id,
                root_task_id.as_deref(),
                worktree_path.clone(),
                worktree_branch.clone(),
            )?
        };
        let mut state = self.inner.state.lock().unwrap();
        if state.rejects_work() {
            drop(state);
            let _ = self.release_lease_by_id(&lease.lease_id);
            return Err(error(ErrorCode::Closed, "service is shut down"));
        }
        // 重新检查 Session 在释放锁期间没有被并发占用。
        if state
            .sessions
            .get(&request.session_id)
            .is_some_and(|s| s.record.active_task_id.is_some())
        {
            drop(state);
            let _ = self.release_lease_by_id(&lease.lease_id);
            return Err(error(ErrorCode::Busy, "session already has an active task"));
        }
        state.leases.insert(lease.lease_id.clone(), lease.clone());
        let identity_record = identity_record(
            sess_model.as_deref(),
            sess_provider.as_deref(),
            sess_effort.as_deref(),
            sess_profile.as_deref(),
            sess_model.as_deref(),
            sess_provider.as_deref(),
            sess_effort.as_deref(),
        );
        let profile_id = sess_profile.clone();
        let caller_token = uuid::Uuid::new_v4().simple().to_string();
        let submission = self.submit(
            &mut state,
            request.session_id.clone(),
            request.prompt,
            effective_timeout,
            SubmitMeta {
                agent: canonical,
                profile_id,
                model: sess_model.clone(),
                provider: sess_provider.clone(),
                reasoning_effort: sess_effort.clone(),
                request_id: request.request_id.clone(),
                caller: request.caller.clone(),
                caller_depth: Some(delegation_depth),
                identity: Some(identity_record),
                fingerprint: Some(fingerprint),
                task_id: Some(task_id),
                permission: effective_permission,
                root_task_id,
                parent_task_id,
                delegation_depth,
                workspace_id: Some(workspace_id),
                workspace_mode: session_workspace_mode,
                worktree_path,
                worktree_branch,
                base_commit,
                base_tree,
                budget: Some(budget),
                caller_token: Some(caller_token),
                lease_id: Some(lease.lease_id.clone()),
            },
        )?;
        let created_task = state.tasks[&submission.task_id].clone();
        let _ = append_event_locked(
            &self.inner,
            &mut state,
            &created_task,
            "workspace.leased",
            json!({
                "lease_id": lease.lease_id,
                "workspace_id": lease.workspace_id,
                "mode": lease.mode,
                "continued": true,
            }),
        );
        let _ = append_event_locked(
            &self.inner,
            &mut state,
            &created_task,
            "task.created",
            json!({"continued": true, "permission": effective_permission.as_str()}),
        );
        bump(&self.inner);
        Ok(submission)
    }

    fn submit(
        &self,
        state: &mut State,
        session_id: String,
        prompt: String,
        timeout_secs: Option<u64>,
        meta: SubmitMeta,
    ) -> Result<Submission, AgentError> {
        submit_internal(&self.inner, state, session_id, prompt, timeout_secs, meta)
    }

    pub fn status(&self, task_id: &str) -> Result<TaskRecord, AgentError> {
        let state = self.inner.state.lock().unwrap();
        if let Some(error) = state.persistence_errors.get(task_id) {
            return Err(error.clone());
        }
        state
            .tasks
            .get(task_id)
            .cloned()
            .ok_or_else(|| error(ErrorCode::TaskNotFound, "task not found"))
    }
    /// 任务列表。落库失败的任务仍按库里确认过的状态列出，错误换成落库错误。
    pub fn tasks(&self, query: &TaskQuery) -> TaskPage {
        let state = self.inner.state.lock().unwrap();
        let summaries = state.tasks.values().map(|task| {
            let agent = state
                .sessions
                .get(&task.session_id)
                .map(|session| session.record.agent.as_str())
                .unwrap_or_default();
            let mut summary = TaskSummary::new(task, agent);
            if let Some(error) = state.persistence_errors.get(&task.task_id) {
                summary.error = Some(error.clone());
            }
            summary
        });
        page_tasks(summaries, query)
    }
    /// 当前未终态的任务 ID（服务生命周期决策用，不对外定义新状态）。
    pub fn running_task_ids(&self) -> Result<Vec<String>, AgentError> {
        let mut ids = unfinished(&self.inner.state.lock().unwrap());
        ids.sort();
        Ok(ids)
    }
    /// 会话列表（按创建时间倒序，供 CLI `agent sessions list` 与 Desktop 使用）。
    pub fn sessions(&self) -> Vec<SessionRecord> {
        let state = self.inner.state.lock().unwrap();
        let mut sessions: Vec<SessionRecord> = state
            .sessions
            .values()
            .map(|session| session.record.clone())
            .collect();
        sessions.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        sessions
    }

    pub fn session(&self, session_id: &str) -> Result<SessionRecord, AgentError> {
        self.inner
            .state
            .lock()
            .unwrap()
            .sessions
            .get(session_id)
            .map(|s| s.record.clone())
            .ok_or_else(|| error(ErrorCode::SessionNotFound, "session not found"))
    }

    /// 有界等待：事件驱动（watch 通知），绝不轮询数据库；等待超时不取消底层任务。
    pub async fn wait(&self, request: WaitRequest) -> Result<WaitResponse, AgentError> {
        let wait_secs = request.wait_secs.unwrap_or(30).min(MAX_WAIT_SECS);
        let mut rx = self.inner.changes.subscribe();
        let (initial_rev, initial_state, initial_seq) = {
            let state = self.inner.state.lock().unwrap();
            if !state.tasks.contains_key(&request.task_id) {
                return Err(error(ErrorCode::TaskNotFound, "task not found"));
            }
            let task = state.tasks[&request.task_id].clone();
            (
                *rx.borrow(),
                task.state,
                *state.event_seq.get(&request.task_id).unwrap_or(&0),
            )
        };
        let mut last_seq = initial_seq;
        let mut changed = false;
        let terminal = initial_state.is_terminal();
        if terminal || wait_secs == 0 {
            return Ok(WaitResponse {
                task_id: request.task_id,
                state: initial_state,
                terminal,
                changed: false,
                state_changed: false,
                last_seq,
                wait_timed_out: false,
            });
        }
        let deadline = tokio::time::Instant::now() + Duration::from_secs(wait_secs);
        loop {
            let (state_now, task_now, seq_now) = {
                let state = self.inner.state.lock().unwrap();
                let task = state
                    .tasks
                    .get(&request.task_id)
                    .cloned()
                    .ok_or_else(|| error(ErrorCode::TaskNotFound, "task not found"))?;
                (
                    task.state,
                    task,
                    *state.event_seq.get(&request.task_id).unwrap_or(&0),
                )
            };
            let rev_now = *rx.borrow();
            if rev_now != initial_rev {
                changed = true;
            }
            last_seq = seq_now;
            if state_now.is_terminal() {
                return Ok(WaitResponse {
                    task_id: request.task_id,
                    state: state_now,
                    terminal: true,
                    changed,
                    state_changed: state_now != initial_state,
                    last_seq,
                    wait_timed_out: false,
                });
            }
            if request.return_on_progress && changed {
                return Ok(WaitResponse {
                    task_id: request.task_id,
                    state: state_now,
                    terminal: false,
                    changed: true,
                    state_changed: state_now != initial_state,
                    last_seq,
                    wait_timed_out: false,
                });
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                let _ = task_now;
                return Ok(WaitResponse {
                    task_id: request.task_id,
                    state: state_now,
                    terminal: false,
                    changed,
                    state_changed: state_now != initial_state,
                    last_seq,
                    wait_timed_out: true,
                });
            }
            tokio::select! {
                result = rx.changed() => {
                    if result.is_err() {
                        break;
                    }
                }
                _ = tokio::time::sleep(remaining) => {}
            }
        }
        Err(error(ErrorCode::Closed, "service state closed"))
    }

    /// 增量事件读取（可按 Cursor 重放）。`wait_ms` 有界等待新事件。
    pub async fn events(&self, query: EventsQuery) -> Result<EventsPage, AgentError> {
        let limit = query
            .limit
            .unwrap_or(DEFAULT_EVENT_PAGE)
            .clamp(1, MAX_EVENT_PAGE) as usize;
        let wait_ms = query.wait_ms.unwrap_or(0).min(MAX_EVENTS_WAIT_MS);
        let mut rx = self.inner.changes.subscribe();
        let (terminal, _) = {
            let state = self.inner.state.lock().unwrap();
            let task = state
                .tasks
                .get(&query.task_id)
                .ok_or_else(|| error(ErrorCode::TaskNotFound, "task not found"))?;
            (task.state.is_terminal(), ())
        };
        let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
        loop {
            let mut events = self
                .inner
                .store
                .events(&query.task_id, query.after_seq, limit + 1)?;
            if !query.types.is_empty() {
                events.retain(|event| query.types.contains(&event.kind));
            }
            let has_more = events.len() > limit;
            events.truncate(limit);
            let next_seq = events.last().map(|e| e.seq).unwrap_or(query.after_seq);
            let terminal_now = {
                let state = self.inner.state.lock().unwrap();
                state
                    .tasks
                    .get(&query.task_id)
                    .is_some_and(|task| task.state.is_terminal())
            };
            if !events.is_empty() || terminal || terminal_now || wait_ms == 0 {
                return Ok(EventsPage {
                    task_id: query.task_id,
                    events,
                    next_seq,
                    has_more,
                    terminal: terminal_now,
                });
            }
            let remaining = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remaining.is_zero() {
                return Ok(EventsPage {
                    task_id: query.task_id,
                    events: Vec::new(),
                    next_seq: query.after_seq,
                    has_more: false,
                    terminal: terminal_now,
                });
            }
            tokio::select! {
                result = rx.changed() => {
                    if result.is_err() {
                        break;
                    }
                }
                _ = tokio::time::sleep(remaining) => {}
            }
        }
        Ok(EventsPage {
            task_id: query.task_id,
            events: Vec::new(),
            next_seq: query.after_seq,
            has_more: false,
            terminal: true,
        })
    }

    /// Sending an interrupt only sets cancel_requested. The adapter's terminal
    /// event remains authoritative, including completion racing with cancellation.
    pub async fn cancel(&self, task_id: &str) -> Result<TaskRecord, AgentError> {
        self.cancel_with_caller(task_id, None).await
    }

    pub async fn cancel_with_caller(
        &self,
        task_id: &str,
        caller_auth: Option<CallerAuth>,
    ) -> Result<TaskRecord, AgentError> {
        let caller = self.resolve_caller(caller_auth.as_ref())?;
        if let Some(caller) = &caller {
            let state = self.inner.state.lock().unwrap();
            if !caller_can_control(&state, caller, task_id) {
                return Err(error(
                    ErrorCode::PermissionDenied,
                    "caller task scoped token can only cancel its own task or descendants",
                ));
            }
        }
        let interrupts = {
            let mut state = self.inner.state.lock().unwrap();
            let root_task = state
                .tasks
                .get(task_id)
                .cloned()
                .ok_or_else(|| error(ErrorCode::TaskNotFound, "task not found"))?;
            if root_task.state.is_terminal() {
                return Ok(root_task);
            }
            // 收集任务及其全部后代（父子任务取消传播）。
            let mut ids = vec![task_id.to_string()];
            loop {
                let mut added = false;
                for task in state.tasks.values() {
                    if !ids.contains(&task.task_id)
                        && task
                            .parent_task_id
                            .as_ref()
                            .is_some_and(|parent| ids.contains(parent))
                    {
                        ids.push(task.task_id.clone());
                        added = true;
                    }
                }
                if !added {
                    break;
                }
            }
            let mut interrupts = Vec::new();
            for id in ids {
                let Some(task) = state.tasks.get(&id).cloned() else {
                    continue;
                };
                if task.state.is_terminal() {
                    continue;
                }
                let mut updated = task.clone();
                updated.cancel_requested = true;
                self.inner.store.update_task(&updated)?;
                state.tasks.insert(id.clone(), updated.clone());
                // 相关未决审批一并失效。
                let pending: Vec<String> = state
                    .approvals
                    .values()
                    .filter(|approval| approval.task_id == id && approval.status.is_pending())
                    .map(|approval| approval.approval_id.clone())
                    .collect();
                for approval_id in pending {
                    if let Some(mut approval) = state.approvals.get(&approval_id).cloned() {
                        approval.status = ApprovalStatus::Cancelled;
                        approval.decided_at = Some(now());
                        approval.decided_by = Some("system".into());
                        let _ = self.inner.store.save_approval(&approval);
                        state.approvals.insert(approval_id, approval);
                    }
                }
                let not_started = !state.initializing.contains(&id);
                if updated.state == TaskState::Queued && not_started {
                    finish(
                        &self.inner,
                        &mut state,
                        &id,
                        TaskState::Cancelled,
                        None,
                        None,
                    )?;
                } else {
                    let live = state
                        .adapter_turns
                        .get(&id)
                        .cloned()
                        .or_else(|| updated.thread_id.clone().zip(updated.turn_id.clone()));
                    if let Some((thread, turn)) = live {
                        if let Some(adapter) = state
                            .sessions
                            .get(&updated.session_id)
                            .and_then(|session| session.adapter.clone())
                        {
                            interrupts.push((adapter, thread, turn));
                        }
                    }
                }
            }
            bump(&self.inner);
            interrupts
        };
        let mut first_error: Option<AgentError> = None;
        for (adapter, thread, turn) in interrupts {
            // Detach interrupt delivery from this request future: if the caller
            // disconnects or times out, the adapter must still receive cancel.
            let (done_tx, done_rx) = tokio::sync::oneshot::channel();
            tokio::spawn(async move {
                let result = adapter.interrupt(&thread, &turn).await;
                let _ = done_tx.send(result);
            });
            match done_rx.await {
                Ok(Err(e)) => {
                    if first_error.is_none() {
                        first_error = Some(e);
                    }
                }
                Ok(Ok(())) => {}
                Err(_) => {
                    if first_error.is_none() {
                        first_error = Some(error(
                            ErrorCode::Adapter,
                            "adapter interrupt task ended unexpectedly",
                        ));
                    }
                }
            }
        }
        let status = self.status(task_id)?;
        if let Some(e) = first_error {
            if !status.state.is_terminal() {
                return Err(e);
            }
        }
        Ok(status)
    }
    // ------------------------------------------------------------ R1 工作区 Lease

    fn acquire_lease(
        &self,
        workspace_id: &str,
        cwd: &Path,
        mode: &str,
        task_id: &str,
        root_task_id: Option<&str>,
        worktree_path: Option<String>,
        branch: Option<String>,
    ) -> Result<WorkspaceLeaseRecord, AgentError> {
        let mut state = self.inner.state.lock().unwrap();
        // 已终态任务的残留活动 Lease 先释放（不根据超时判断运行中写任务失效）。
        let stale: Vec<String> = state
            .leases
            .values()
            .filter(|lease| {
                lease.state == "active"
                    && lease.owner_task_id != task_id
                    && state
                        .tasks
                        .get(&lease.owner_task_id)
                        .is_none_or(|task| task.state.is_terminal())
            })
            .map(|lease| lease.lease_id.clone())
            .collect();
        for lease_id in stale {
            if let Some(mut lease) = state.leases.get(&lease_id).cloned() {
                lease.state = "released".into();
                let _ = self.inner.store.save_lease(&lease);
                state.leases.insert(lease_id, lease);
            }
        }
        if mode != "shared_read" {
            if let Some(holder) = state
                .leases
                .values()
                .find(|lease| {
                    lease.state == "active"
                        && lease.workspace_id == workspace_id
                        && lease.mode != "shared_read"
                        && lease.owner_task_id != task_id
                })
                .cloned()
            {
                return Err(error(
                    ErrorCode::WorkspaceBusy,
                    format!(
                        "workspace {} already has an active write lease held by task {} (mode {}); use workspace_mode=isolated_worktree, wait for it to finish, or read-only",
                        cwd.display(),
                        holder.owner_task_id,
                        holder.mode
                    ),
                ));
            }
        }
        let created = now();
        let expires_at = (chrono::Utc::now() + chrono::Duration::seconds(3600)).to_rfc3339();
        let lease = WorkspaceLeaseRecord {
            lease_id: id(),
            workspace_id: workspace_id.to_string(),
            canonical_path: cwd.to_string_lossy().to_string(),
            mode: mode.to_string(),
            owner_task_id: task_id.to_string(),
            root_task_id: root_task_id.map(str::to_string),
            worktree_path,
            branch,
            created_at: created.clone(),
            renewed_at: created,
            expires_at,
            state: "active".into(),
        };
        self.inner.store.save_lease(&lease)?;
        state.leases.insert(lease.lease_id.clone(), lease.clone());
        Ok(lease)
    }

    fn release_lease_by_id(&self, lease_id: &str) -> Result<(), AgentError> {
        let snapshot = {
            let mut state = self.inner.state.lock().unwrap();
            let Some(lease) = state.leases.get_mut(lease_id) else {
                return Ok(());
            };
            lease.state = "released".into();
            lease.clone()
        };
        self.inner.store.save_lease(&snapshot)
    }

    // ------------------------------------------------------------ R1 运行中控制

    pub async fn steer(
        &self,
        request: SteerRequest,
        caller_auth: Option<CallerAuth>,
    ) -> Result<SteerResponse, AgentError> {
        validate_prompt(&request.prompt)?;
        validate_request_id(request.request_id.as_deref())?;
        let caller = self.resolve_caller(caller_auth.as_ref())?;
        if let Some(caller) = &caller {
            let state = self.inner.state.lock().unwrap();
            if !caller_can_control(&state, caller, &request.task_id) {
                return Err(error(
                    ErrorCode::PermissionDenied,
                    "caller task scoped token can only steer its own task or descendants",
                ));
            }
        }
        let (task, adapter_turn, caps_steer) = {
            let state = self.inner.state.lock().unwrap();
            let task = state
                .tasks
                .get(&request.task_id)
                .cloned()
                .ok_or_else(|| error(ErrorCode::TaskNotFound, "task not found"))?;
            if task.state.is_terminal() {
                return Err(error(
                    ErrorCode::InvalidRequest,
                    "task is not running; use agent_continue on its session for follow-up work",
                ));
            }
            let session = state
                .sessions
                .get(&task.session_id)
                .ok_or_else(|| error(ErrorCode::SessionNotFound, "session not found"))?;
            let caps_steer = self
                .inner
                .provider
                .list()
                .into_iter()
                .find(|d| d.id == session.record.agent)
                .map(|d| d.capabilities.steer)
                .unwrap_or(false);
            let live = state
                .adapter_turns
                .get(&request.task_id)
                .cloned()
                .or_else(|| task.thread_id.clone().zip(task.turn_id.clone()));
            let adapter = session.adapter.clone();
            (
                task,
                live.zip(adapter)
                    .map(|((thread, turn), adapter)| (adapter, thread, turn)),
                caps_steer,
            )
        };
        let control_id = id();
        let created = now();
        let want_native = matches!(request.mode, SteerMode::Auto | SteerMode::Steer);
        if want_native {
            if caps_steer && task.state == TaskState::Running {
                if let Some((adapter, thread, turn)) = adapter_turn {
                    match adapter.steer(&thread, &turn, &request.prompt).await {
                        Ok(()) => {
                            let _ = self.record_control(
                                &task,
                                &control_id,
                                "steer",
                                "queued",
                                &request.prompt,
                                &created,
                            )?;
                            let _ = append_event_locked(
                                &self.inner,
                                &mut self.inner.state.lock().unwrap(),
                                &task,
                                "control.steer",
                                json!({
                                    "control_id": control_id,
                                    "status": "queued",
                                    "native_steer": true,
                                    "message": "native steer was accepted by the agent; delivery occurs before the next model call and is not yet proven",
                                }),
                            );
                            bump(&self.inner);
                            return Ok(SteerResponse {
                                control_id,
                                task_id: task.task_id.clone(),
                                status: SteerStatus::Queued,
                                native_steer: true,
                                message: "native steer queued by the agent (delivery pending)"
                                    .into(),
                                queued_followups: count_queued_followups(
                                    &self.inner,
                                    &task.session_id,
                                ),
                            });
                        }
                        Err(e) if e.code == ErrorCode::UnsupportedCapability => {
                            // 当前 Turn 已不可 steer 或 Agent 实测不支持 → 进入下面的队列/拒绝路径。
                        }
                        Err(e) => {
                            let _ = self.record_control(
                                &task,
                                &control_id,
                                "steer",
                                "rejected",
                                &request.prompt,
                                &created,
                            );
                            return Err(e);
                        }
                    }
                }
            }
            if request.mode == SteerMode::Steer {
                let _ = self.record_control(
                    &task,
                    &control_id,
                    "steer",
                    "rejected",
                    &request.prompt,
                    &created,
                );
                return Err(error(
                    ErrorCode::UnsupportedCapability,
                    "agent does not support native in-turn steer (or the turn is not actively steerable); use mode=follow_up to queue the instruction for the next turn in the same native session",
                ));
            }
        }
        // Follow-up 队列：当前 Turn 结束后在同一原生 Session 执行下一条输入。
        {
            let mut state = self.inner.state.lock().unwrap();
            let Some(current) = state.tasks.get(&task.task_id).cloned() else {
                return Err(error(ErrorCode::TaskNotFound, "task not found"));
            };
            if current.state.is_terminal() {
                return Err(error(
                    ErrorCode::InvalidRequest,
                    "task finished before the follow-up could be queued; use agent_continue",
                ));
            }
            let control = ControlRecord {
                control_id: control_id.clone(),
                task_id: task.task_id.clone(),
                session_id: task.session_id.clone(),
                mode: "follow_up".into(),
                status: "queued".into(),
                prompt: request.prompt.clone(),
                created_at: created.clone(),
                updated_at: created.clone(),
            };
            self.inner.store.save_control(&control)?;
            state.controls.insert(control_id.clone(), control);
            let _ = append_event_locked(
                &self.inner,
                &mut state,
                &current,
                "control.follow_up_queued",
                json!({
                    "control_id": control_id,
                    "status": "queued",
                    "message": "queued for the next turn in the same native session after the current turn finishes",
                }),
            );
            bump(&self.inner);
        }
        Ok(SteerResponse {
            control_id,
            task_id: task.task_id.clone(),
            status: SteerStatus::Queued,
            native_steer: false,
            message: "follow-up queued for the next turn in the same native session (runs after the current turn finishes)".into(),
            queued_followups: count_queued_followups(&self.inner, &task.session_id),
        })
    }

    fn record_control(
        &self,
        task: &TaskRecord,
        control_id: &str,
        mode: &str,
        status: &str,
        prompt: &str,
        created: &str,
    ) -> Result<SteerResponse, AgentError> {
        let control = ControlRecord {
            control_id: control_id.to_string(),
            task_id: task.task_id.clone(),
            session_id: task.session_id.clone(),
            mode: mode.to_string(),
            status: status.to_string(),
            prompt: prompt.to_string(),
            created_at: created.to_string(),
            updated_at: now(),
        };
        self.inner.store.save_control(&control)?;
        {
            let mut state = self.inner.state.lock().unwrap();
            state.controls.insert(control_id.to_string(), control);
            bump(&self.inner);
        }
        Ok(SteerResponse {
            control_id: control_id.to_string(),
            task_id: task.task_id.clone(),
            status: SteerStatus::Queued,
            native_steer: mode == "steer",
            message: String::new(),
            queued_followups: count_queued_followups(&self.inner, &task.session_id),
        })
    }

    // ------------------------------------------------------------ R1 审批

    pub fn approvals(&self, query: &ApprovalListQuery) -> Vec<ApprovalRequestRecord> {
        let state = self.inner.state.lock().unwrap();
        let mut records: Vec<ApprovalRequestRecord> = state
            .approvals
            .values()
            .filter(|record| {
                query
                    .task_id
                    .as_ref()
                    .is_none_or(|task_id| *task_id == record.task_id)
            })
            .filter(|record| query.status.is_none_or(|status| status == record.status))
            .cloned()
            .collect();
        records.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        records.truncate(query.limit.unwrap_or(100).clamp(1, 500) as usize);
        records
    }

    pub fn approval(&self, approval_id: &str) -> Result<ApprovalRequestRecord, AgentError> {
        self.inner
            .state
            .lock()
            .unwrap()
            .approvals
            .get(approval_id)
            .cloned()
            .ok_or_else(|| error(ErrorCode::NotFound, "approval not found"))
    }

    pub async fn respond_approval(
        &self,
        request: &ApprovalRespondRequest,
        caller_auth: Option<CallerAuth>,
    ) -> Result<ApprovalRequestRecord, AgentError> {
        let caller = self.resolve_caller(caller_auth.as_ref())?;
        if let Some(caller) = &caller {
            return Err(error(
                ErrorCode::PermissionDenied,
                format!(
                    "caller task {} belongs to the acting subtree and cannot approve permission requests; a user/parent-level decision is required",
                    caller.task_id
                ),
            ));
        }
        let decision = GatewayApprovalDecision::parse(&request.decision).ok_or_else(|| {
            error(
                ErrorCode::InvalidRequest,
                "decision must be allow_once, allow_within_task, deny or cancel_task",
            )
        })?;
        let (record, cancel_task) = {
            let mut state = self.inner.state.lock().unwrap();
            let Some(mut record) = state.approvals.get(&request.approval_id).cloned() else {
                return Err(error(ErrorCode::NotFound, "approval not found"));
            };
            if !record.status.is_pending() {
                return Err(error(
                    ErrorCode::InvalidRequest,
                    format!(
                        "approval {} was already resolved ({:?})",
                        record.approval_id, record.status
                    ),
                ));
            }
            if timestamp_expired(&record.expires_at) {
                record.status = ApprovalStatus::Expired;
                record.decided_at = Some(now());
                record.decided_by = Some("system".into());
                self.inner.store.save_approval(&record)?;
                state
                    .approvals
                    .insert(record.approval_id.clone(), record.clone());
                restore_waiting_task_state(&self.inner, &mut state, &record.task_id);
                bump(&self.inner);
                return Err(error(
                    ErrorCode::ApprovalExpired,
                    "approval request expired before a decision was recorded",
                ));
            }
            record.decision = Some(decision);
            record.status = match decision {
                GatewayApprovalDecision::AllowOnce => ApprovalStatus::AllowedOnce,
                GatewayApprovalDecision::AllowWithinTask => ApprovalStatus::AllowedTask,
                GatewayApprovalDecision::Deny => ApprovalStatus::Denied,
                GatewayApprovalDecision::CancelTask => ApprovalStatus::Cancelled,
            };
            record.decided_by = Some(request.responder.clone().unwrap_or_else(|| "user".into()));
            record.decided_at = Some(now());
            self.inner.store.save_approval(&record)?;
            state
                .approvals
                .insert(record.approval_id.clone(), record.clone());
            if decision == GatewayApprovalDecision::AllowWithinTask {
                let key = grant_key(
                    &record.operation,
                    record.command_summary.as_deref(),
                    &record.file_targets,
                );
                state
                    .task_grants
                    .entry(record.task_id.clone())
                    .or_default()
                    .push(key);
            }
            restore_waiting_task_state(&self.inner, &mut state, &record.task_id);
            if let Some(task) = state.tasks.get(&record.task_id).cloned() {
                let _ = append_event_locked(
                    &self.inner,
                    &mut state,
                    &task,
                    "approval.resolved",
                    json!({
                        "approval_id": record.approval_id,
                        "status": record.status,
                        "decision": decision.as_str(),
                        "decided_by": record.decided_by,
                    }),
                );
            }
            bump(&self.inner);
            let cancel_task =
                (decision == GatewayApprovalDecision::CancelTask).then(|| record.task_id.clone());
            (record, cancel_task)
        };
        if let Some(task_id) = cancel_task {
            let _ = self.cancel(&task_id).await;
        }
        Ok(self
            .inner
            .state
            .lock()
            .unwrap()
            .approvals
            .get(&record.approval_id)
            .cloned()
            .unwrap_or(record))
    }

    // ------------------------------------------------------------ R1 Task Tree / Workspaces

    pub fn task_tree(&self, root_task_id: &str) -> Result<TaskTreeResponse, AgentError> {
        let state = self.inner.state.lock().unwrap();
        let task = state
            .tasks
            .get(root_task_id)
            .ok_or_else(|| error(ErrorCode::TaskNotFound, "task not found"))?;
        let root = task
            .root_task_id
            .clone()
            .unwrap_or_else(|| task.task_id.clone());
        let root_task = state.tasks.get(&root).cloned();
        let mut tasks: Vec<TaskTreeNode> = state
            .tasks
            .values()
            .filter(|t| t.task_id == root || t.root_task_id.as_deref() == Some(root.as_str()))
            .map(|task| {
                let agent = state
                    .sessions
                    .get(&task.session_id)
                    .map(|s| s.record.agent.clone())
                    .unwrap_or_default();
                let summary = TaskSummary::new(task, &agent);
                TaskTreeNode {
                    task_id: task.task_id.clone(),
                    session_id: task.session_id.clone(),
                    parent_task_id: task.parent_task_id.clone(),
                    root_task_id: task.root_task_id.clone(),
                    delegation_depth: task.delegation_depth,
                    agent,
                    state: task.state,
                    permission: task.permission,
                    workspace_id: task.workspace_id.clone(),
                    workspace_mode: task.workspace_mode,
                    worktree_path: task.worktree_path.clone(),
                    model: task.model.clone(),
                    prompt_preview: summary.prompt_preview,
                    created_at: task.created_at.clone(),
                    started_at: task.started_at.clone(),
                    finished_at: task.finished_at.clone(),
                    error: task.error.clone(),
                }
            })
            .collect();
        tasks.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        let usage = BudgetUsage {
            total_tasks: tasks.len() as u32,
            active_tasks: tasks.iter().filter(|t| !t.state.is_terminal()).count() as u32,
            max_depth_used: tasks.iter().map(|t| t.delegation_depth).max().unwrap_or(0),
        };
        Ok(TaskTreeResponse {
            root_task_id: root,
            tasks,
            budget: root_task.and_then(|t| t.budget.clone()),
            usage,
        })
    }

    pub fn workspaces(&self) -> Value {
        let state = self.inner.state.lock().unwrap();
        let leases: Vec<WorkspaceLeaseRecord> = state
            .leases
            .values()
            .filter(|lease| lease.state == "active" || lease.state == "orphaned")
            .cloned()
            .collect();
        let mut worktrees = Vec::new();
        for task in state.tasks.values() {
            if let (Some(path), Some(branch)) = (&task.worktree_path, &task.worktree_branch) {
                let wt_path = PathBuf::from(path);
                let exists = wt_path.is_dir();
                let dirty = exists.then(|| workspace::worktree_dirty(&wt_path));
                let merged = exists.then(|| {
                    workspace::git_stdout(&wt_path, &["worktree", "list", "--porcelain"])
                        .ok()
                        .and_then(|raw| {
                            raw.lines()
                                .find_map(|line| line.strip_prefix("worktree ").map(str::to_string))
                        })
                        .map(|main| workspace::branch_merged(Path::new(&main), branch))
                        .unwrap_or(false)
                });
                worktrees.push(json!({
                    "task_id": task.task_id,
                    "session_id": task.session_id,
                    "path": path,
                    "branch": branch,
                    "base_commit": task.base_commit,
                    "owner_terminal": task.state.is_terminal(),
                    "exists": exists,
                    "dirty": dirty,
                    "merged": merged,
                    "created_at": task.created_at,
                }));
            }
        }
        json!({ "leases": leases, "worktrees": worktrees })
    }

    pub async fn remove_worktree(&self, path: &str, discard: bool) -> Result<Value, AgentError> {
        let task = {
            let state = self.inner.state.lock().unwrap();
            state
                .tasks
                .values()
                .find(|t| t.worktree_path.as_deref() == Some(path))
                .cloned()
                .ok_or_else(|| {
                    error(
                        ErrorCode::NotFound,
                        "worktree path does not belong to a Gateway task",
                    )
                })?
        };
        if !task.state.is_terminal() {
            return Err(error(
                ErrorCode::Busy,
                "worktree is owned by a task that is still running",
            ));
        }
        let branch = task
            .worktree_branch
            .clone()
            .ok_or_else(|| error(ErrorCode::Storage, "worktree task has no recorded branch"))?;
        let wt_path = PathBuf::from(path);
        // 只允许清理本服务数据目录下的 Gateway 创建的工作树。
        let allowed_root = std::fs::canonicalize(self.inner.data_dir.join("worktrees")).ok();
        let canonical = std::fs::canonicalize(&wt_path).unwrap_or_else(|_| wt_path.clone());
        if let Some(root) = allowed_root {
            if !canonical.starts_with(&root) {
                return Err(error(
                    ErrorCode::WorkspaceDenied,
                    "refusing to remove a worktree outside the Gateway-managed worktrees directory",
                ));
            }
        }
        let repo = workspace::git_stdout(&wt_path, &["worktree", "list", "--porcelain"])
            .ok()
            .and_then(|raw| {
                raw.lines()
                    .find_map(|line| line.strip_prefix("worktree ").map(str::to_string))
            })
            .map(PathBuf::from)
            .ok_or_else(|| {
                error(
                    ErrorCode::WorkspaceDenied,
                    "cannot determine main repository for this worktree",
                )
            })?;
        workspace::remove_worktree(&repo, &canonical, &branch, discard)?;
        {
            let mut state = self.inner.state.lock().unwrap();
            if let Some(lease) = state
                .leases
                .values_mut()
                .find(|lease| lease.worktree_path.as_deref() == Some(path))
            {
                lease.state = "removed".into();
                let snapshot = lease.clone();
                let _ = self.inner.store.save_lease(&snapshot);
            }
        }
        Ok(json!({"removed": true, "path": path, "branch": branch}))
    }

    /// 正常停止的第一步：有任务在跑就不停，原样返回这些任务的编号；否则不再接新任务。
    /// 检查和关门在同一把锁里，中间不会再有新任务插进来。
    pub fn close_if_idle(&self) -> Vec<String> {
        let mut state = self.inner.state.lock().unwrap();
        let mut running = unfinished(&state);
        running.sort();
        state.draining |= running.is_empty();
        running
    }
    /// 停止服务。还没结束的任务标为中断。
    pub async fn shutdown(&self) -> Result<(), AgentError> {
        let (adapters, workers, storage_errors) = {
            let mut state = self.inner.state.lock().unwrap();
            if state.closed {
                return Ok(());
            }
            let running = unfinished(&state);
            state.closed = true;
            let mut storage_errors = Vec::new();
            for task in running {
                if let Err(e) = finish(
                    &self.inner,
                    &mut state,
                    &task,
                    TaskState::Interrupted,
                    None,
                    Some(error(ErrorCode::Closed, "service shut down")),
                ) {
                    storage_errors.push(e);
                }
            }
            let adapters: Vec<_> = state
                .sessions
                .values_mut()
                .filter_map(|s| s.adapter.take())
                .collect();
            bump(&self.inner);
            (adapters, std::mem::take(&mut state.workers), storage_errors)
        };
        for worker in &workers {
            worker.abort();
        }
        for worker in workers {
            let _ = worker.await;
        }
        let mut first_error: Option<AgentError> = storage_errors.into_iter().next();
        for adapter in adapters {
            let result = tokio::time::timeout(Duration::from_secs(10), adapter.shutdown())
                .await
                .unwrap_or_else(|_| Err(AgentError::timeout("adapter shutdown timed out")));
            if let Err(e) = result {
                first_error.get_or_insert(e);
            }
        }
        match first_error {
            Some(e) => Err(e),
            None => Ok(()),
        }
    }
}

struct SubmitMeta {
    agent: String,
    profile_id: Option<String>,
    model: Option<String>,
    provider: Option<String>,
    reasoning_effort: Option<String>,
    request_id: Option<String>,
    caller: Option<String>,
    caller_depth: Option<u32>,
    identity: Option<IdentityRecord>,
    fingerprint: Option<String>,
    task_id: Option<String>,
    permission: PermissionMode,
    root_task_id: Option<String>,
    parent_task_id: Option<String>,
    delegation_depth: u32,
    workspace_id: Option<String>,
    workspace_mode: WorkspaceMode,
    worktree_path: Option<String>,
    worktree_branch: Option<String>,
    base_commit: Option<String>,
    base_tree: Option<String>,
    budget: Option<BudgetState>,
    caller_token: Option<String>,
    lease_id: Option<String>,
}

fn submit_internal(
    inner: &Arc<Inner>,
    state: &mut State,
    session_id: String,
    prompt: String,
    timeout_secs: Option<u64>,
    meta: SubmitMeta,
) -> Result<Submission, AgentError> {
    state.workers.retain(|worker| !worker.is_finished());
    let task_id = meta.task_id.clone().unwrap_or_else(id);
    let run_id = id();
    let session = state
        .sessions
        .get(&session_id)
        .ok_or_else(|| error(ErrorCode::SessionNotFound, "session not found"))?;
    let record = TaskRecord {
        task_id: task_id.clone(),
        session_id: session_id.clone(),
        prompt,
        state: TaskState::Queued,
        thread_id: session.record.thread_id.clone(),
        turn_id: None,
        final_answer: None,
        error: None,
        events: vec![],
        cancel_requested: false,
        created_at: now(),
        started_at: None,
        finished_at: None,
        timeout_secs,
        run_id: run_id.clone(),
        request_id: meta.request_id.clone(),
        profile_id: meta.profile_id.clone(),
        model: meta.model.clone(),
        provider: meta.provider.clone(),
        reasoning_effort: meta.reasoning_effort.clone(),
        caller: meta.caller.clone(),
        caller_depth: meta.caller_depth,
        identity: meta.identity.clone(),
        permission: meta.permission,
        root_task_id: meta.root_task_id.clone(),
        parent_task_id: meta.parent_task_id.clone(),
        delegation_depth: meta.delegation_depth,
        workspace_id: meta.workspace_id.clone(),
        workspace_mode: meta.workspace_mode,
        worktree_path: meta.worktree_path.clone(),
        worktree_branch: meta.worktree_branch.clone(),
        base_commit: meta.base_commit.clone(),
        base_tree: meta.base_tree.clone(),
        budget: meta.budget.clone(),
        changes: None,
    };
    let mut updated_session = session.record.clone();
    updated_session.active_task_id = Some(task_id.clone());
    updated_session.task_ids.push(task_id.clone());
    inner.store.submit_task(&record, &updated_session)?;
    if let (Some(request_id), Some(fingerprint)) =
        (meta.request_id.as_deref(), meta.fingerprint.clone())
    {
        let request = RequestRecord {
            request_id: request_id.to_string(),
            task_id: task_id.clone(),
            session_id: session_id.clone(),
            fingerprint,
            created_at: now(),
        };
        if let Err(error) = inner.store.save_request(&request) {
            let mut rollback = updated_session.clone();
            rollback.active_task_id = session.record.active_task_id.clone();
            rollback.task_ids = session.record.task_ids.clone();
            let _ = inner.store.upsert_session(&rollback);
            return Err(error);
        }
    }
    let session = state.sessions.get_mut(&session_id).unwrap();
    session.record.active_task_id = Some(task_id.clone());
    session.record.task_ids.push(task_id.clone());
    state.tasks.insert(task_id.clone(), record);
    state.event_seq.insert(task_id.clone(), 0);
    state.event_count.insert(task_id.clone(), 0);
    if let Some(token) = meta.caller_token {
        state.caller_tokens.insert(task_id.clone(), token);
    }
    let _ = meta.lease_id;
    let weak = Arc::downgrade(inner);
    let worker_id = task_id.clone();
    let spawned = tokio::spawn(async move {
        worker(weak, worker_id).await;
    });
    // `state.workers` push after spawning; worker may finish before join handle stored,
    // retain() on next submit cleans finished handles.
    state.workers.push(spawned);
    Ok(Submission {
        task_id,
        session_id,
        run_id,
        agent: meta.agent,
        state: TaskState::Queued,
    })
}

fn timestamp_expired(rfc3339: &str) -> bool {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .map(|deadline| chrono::Utc::now() >= deadline.with_timezone(&chrono::Utc))
        .unwrap_or(true)
}

fn grant_key(operation: &str, command: Option<&str>, targets: &[String]) -> String {
    format!(
        "{}\u{1f}{}\u{1f}{}",
        operation,
        command.unwrap_or(""),
        targets.join("\u{1e}")
    )
}

fn describe_scope(prompt: &ApprovalPrompt) -> String {
    if let Some(command) = &prompt.command {
        return format!(
            "run command: {}",
            command.chars().take(200).collect::<String>()
        );
    }
    if !prompt.file_targets.is_empty() {
        return format!("modify files: {}", prompt.file_targets.join(", "));
    }
    prompt.operation.clone()
}

fn default_risk(prompt: &ApprovalPrompt) -> String {
    match prompt.operation.as_str() {
        "command_execution" => "high".into(),
        "file_change" => "medium".into(),
        "permissions" => "high".into(),
        _ => "medium".into(),
    }
}

fn restore_waiting_task_state(inner: &Arc<Inner>, state: &mut State, task_id: &str) {
    let Some(task) = state.tasks.get(task_id).cloned() else {
        return;
    };
    if task.state == TaskState::WaitingApproval && !task.cancel_requested {
        let mut updated = task;
        updated.state = TaskState::Running;
        if let Err(e) = inner.store.update_task(&updated) {
            tracing::warn!(task = %task_id, error = %e.message, "task state could not be restored after approval");
        }
        state.tasks.insert(task_id.to_string(), updated);
    }
}

fn count_queued_followups(inner: &Inner, session_id: &str) -> u32 {
    let state = inner.state.lock().unwrap();
    state
        .controls
        .values()
        .filter(|control| {
            control.session_id == session_id
                && control.mode == "follow_up"
                && control.status == "queued"
        })
        .count() as u32
}

struct ServiceApprovalSink {
    weak: Weak<Inner>,
    task_id: String,
}
impl ApprovalSink for ServiceApprovalSink {
    fn request(
        &self,
        prompt: ApprovalPrompt,
    ) -> BoxFuture<'_, Result<GatewayApprovalDecision, AgentError>> {
        let weak = self.weak.clone();
        let task_id = self.task_id.clone();
        Box::pin(async move { approval_request(&weak, &task_id, prompt).await })
    }
}

enum ApprovalPrep {
    Reuse,
    Wait { approval_id: String },
}

async fn approval_request(
    weak: &Weak<Inner>,
    task_id: &str,
    prompt: ApprovalPrompt,
) -> Result<GatewayApprovalDecision, AgentError> {
    let prep = {
        let Some(inner) = weak.upgrade() else {
            return Err(error(ErrorCode::Closed, "service state closed"));
        };
        let mut state = inner.state.lock().unwrap();
        let Some(task) = state.tasks.get(task_id).cloned() else {
            return Err(error(ErrorCode::TaskNotFound, "task not found"));
        };
        if task.state.is_terminal() || task.cancel_requested {
            return Ok(GatewayApprovalDecision::CancelTask);
        }
        let key = grant_key(
            &prompt.operation,
            prompt.command.as_deref(),
            &prompt.file_targets,
        );
        if state
            .task_grants
            .get(task_id)
            .is_some_and(|grants| grants.contains(&key))
        {
            let _ = append_event_locked(
                &inner,
                &mut state,
                &task,
                "approval.reused",
                json!({"operation": prompt.operation, "scope": describe_scope(&prompt)}),
            );
            bump(&inner);
            ApprovalPrep::Reuse
        } else {
            let approval_id = id();
            let created = now();
            let expires_at = (chrono::Utc::now()
                + chrono::Duration::seconds(policy::APPROVAL_TTL_SECS as i64))
            .to_rfc3339();
            let agent_id = state
                .sessions
                .get(&task.session_id)
                .map(|s| s.record.agent.clone())
                .unwrap_or_default();
            let record = ApprovalRequestRecord {
                approval_id: approval_id.clone(),
                root_task_id: task
                    .root_task_id
                    .clone()
                    .unwrap_or_else(|| task.task_id.clone()),
                parent_task_id: task.parent_task_id.clone(),
                task_id: task.task_id.clone(),
                session_id: task.session_id.clone(),
                run_id: task.run_id.clone(),
                agent_id,
                caller_id: task.parent_task_id.clone(),
                workspace_id: task.workspace_id.clone(),
                operation: prompt.operation.clone(),
                requested_scope: if prompt.requested_scope.is_empty() {
                    describe_scope(&prompt)
                } else {
                    prompt.requested_scope.clone()
                },
                file_targets: prompt.file_targets.clone(),
                command_summary: prompt.command.clone(),
                description: prompt.description.clone(),
                risk_level: if prompt.risk_level.is_empty() {
                    default_risk(&prompt)
                } else {
                    prompt.risk_level.clone()
                },
                created_at: created,
                expires_at,
                status: ApprovalStatus::Pending,
                decision: None,
                decided_by: None,
                decided_at: None,
            };
            inner.store.save_approval(&record)?;
            state.approvals.insert(approval_id.clone(), record.clone());
            let mut updated = task;
            if updated.state == TaskState::Running {
                updated.state = TaskState::WaitingApproval;
                inner.store.update_task(&updated)?;
                state.tasks.insert(task_id.to_string(), updated.clone());
            }
            let _ = append_event_locked(
                &inner,
                &mut state,
                &updated,
                "approval.requested",
                json!({
                    "approval_id": approval_id,
                    "operation": record.operation,
                    "scope": record.requested_scope,
                    "description": record.description,
                    "command": record.command_summary,
                    "file_targets": record.file_targets,
                    "risk_level": record.risk_level,
                    "expires_at": record.expires_at,
                }),
            );
            bump(&inner);
            ApprovalPrep::Wait { approval_id }
        }
    };
    let approval_id = match prep {
        ApprovalPrep::Reuse => return Ok(GatewayApprovalDecision::AllowWithinTask),
        ApprovalPrep::Wait { approval_id } => approval_id,
    };
    let mut rx = {
        let Some(inner) = weak.upgrade() else {
            return Err(error(ErrorCode::Closed, "service state closed"));
        };
        inner.changes.subscribe()
    };
    loop {
        let Some(inner) = weak.upgrade() else {
            return Err(error(ErrorCode::Closed, "service state closed"));
        };
        let (status, task_stopped, expires_at) = {
            let state = inner.state.lock().unwrap();
            let status = state
                .approvals
                .get(&approval_id)
                .map(|record| record.status)
                .unwrap_or(ApprovalStatus::Expired);
            let task_stopped = state
                .tasks
                .get(task_id)
                .is_none_or(|task| task.cancel_requested || task.state.is_terminal());
            let expires_at = state
                .approvals
                .get(&approval_id)
                .map(|record| record.expires_at.clone())
                .unwrap_or_else(now);
            (status, task_stopped, expires_at)
        };
        if !status.is_pending() {
            return Ok(match status {
                ApprovalStatus::AllowedOnce => GatewayApprovalDecision::AllowOnce,
                ApprovalStatus::AllowedTask => GatewayApprovalDecision::AllowWithinTask,
                ApprovalStatus::Denied => GatewayApprovalDecision::Deny,
                ApprovalStatus::Expired | ApprovalStatus::Cancelled | ApprovalStatus::Pending => {
                    if task_stopped {
                        GatewayApprovalDecision::CancelTask
                    } else {
                        GatewayApprovalDecision::Deny
                    }
                }
            });
        }
        if task_stopped {
            let mut state = inner.state.lock().unwrap();
            if let Some(record) = state.approvals.get_mut(&approval_id) {
                if record.status.is_pending() {
                    record.status = ApprovalStatus::Cancelled;
                    record.decided_at = Some(now());
                    record.decided_by = Some("system".into());
                    let snapshot = record.clone();
                    let _ = inner.store.save_approval(&snapshot);
                }
            }
            bump(&inner);
            return Ok(GatewayApprovalDecision::CancelTask);
        }
        if timestamp_expired(&expires_at) {
            let mut state = inner.state.lock().unwrap();
            if let Some(record) = state.approvals.get_mut(&approval_id) {
                if record.status.is_pending() {
                    record.status = ApprovalStatus::Expired;
                    record.decided_at = Some(now());
                    record.decided_by = Some("system".into());
                    let snapshot = record.clone();
                    let _ = inner.store.save_approval(&snapshot);
                }
            }
            restore_waiting_task_state(&inner, &mut state, task_id);
            if let Some(task) = state.tasks.get(task_id).cloned() {
                let _ = append_event_locked(
                    &inner,
                    &mut state,
                    &task,
                    "approval.resolved",
                    json!({"approval_id": approval_id, "status": "expired"}),
                );
            }
            bump(&inner);
            return Ok(GatewayApprovalDecision::Deny);
        }
        tokio::select! {
            result = rx.changed() => {
                if result.is_err() {
                    return Err(error(ErrorCode::Closed, "service state closed"));
                }
            }
            _ = tokio::time::sleep(Duration::from_millis(250)) => {}
        }
    }
}

fn try_acquire_lease_locked(
    inner: &Inner,
    state: &mut State,
    workspace_id: &str,
    cwd: &Path,
    mode: &str,
    task_id: &str,
    root_task_id: Option<&str>,
    worktree_path: Option<String>,
    branch: Option<String>,
) -> Result<WorkspaceLeaseRecord, AgentError> {
    if mode != "shared_read" {
        if let Some(holder) = state
            .leases
            .values()
            .find(|lease| {
                lease.state == "active"
                    && lease.workspace_id == workspace_id
                    && lease.mode != "shared_read"
                    && lease.owner_task_id != task_id
            })
            .cloned()
        {
            return Err(error(
                ErrorCode::WorkspaceBusy,
                format!(
                    "workspace {} already has an active write lease held by task {} (mode {})",
                    cwd.display(),
                    holder.owner_task_id,
                    holder.mode
                ),
            ));
        }
    }
    let created = now();
    let expires_at = (chrono::Utc::now() + chrono::Duration::seconds(3600)).to_rfc3339();
    let lease = WorkspaceLeaseRecord {
        lease_id: id(),
        workspace_id: workspace_id.to_string(),
        canonical_path: cwd.to_string_lossy().to_string(),
        mode: mode.to_string(),
        owner_task_id: task_id.to_string(),
        root_task_id: root_task_id.map(str::to_string),
        worktree_path,
        branch,
        created_at: created.clone(),
        renewed_at: created,
        expires_at,
        state: "active".into(),
    };
    inner.store.save_lease(&lease)?;
    state.leases.insert(lease.lease_id.clone(), lease.clone());
    Ok(lease)
}

/// 当前 Turn 结束后，把排队的 follow-up 作为同一 Session 的下一个任务启动。
fn maybe_schedule_followup(weak: &Weak<Inner>, task_id: &str) {
    let Some(inner) = weak.upgrade() else {
        return;
    };
    let mut state = inner.state.lock().unwrap();
    let Some(task) = state.tasks.get(task_id).cloned() else {
        return;
    };
    if !matches!(task.state, TaskState::Completed | TaskState::Failed) {
        return;
    }
    let session_id = task.session_id.clone();
    let Some(session) = state.sessions.get(&session_id).map(|s| s.record.clone()) else {
        return;
    };
    if session.active_task_id.is_some() || state.closed || state.draining {
        return;
    }
    let mut queued: Vec<ControlRecord> = state
        .controls
        .values()
        .filter(|control| {
            control.session_id == session_id
                && control.mode == "follow_up"
                && control.status == "queued"
        })
        .cloned()
        .collect();
    queued.sort_by(|a, b| (&a.created_at, &a.control_id).cmp(&(&b.created_at, &b.control_id)));
    let Some(control) = queued.into_iter().next() else {
        return;
    };
    if let Some(entry) = state.controls.get_mut(&control.control_id) {
        entry.status = "accepted".into();
        entry.updated_at = now();
        let snapshot = entry.clone();
        let _ = inner.store.save_control(&snapshot);
    }
    let new_task_id = id();
    let workspace_id = task
        .workspace_id
        .clone()
        .or_else(|| Some(workspace::detect_identity(&session.cwd).workspace_id));
    let lease_mode = if task.permission == PermissionMode::ReadOnly {
        "shared_read"
    } else if task.workspace_mode == WorkspaceMode::IsolatedWorktree {
        "isolated_worktree"
    } else {
        "exclusive_write"
    };
    let lease = match workspace_id.as_deref() {
        Some(workspace_id) => match try_acquire_lease_locked(
            &inner,
            &mut state,
            workspace_id,
            &session.cwd,
            lease_mode,
            &new_task_id,
            task.root_task_id.as_deref(),
            task.worktree_path.clone(),
            task.worktree_branch.clone(),
        ) {
            Ok(lease) => Some(lease),
            Err(e) => {
                if let Some(entry) = state.controls.get_mut(&control.control_id) {
                    entry.status = "rejected".into();
                    entry.updated_at = now();
                    let snapshot = entry.clone();
                    let _ = inner.store.save_control(&snapshot);
                }
                if let Some(current) = state.tasks.get(&task.task_id).cloned() {
                    let _ = append_event_locked(
                        &inner,
                        &mut state,
                        &current,
                        "control.follow_up_rejected",
                        json!({"control_id": control.control_id, "error": e.message}),
                    );
                }
                bump(&inner);
                return;
            }
        },
        None => None,
    };
    let meta = SubmitMeta {
        agent: session.agent.clone(),
        profile_id: task.profile_id.clone(),
        model: task.model.clone(),
        provider: task.provider.clone(),
        reasoning_effort: task.reasoning_effort.clone(),
        request_id: None,
        caller: task.caller.clone(),
        caller_depth: Some(task.delegation_depth),
        identity: task.identity.clone(),
        fingerprint: None,
        task_id: Some(new_task_id),
        permission: task.permission,
        root_task_id: task.root_task_id.clone(),
        parent_task_id: task.parent_task_id.clone(),
        delegation_depth: task.delegation_depth,
        workspace_id: workspace_id.clone(),
        workspace_mode: task.workspace_mode,
        worktree_path: task.worktree_path.clone(),
        worktree_branch: task.worktree_branch.clone(),
        base_commit: task.base_commit.clone(),
        base_tree: task.base_tree.clone(),
        budget: task.budget.clone(),
        caller_token: Some(uuid::Uuid::new_v4().simple().to_string()),
        lease_id: lease.as_ref().map(|l| l.lease_id.clone()),
    };
    match submit_internal(
        &inner,
        &mut state,
        session_id,
        control.prompt.clone(),
        task.timeout_secs,
        meta,
    ) {
        Ok(submission) => {
            if let Some(created) = state.tasks.get(&submission.task_id).cloned() {
                let _ = append_event_locked(
                    &inner,
                    &mut state,
                    &created,
                    "control.follow_up_started",
                    json!({
                        "control_id": control.control_id,
                        "source_task_id": task.task_id,
                    }),
                );
                if let Some(lease) = &lease {
                    let _ = append_event_locked(
                        &inner,
                        &mut state,
                        &created,
                        "workspace.leased",
                        json!({
                            "lease_id": lease.lease_id,
                            "workspace_id": lease.workspace_id,
                            "mode": lease.mode,
                            "follow_up": true,
                        }),
                    );
                }
            }
            bump(&inner);
        }
        Err(e) => {
            if let Some(entry) = state.controls.get_mut(&control.control_id) {
                entry.status = "rejected".into();
                entry.updated_at = now();
                let snapshot = entry.clone();
                let _ = inner.store.save_control(&snapshot);
            }
            if let Some(current) = state.tasks.get(&task.task_id).cloned() {
                let _ = append_event_locked(
                    &inner,
                    &mut state,
                    &current,
                    "control.follow_up_rejected",
                    json!({"control_id": control.control_id, "error": e.message}),
                );
            }
            bump(&inner);
        }
    }
}

struct StaticProvider {
    factories: HashMap<String, Arc<dyn AdapterFactory>>,
}

impl StaticProvider {
    fn new(factories: Vec<Arc<dyn AdapterFactory>>) -> Result<Arc<Self>, AgentError> {
        let mut registered = HashMap::new();
        for factory in factories {
            let descriptor = factory.descriptor();
            if descriptor.id.trim().is_empty()
                || registered.insert(descriptor.id.clone(), factory).is_some()
            {
                return Err(error(
                    ErrorCode::InvalidRequest,
                    "empty or duplicate agent id",
                ));
            }
        }
        Ok(Arc::new(Self {
            factories: registered,
        }))
    }
}

impl AgentProvider for StaticProvider {
    fn list(&self) -> Vec<AgentDescriptor> {
        let mut agents: Vec<_> = self.factories.values().map(|f| f.descriptor()).collect();
        agents.sort_by(|a, b| a.id.cmp(&b.id));
        agents
    }
    fn resolve_agent(
        &self,
        requested: &str,
        permission: PermissionMode,
        model: Option<&str>,
        provider: Option<&str>,
        reasoning_effort: Option<&str>,
    ) -> Result<ResolvedAgent, AgentError> {
        let factory = self
            .factories
            .get(requested)
            .ok_or_else(|| error(ErrorCode::UnknownAgent, "unknown agent"))?;
        let descriptor = factory.descriptor();
        if !descriptor.permissions.contains(&permission) {
            return Err(error(
                ErrorCode::UnsupportedPermission,
                "agent does not support read_only",
            ));
        }
        for (value, name, supported) in [
            (model, "model", descriptor.capabilities.model_selection),
            (
                provider,
                "provider",
                descriptor.capabilities.provider_selection,
            ),
            (
                reasoning_effort,
                "reasoning_effort",
                descriptor.capabilities.reasoning_effort,
            ),
        ] {
            if value.is_some() && !supported {
                return Err(error(
                    ErrorCode::UnsupportedCapability,
                    format!("agent does not support {name} selection"),
                ));
            }
        }
        Ok(ResolvedAgent {
            canonical_id: descriptor.id.clone(),
            descriptor,
            installation_id: None,
            adapter_id: String::new(),
            capabilities: AgentCapabilities::default(),
            executable: PathBuf::new(),
        })
    }
    fn build_factory(
        &self,
        canonical_id: &str,
        _options: &RunOptions,
    ) -> Result<Arc<dyn AdapterFactory>, AgentError> {
        self.factories
            .get(canonical_id)
            .cloned()
            .ok_or_else(|| error(ErrorCode::UnknownAgent, "unknown agent"))
    }
    fn canonical_id(&self, requested: &str) -> Option<String> {
        self.factories
            .contains_key(requested)
            .then(|| requested.to_string())
    }
}

fn unfinished(state: &State) -> Vec<String> {
    state
        .tasks
        .values()
        .filter(|t| !t.state.is_terminal())
        .map(|t| t.task_id.clone())
        .collect()
}

fn terminal_event_kind(state: TaskState) -> &'static str {
    match state {
        TaskState::Completed => "task.completed",
        TaskState::Failed => "task.failed",
        TaskState::Cancelled => "task.cancelled",
        TaskState::Interrupted => "task.interrupted",
        TaskState::Queued | TaskState::Running | TaskState::WaitingApproval => "task.progress",
    }
}

/// 追加持久化事件（受每任务事件上限约束；写失败标记 events_degraded，不阻断任务）。
fn redact_agent_error(mut error: AgentError) -> AgentError {
    error.message = crate::security::redaction::redact_text(&error.message);
    error
}

fn is_terminal_task_event(kind: &str) -> bool {
    matches!(
        kind,
        "task.completed" | "task.failed" | "task.cancelled" | "task.interrupted"
    )
}

fn append_event_locked(
    inner: &Inner,
    state: &mut State,
    task: &TaskRecord,
    kind: &str,
    payload: Value,
) -> Result<(), AgentError> {
    let count = state.event_count.get(&task.task_id).copied().unwrap_or(0);
    let terminal = is_terminal_task_event(kind);
    if !terminal {
        // Reserve two slots: one truncation marker and one terminal event, so
        // a progress flood can never silently drop the task's final outcome.
        let progress_cap = MAX_PERSISTED_EVENTS_PER_TASK.saturating_sub(2);
        if count >= progress_cap {
            if state.events_truncated.contains(&task.task_id) {
                return Ok(());
            }
            if count >= MAX_PERSISTED_EVENTS_PER_TASK {
                return Ok(());
            }
            let seq = state.event_seq.get(&task.task_id).copied().unwrap_or(0);
            let marker = AgentEventRecord {
                event_id: String::new(),
                task_id: task.task_id.clone(),
                session_id: task.session_id.clone(),
                run_id: task.run_id.clone(),
                seq: seq + 1,
                ts: now(),
                kind: "task.events_truncated".into(),
                payload: json!({"limit": MAX_PERSISTED_EVENTS_PER_TASK}),
                source: "normalized".into(),
                truncated: true,
            };
            match inner.store.append_event(&marker) {
                Ok(stored) => {
                    // Mark truncated only after the marker is durable so a
                    // transient append failure retries instead of silently
                    // dropping the flag for the rest of the task.
                    state.events_truncated.insert(task.task_id.clone());
                    state.event_seq.insert(task.task_id.clone(), stored.seq);
                    state
                        .event_count
                        .insert(task.task_id.clone(), count.saturating_add(1));
                    return Ok(());
                }
                Err(error) => {
                    tracing::warn!(task = %task.task_id, error = %error.message, "truncation marker could not be persisted");
                    return Err(error);
                }
            }
        }
    }
    let seq = state.event_seq.get(&task.task_id).copied().unwrap_or(0);
    let event = AgentEventRecord {
        event_id: String::new(),
        task_id: task.task_id.clone(),
        session_id: task.session_id.clone(),
        run_id: task.run_id.clone(),
        seq: seq + 1,
        ts: now(),
        kind: kind.to_string(),
        payload,
        source: "normalized".into(),
        truncated: false,
    };
    match inner.store.append_event(&event) {
        Ok(stored) => {
            state.event_seq.insert(task.task_id.clone(), stored.seq);
            state
                .event_count
                .insert(task.task_id.clone(), count.saturating_add(1));
            Ok(())
        }
        Err(error) => {
            tracing::warn!(task = %task.task_id, error = %error.message, "agent event could not be persisted");
            Err(error)
        }
    }
}

/// 终态写入。持久化是完成的一部分：只有结果真正落库才允许对外报告 `completed`。
fn finish(
    inner: &Inner,
    state: &mut State,
    task_id: &str,
    status: TaskState,
    answer: Option<String>,
    err: Option<AgentError>,
) -> Result<(), AgentError> {
    let store = inner.store.as_ref();
    let mut record = state.tasks[task_id].clone();
    if record.state.is_terminal() {
        return Ok(());
    }
    // R1：终态前采集任务期间的真实工作区修改（含取消/失败时保留已产生的修改证据）。
    if record.changes.is_none() && record.workspace_id.is_some() {
        let session_cwd = state
            .sessions
            .get(&record.session_id)
            .map(|session| session.record.cwd.clone());
        if let Some(cwd) = session_cwd {
            if cwd.is_dir() {
                let baseline = state.baselines.remove(task_id);
                let report = match baseline {
                    Some(baseline) => Some(workspace::compute_changes(&baseline, &cwd)),
                    None => {
                        // 重启后基线哈希不可用：以 base commit 为基准差分，并明确标注。
                        record.base_commit.as_ref().map(|base| {
                            let identity = workspace::detect_identity(&cwd);
                            let mut fallback = workspace::WorkspaceBaseline {
                                identity,
                                git_dirty: Default::default(),
                                git_untracked: Default::default(),
                                file_snapshot: Default::default(),
                                snapshot_note: None,
                            };
                            fallback.identity.base_commit = Some(base.clone());
                            let mut report = workspace::compute_changes(&fallback, &cwd);
                            report.note = Some(
                                "workspace baseline hashes were unavailable (service restart); diff is relative to the base commit and may include pre-existing uncommitted changes"
                                    .into(),
                            );
                            report
                        })
                    }
                };
                record.changes = report;
            }
        }
    }
    record.state = status;
    record.final_answer = answer;
    record.error = err.map(redact_agent_error);
    record.finished_at = Some(now());
    let session_id = record.session_id.clone();
    let mut session = state.sessions[&session_id].record.clone();
    if session.active_task_id.as_deref() == Some(task_id) {
        session.active_task_id = None;
    }
    let persisted = match store.finish_task(&record, &session) {
        Ok(()) => Ok(()),
        Err(e) if record.state == TaskState::Completed => {
            // 禁止「结果没落库但对外成功」：降级为 failed 并重试一次。
            record.state = TaskState::Failed;
            record.final_answer = None;
            record.error = Some(AgentError::new(
                ErrorCode::Storage,
                format!("final answer could not be persisted: {}", e.message),
            ));
            store.finish_task(&record, &session).map_err(|retry| {
                AgentError::new(
                    ErrorCode::Storage,
                    format!(
                        "terminal state could not be persisted: {}; retry: {}",
                        e.message, retry.message
                    ),
                )
            })
        }
        Err(e) => Err(e),
    };
    if let Err(e) = persisted {
        // 保留数据库已确认的快照和占位，status 明确报 storage，阻止续会越过未耐久的终态。
        state
            .persistence_errors
            .insert(task_id.to_owned(), e.clone());
        return Err(e);
    }
    let final_state = record.state;
    state.tasks.insert(task_id.to_owned(), record.clone());
    state.sessions.get_mut(&session_id).unwrap().record = session;
    state.initializing.remove(task_id);
    state.persistence_errors.remove(task_id);
    // R1 终态清理：调用方凭据撤销、Lease 释放、未决审批取消、排队控制输入失效。
    state.caller_tokens.remove(task_id);
    state.baselines.remove(task_id);
    state.task_grants.remove(task_id);
    let lease_snapshot = {
        let leases: Vec<String> = state
            .leases
            .values()
            .filter(|lease| lease.state == "active" && lease.owner_task_id == task_id)
            .map(|lease| lease.lease_id.clone())
            .collect();
        let mut snapshot = None;
        for lease_id in leases {
            if let Some(lease) = state.leases.get_mut(&lease_id) {
                lease.state = "released".into();
                snapshot = Some(lease.clone());
            }
            if let Some(lease) = snapshot.take() {
                let _ = inner.store.save_lease(&lease);
                let _ = append_event_locked(
                    inner,
                    state,
                    &record,
                    "workspace.released",
                    json!({"lease_id": lease.lease_id, "workspace_id": lease.workspace_id}),
                );
            }
        }
        snapshot
    };
    let _ = lease_snapshot;
    let pending_approvals: Vec<ApprovalRequestRecord> = state
        .approvals
        .values()
        .filter(|approval| approval.task_id == task_id && approval.status.is_pending())
        .cloned()
        .collect();
    for mut approval in pending_approvals {
        approval.status = ApprovalStatus::Cancelled;
        approval.decided_at = Some(now());
        approval.decided_by = Some("system".into());
        let _ = inner.store.save_approval(&approval);
        state
            .approvals
            .insert(approval.approval_id.clone(), approval.clone());
        let _ = append_event_locked(
            inner,
            state,
            &record,
            "approval.resolved",
            json!({"approval_id": approval.approval_id, "status": "cancelled", "reason": "task_terminal"}),
        );
    }
    if matches!(final_state, TaskState::Cancelled | TaskState::Interrupted) {
        let queued: Vec<ControlRecord> = state
            .controls
            .values()
            .filter(|control| {
                control.session_id == record.session_id
                    && control.mode == "follow_up"
                    && control.status == "queued"
            })
            .cloned()
            .collect();
        for mut control in queued {
            control.status = "cancelled".into();
            control.updated_at = now();
            let _ = inner.store.save_control(&control);
            state.controls.insert(control.control_id.clone(), control);
        }
    }
    let payload = json!({
        "state": final_state,
        "error": record.error,
        "final_answer_chars": record.final_answer.as_ref().map(|a| a.chars().count()).unwrap_or(0),
        "changed_files": record.changes.as_ref().map(|c| c.files.len()).unwrap_or(0),
    });
    let _ = append_event_locked(
        inner,
        state,
        &record,
        terminal_event_kind(final_state),
        payload,
    );
    bump(inner);
    Ok(())
}

fn with_state<T>(weak: &Weak<Inner>, f: impl FnOnce(&Inner, &mut State) -> T) -> Option<T> {
    let inner = weak.upgrade()?;
    let mut state = inner.state.lock().unwrap();
    Some(f(&inner, &mut state))
}
async fn worker(weak: Weak<Inner>, task_id: String) {
    type Prepared = (
        Arc<dyn AdapterFactory>,
        Option<Arc<dyn AgentAdapter>>,
        PathBuf,
        Option<String>,
        String,
        Option<u64>,
        RunOptions,
        bool,
    );
    enum Step {
        Ready(Box<Prepared>),
        Failed(AgentError),
    }
    enum SlotDecision {
        Admit,
        Stop,
        Wait,
    }
    // 并发槽位：全局上限；等待中的父任务（祖先链）不计入阻塞，防止父子任务互相占满槽位死锁。
    let mut changes = {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        inner.changes.subscribe()
    };
    loop {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        let decision = {
            let mut state = inner.state.lock().unwrap();
            let Some(task) = state.tasks.get(&task_id).cloned() else {
                return;
            };
            if state.closed || task.state.is_terminal() {
                return;
            }
            if task.cancel_requested {
                let _ = finish(
                    &inner,
                    &mut state,
                    &task_id,
                    TaskState::Cancelled,
                    None,
                    None,
                );
                SlotDecision::Stop
            } else {
                let mut ancestors = HashSet::new();
                let mut cursor = task.parent_task_id.clone();
                while let Some(parent) = cursor {
                    if !ancestors.insert(parent.clone()) {
                        break;
                    }
                    cursor = state
                        .tasks
                        .get(&parent)
                        .and_then(|t| t.parent_task_id.clone());
                }
                let running_others = state
                    .tasks
                    .values()
                    .filter(|t| {
                        matches!(t.state, TaskState::Running | TaskState::WaitingApproval)
                            && t.task_id != task_id
                            && !ancestors.contains(&t.task_id)
                    })
                    .count() as u32;
                if running_others < policy::max_concurrent_runs() {
                    SlotDecision::Admit
                } else {
                    SlotDecision::Wait
                }
            }
        };
        match decision {
            SlotDecision::Admit => break,
            SlotDecision::Stop => return,
            SlotDecision::Wait => {
                tokio::select! {
                    result = changes.changed() => {
                        if result.is_err() {
                            return;
                        }
                    }
                    _ = tokio::time::sleep(Duration::from_millis(250)) => {}
                }
            }
        }
    }
    let step = {
        let Some(inner) = weak.upgrade() else {
            return;
        };
        let mut state = inner.state.lock().unwrap();
        let Some(task) = state.tasks.get(&task_id).cloned() else {
            return;
        };
        if state.closed || task.state.is_terminal() {
            return;
        }
        state.initializing.insert(task_id.clone());
        let Some(session) = state
            .sessions
            .get(&task.session_id)
            .map(|s| s.record.clone())
        else {
            return;
        };
        let canonical = inner
            .provider
            .canonical_id(&session.agent)
            .unwrap_or_else(|| session.agent.clone());
        let options =
            RunOptions {
                agent_id: canonical.clone(),
                task_id: task_id.clone(),
                thread_id: session.thread_id.clone(),
                cwd: session.cwd.clone(),
                model: task.model.clone().or_else(|| session.model.clone()),
                provider: task.provider.clone().or_else(|| session.provider.clone()),
                reasoning_effort: task
                    .reasoning_effort
                    .clone()
                    .or_else(|| session.reasoning_effort.clone()),
                session_dir: inner
                    .data_dir
                    .join("agent-sessions")
                    .join(&canonical)
                    .join(&session.session_id),
                depth: task.caller_depth.unwrap_or(0).saturating_add(1),
                permission: task.permission,
                approval_sink: Some(Arc::new(ServiceApprovalSink {
                    weak: weak.clone(),
                    task_id: task_id.clone(),
                })),
                caller_token: state.caller_tokens.get(&task_id).cloned(),
                gateway_mcp: state.caller_tokens.get(&task_id).cloned().map(|token| {
                    GatewayMcpBridge {
                        executable: std::env::current_exe().unwrap_or_default(),
                        db_dir: inner.data_dir.clone(),
                        caller_task_id: task_id.clone(),
                        caller_token: token,
                    }
                }),
            };
        let capture_baseline = task.workspace_id.is_some();
        match inner.provider.build_factory(&canonical, &options) {
            Ok(factory) => {
                let existing = state
                    .sessions
                    .get(&task.session_id)
                    .and_then(|s| s.adapter.clone());
                Step::Ready(Box::new((
                    factory,
                    existing,
                    session.cwd,
                    session.thread_id,
                    task.prompt,
                    task.timeout_secs,
                    options,
                    capture_baseline,
                )))
            }
            Err(error) => Step::Failed(error),
        }
    };
    let (factory, existing, cwd, thread, prompt, timeout_secs, options, capture_baseline) =
        match step {
            Step::Ready(prepared) => *prepared,
            Step::Failed(error) => {
                with_state(&weak, |inner, state| {
                    let _ = finish(inner, state, &task_id, TaskState::Failed, None, Some(error));
                });
                maybe_schedule_followup(&weak, &task_id);
                return;
            }
        };
    // 执行前采集工作区基线（真实执行开始时，而非提交时）。
    if capture_baseline {
        let already_captured =
            with_state(&weak, |_, state| state.baselines.contains_key(&task_id)).unwrap_or(true);
        if !already_captured {
            match workspace::capture_baseline(&cwd) {
                Ok(baseline) => {
                    with_state(&weak, |_, state| {
                        state.baselines.insert(task_id.clone(), baseline);
                    });
                }
                Err(e) => {
                    tracing::warn!(task = %task_id, error = %e.message, "workspace baseline capture failed");
                }
            }
        }
    }
    let work = execute(
        &weak, &task_id, factory, existing, cwd, thread, prompt, options,
    );
    let result = match timeout_secs {
        // 超时后走和其它失败一样的清理：收掉 Agent 进程，再写终态。
        Some(secs) => tokio::time::timeout(Duration::from_secs(secs), work)
            .await
            .unwrap_or_else(|_| {
                Err(AgentError::timeout(format!(
                    "task exceeded its {secs}s time limit and was stopped"
                )))
            }),
        None => work.await,
    };
    if let Err(mut err) = result {
        let adapter = with_state(&weak, |_, state| {
            let session_id = state.tasks[&task_id].session_id.clone();
            state.sessions.get_mut(&session_id).unwrap().adapter.take()
        })
        .flatten();
        if let Some(adapter) = adapter {
            let cleanup = tokio::time::timeout(Duration::from_secs(10), adapter.shutdown())
                .await
                .unwrap_or_else(|_| Err(AgentError::timeout("adapter cleanup timed out")));
            if let Err(cleanup_error) = cleanup {
                with_state(&weak, |_, state| {
                    let session_id = state.tasks[&task_id].session_id.clone();
                    state.sessions.get_mut(&session_id).unwrap().cleanup_error =
                        Some(cleanup_error.clone());
                });
                err.message
                    .push_str(&format!("; cleanup failed: {}", cleanup_error));
            }
        }
        with_state(&weak, |inner, state| {
            let status = if err.code == ErrorCode::ProcessExited {
                TaskState::Interrupted
            } else {
                TaskState::Failed
            };
            if let Err(e) = finish(inner, state, &task_id, status, None, Some(err)) {
                tracing::error!(task = %task_id, error = %e, "agent task terminal state could not be persisted");
            }
        });
    }
    // 防止 worker 异常返回时留下永久 running 的僵死任务。
    with_state(&weak, |inner, state| {
        if state
            .tasks
            .get(&task_id)
            .is_some_and(|t| !t.state.is_terminal())
        {
            if let Err(e) = finish(
                inner,
                state,
                &task_id,
                TaskState::Interrupted,
                None,
                Some(error(
                    ErrorCode::ProcessExited,
                    "task worker ended without a terminal state",
                )),
            ) {
                tracing::error!(task = %task_id, error = %e, "zombie task could not be persisted");
            }
        }
    });
    maybe_schedule_followup(&weak, &task_id);
}

async fn update_identity_from_adapter(
    weak: &Weak<Inner>,
    task_id: &str,
    adapter: &Arc<dyn AgentAdapter>,
) {
    let report = adapter.reported_identity().await;
    let native_session = adapter.native_session_id().await;
    with_state(weak, |inner, state| {
        let Some(task) = state.tasks.get(task_id).cloned() else {
            return;
        };
        let mut task = task;
        let mut session_changed = false;
        if let Some(native) = native_session {
            if !native.is_empty() && task.thread_id.as_deref() != Some(native.as_str()) {
                task.thread_id = Some(native.clone());
                if let Some(session) = state.sessions.get_mut(&task.session_id) {
                    if session.record.thread_id.as_deref() != Some(native.as_str()) {
                        session.record.thread_id = Some(native);
                        session_changed = true;
                    }
                }
            }
        }
        apply_identity_report(&mut task, report);
        state.tasks.insert(task_id.to_string(), task.clone());
        if session_changed {
            if let Some(session) = state.sessions.get(&task.session_id) {
                if let Err(error) = inner.store.upsert_session(&session.record) {
                    tracing::warn!(task = %task_id, error = %error.message, "native session mapping could not be persisted");
                }
            }
        }
    });
}

async fn execute(
    weak: &Weak<Inner>,
    task_id: &str,
    factory: Arc<dyn AdapterFactory>,
    existing: Option<Arc<dyn AgentAdapter>>,
    cwd: std::path::PathBuf,
    thread: Option<String>,
    prompt: String,
    options: RunOptions,
) -> Result<(), AgentError> {
    let adapter = match existing {
        Some(adapter) => adapter,
        None => tokio::time::timeout(Duration::from_secs(30), factory.connect_with(&options))
            .await
            .map_err(|_| AgentError::timeout("adapter connection timed out"))??,
    };
    let proceed = with_state(weak, |_, state| {
        let task = &state.tasks[task_id];
        if state.closed || task.state.is_terminal() {
            return false;
        }
        state
            .sessions
            .get_mut(&task.session_id.clone())
            .unwrap()
            .adapter = Some(adapter.clone());
        true
    })
    .unwrap_or(false);
    if !proceed {
        adapter.shutdown().await?;
        return Ok(());
    }
    let thread = tokio::time::timeout(Duration::from_secs(30), async {
        if let Some(thread) = thread {
            adapter.resume_thread(&thread, &cwd).await?;
            Ok(thread)
        } else {
            adapter.start_thread(&cwd).await
        }
    })
    .await
    .map_err(|_| AgentError::timeout("thread initialization timed out"))??;
    let proceed = with_state(weak, |inner, state| -> Result<bool, AgentError> {
        let task = &state.tasks[task_id];
        if state.closed || task.state.is_terminal() {
            return Ok(false);
        }
        let session_id = task.session_id.clone();
        let mut session = state.sessions[&session_id].record.clone();
        session.thread_id = Some(thread.clone());
        // Task 的持久化 Thread 来自 Session 关系，先提交唯一映射再刷新缓存。
        inner.store.upsert_session(&session)?;
        state.sessions.get_mut(&session_id).unwrap().record = session;
        state.tasks.get_mut(task_id).unwrap().thread_id = Some(thread.clone());
        if state.tasks[task_id].cancel_requested {
            finish(inner, state, task_id, TaskState::Cancelled, None, None)?;
            return Ok(false);
        }
        Ok(true)
    })
    .unwrap_or(Ok(false))?;
    if !proceed {
        return Ok(());
    }
    update_identity_from_adapter(weak, task_id, &adapter).await;
    let turn = tokio::time::timeout(
        Duration::from_secs(30),
        adapter.start_turn(&thread, &prompt),
    )
    .await
    .map_err(|_| AgentError::timeout("turn start timed out"))??;
    let cancelled = with_state(weak, |inner, state| -> Result<bool, AgentError> {
        let mut task = state.tasks[task_id].clone();
        if state.closed || task.state.is_terminal() {
            return Ok(true);
        }
        task.turn_id = Some(turn.clone());
        task.state = TaskState::Running;
        task.started_at = Some(now());
        let cancel_requested = task.cancel_requested;
        inner.store.update_task(&task)?;
        state.tasks.insert(task_id.to_owned(), task.clone());
        state
            .adapter_turns
            .insert(task_id.to_owned(), (thread.clone(), turn.clone()));
        let _ = append_event_locked(
            inner,
            state,
            &task,
            "task.started",
            json!({"turn_id": turn}),
        );
        bump(inner);
        Ok(cancel_requested)
    })
    .unwrap_or(Ok(true))?;
    if cancelled {
        adapter.interrupt(&thread, &turn).await?;
    }
    // Persist the provider-native session mapping as soon as an adapter
    // reports it (e.g. the first session_started progress event), so a crash
    // or abrupt kill before the terminal event does not lose the mapping and
    // make later continuation fail as session_not_found.
    let mut native_identity_synced = false;
    loop {
        match adapter.next_event().await? {
            AdapterEvent::Progress {
                thread_id,
                turn_id,
                kind,
                message,
            } => {
                if thread_id != thread || turn_id != turn {
                    continue;
                }
                if !native_identity_synced && adapter.native_session_id().await.is_some() {
                    update_identity_from_adapter(weak, task_id, &adapter).await;
                    native_identity_synced = true;
                }
                with_state(weak, |inner, state| {
                    let redacted = crate::security::redaction::redact_text(&message);
                    let task = state.tasks.get_mut(task_id).unwrap();
                    if !task.state.is_terminal() {
                        if task.events.len() < MAX_LEGACY_MEMORY_EVENTS {
                            task.events.push(TaskEvent {
                                kind: kind.clone(),
                                message: redacted.clone(),
                            });
                        }
                        if task.events.len() % 25 == 0 {
                            let snapshot = task.clone();
                            if let Err(e) = inner.store.update_task(&snapshot) {
                                tracing::error!(task = %task_id, error = %e.message, "agent task events could not be persisted");
                            }
                        }
                        let snapshot = task.clone();
                        let (event_kind, payload) = if kind == "message.delta" {
                            ("message.delta", json!({"text": redacted}))
                        } else {
                            ("agent.progress", json!({"kind": kind, "message": redacted}))
                        };
                        let _ = append_event_locked(inner, state, &snapshot, event_kind, payload);
                        bump(inner);
                    }
                });
            }
            AdapterEvent::ProcessExited { message } => {
                return Err(AgentError::new(ErrorCode::ProcessExited, message))
            }
            AdapterEvent::TurnFinished {
                thread_id,
                turn_id,
                outcome,
                final_answer,
                error: adapter_error,
            } => {
                if thread_id != thread || turn_id != turn {
                    continue;
                }
                update_identity_from_adapter(weak, task_id, &adapter).await;
                let (status, err) = match outcome {
                    TurnOutcome::Completed
                        if adapter_error.is_none()
                            && final_answer
                                .as_ref()
                                .is_some_and(|answer| !answer.trim().is_empty()) =>
                    {
                        (TaskState::Completed, None)
                    }
                    TurnOutcome::Completed => (
                        TaskState::Failed,
                        Some(adapter_error.unwrap_or_else(|| {
                            error(ErrorCode::Protocol, "successful turn has no final answer")
                        })),
                    ),
                    TurnOutcome::Failed => (
                        TaskState::Failed,
                        Some(
                            adapter_error
                                .unwrap_or_else(|| error(ErrorCode::Adapter, "turn failed")),
                        ),
                    ),
                    TurnOutcome::Cancelled => (TaskState::Cancelled, adapter_error),
                    TurnOutcome::Interrupted => {
                        let requested =
                            with_state(weak, |_, state| state.tasks[task_id].cancel_requested)
                                .unwrap_or(false);
                        (
                            if requested {
                                TaskState::Cancelled
                            } else {
                                TaskState::Interrupted
                            },
                            adapter_error,
                        )
                    }
                    TurnOutcome::Unknown => (
                        TaskState::Failed,
                        Some(error(ErrorCode::Protocol, "unknown turn outcome")),
                    ),
                };
                // Any terminal turn closes its adapter process scope; the durable
                // native thread mapping survives and continuation reconnects in a
                // fresh adapter. This avoids idle provider processes leaking until
                // the service restarts.
                let cleanup = tokio::time::timeout(Duration::from_secs(10), adapter.shutdown())
                    .await
                    .unwrap_or_else(|_| {
                        Err(AgentError::timeout("adapter scope cleanup timed out"))
                    });
                if let Err(error) = cleanup {
                    with_state(weak, |_, state| {
                        let session_id = state.tasks[task_id].session_id.clone();
                        state.sessions.get_mut(&session_id).unwrap().cleanup_error =
                            Some(error.clone());
                    });
                    return Err(error);
                }
                with_state(weak, |_, state| {
                    let session_id = state.tasks[task_id].session_id.clone();
                    let session = state.sessions.get_mut(&session_id).unwrap();
                    if session
                        .adapter
                        .as_ref()
                        .is_some_and(|cached| Arc::ptr_eq(cached, &adapter))
                    {
                        session.adapter = None;
                    }
                });
                with_state(weak, |inner, state| {
                    finish(inner, state, task_id, status, final_answer, err)
                })
                .transpose()?;
                return Ok(());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::Path;
    use tokio::sync::{mpsc, Mutex as AsyncMutex};
    struct Fake {
        rx: AsyncMutex<mpsc::UnboundedReceiver<AdapterEvent>>,
        tx: mpsc::UnboundedSender<AdapterEvent>,
        calls: Mutex<Vec<String>>,
        shutdowns: std::sync::atomic::AtomicUsize,
        fail_interrupt: std::sync::atomic::AtomicBool,
        fail_shutdown: std::sync::atomic::AtomicBool,
        fail_shutdown_once: std::sync::atomic::AtomicBool,
        next_error: Mutex<Option<AgentError>>,
        shutdown_wait: Mutex<Option<Arc<tokio::sync::Notify>>>,
    }
    impl Fake {
        fn new() -> Arc<Self> {
            let (tx, rx) = mpsc::unbounded_channel();
            Arc::new(Self {
                rx: AsyncMutex::new(rx),
                tx,
                calls: Mutex::new(vec![]),
                shutdowns: 0.into(),
                fail_interrupt: false.into(),
                fail_shutdown: false.into(),
                fail_shutdown_once: false.into(),
                next_error: Mutex::new(None),
                shutdown_wait: Mutex::new(None),
            })
        }
        fn finish(&self, outcome: TurnOutcome, answer: Option<&str>) {
            self.tx
                .send(AdapterEvent::TurnFinished {
                    thread_id: "thread".into(),
                    turn_id: "turn".into(),
                    outcome,
                    final_answer: answer.map(str::to_owned),
                    error: None,
                })
                .unwrap();
        }
    }
    impl AgentAdapter for Fake {
        fn start_thread<'a>(&'a self, _: &'a Path) -> BoxFuture<'a, Result<String, AgentError>> {
            Box::pin(async move {
                self.calls.lock().unwrap().push("thread".into());
                Ok("thread".into())
            })
        }
        fn resume_thread<'a>(
            &'a self,
            _: &'a str,
            _: &'a Path,
        ) -> BoxFuture<'a, Result<(), AgentError>> {
            Box::pin(async move {
                self.calls.lock().unwrap().push("resume".into());
                Ok(())
            })
        }
        fn start_turn<'a>(
            &'a self,
            _: &'a str,
            _: &'a str,
        ) -> BoxFuture<'a, Result<String, AgentError>> {
            Box::pin(async move {
                self.calls.lock().unwrap().push("turn".into());
                Ok("turn".into())
            })
        }
        fn next_event(&self) -> BoxFuture<'_, Result<AdapterEvent, AgentError>> {
            Box::pin(async move {
                if let Some(err) = self.next_error.lock().unwrap().take() {
                    return Err(err);
                }
                self.rx
                    .lock()
                    .await
                    .recv()
                    .await
                    .ok_or_else(|| AgentError::new(ErrorCode::ProcessExited, "closed"))
            })
        }
        fn interrupt<'a>(
            &'a self,
            _: &'a str,
            _: &'a str,
        ) -> BoxFuture<'a, Result<(), AgentError>> {
            Box::pin(async move {
                self.calls.lock().unwrap().push("interrupt".into());
                if self
                    .fail_interrupt
                    .swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    Err(error(ErrorCode::Adapter, "interrupt failed"))
                } else {
                    Ok(())
                }
            })
        }
        fn shutdown(&self) -> BoxFuture<'_, Result<(), AgentError>> {
            Box::pin(async move {
                self.shutdowns
                    .fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                let gate = self.shutdown_wait.lock().unwrap().clone();
                if let Some(gate) = gate {
                    gate.notified().await;
                }
                if self.fail_shutdown.load(std::sync::atomic::Ordering::SeqCst)
                    || self
                        .fail_shutdown_once
                        .swap(false, std::sync::atomic::Ordering::SeqCst)
                {
                    Err(error(ErrorCode::Adapter, "cleanup failed"))
                } else {
                    Ok(())
                }
            })
        }
    }
    struct Factory {
        adapters: Mutex<Vec<Arc<Fake>>>,
    }
    impl AdapterFactory for Factory {
        fn descriptor(&self) -> AgentDescriptor {
            AgentDescriptor {
                id: "test".into(),
                name: "test".into(),
                permissions: vec![PermissionMode::ReadOnly, PermissionMode::WorkspaceWrite],
                supports_continuation: true,
                supports_cancel: true,
                capabilities: AgentCapabilities {
                    read_only: true,
                    workspace_write: true,
                    ..Default::default()
                },
                ..Default::default()
            }
        }
        fn connect(&self) -> BoxFuture<'_, Result<Arc<dyn AgentAdapter>, AgentError>> {
            Box::pin(async move {
                let fake = Fake::new();
                self.adapters.lock().unwrap().push(fake.clone());
                Ok(fake as Arc<dyn AgentAdapter>)
            })
        }
    }
    fn setup() -> (AgentService, Arc<Factory>) {
        let factory = Arc::new(Factory {
            adapters: Mutex::new(vec![]),
        });
        (AgentService::new(vec![factory.clone()]).unwrap(), factory)
    }
    fn request() -> RunRequest {
        RunRequest {
            agent: "test".into(),
            cwd: std::env::current_dir().unwrap(),
            prompt: "audit".into(),
            permission: PermissionMode::ReadOnly,
            timeout_secs: None,

            ..Default::default()
        }
    }
    async fn running(service: &AgentService, id: &str) {
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                if service.status(id).unwrap().state == TaskState::Running {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
    async fn terminal(service: &AgentService, id: &str) -> TaskRecord {
        tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let r = service.status(id).unwrap();
                if r.state.is_terminal() {
                    break r;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap()
    }
    #[tokio::test]
    async fn creates_distinct_records_retains_full_answer_and_continues_thread() {
        let (s, f) = setup();
        assert_eq!(s.list().len(), 1);
        let a = s.run(request()).unwrap();
        assert_ne!(a.task_id, a.session_id);
        running(&s, &a.task_id).await;
        let full = "evidence ".repeat(20000);
        f.adapters.lock().unwrap()[0].finish(TurnOutcome::Completed, Some(&full));
        let task = terminal(&s, &a.task_id).await;
        assert_eq!(task.state, TaskState::Completed);
        assert_eq!(task.final_answer.as_deref(), Some(full.as_str()));
        let b = s
            .continue_session(ContinueRequest {
                session_id: a.session_id.clone(),
                prompt: "continue".into(),
                timeout_secs: None,

                ..Default::default()
            })
            .unwrap();
        running(&s, &b.task_id).await;
        assert_eq!(b.session_id, a.session_id);
        assert_ne!(b.task_id, a.task_id);
        // 终态后旧 adapter 已关闭；续跑在全新的 adapter 中重连并 resume 同一原生会话。
        assert_eq!(f.adapters.lock().unwrap().len(), 2);
        assert!(f.adapters.lock().unwrap()[0]
            .calls
            .lock()
            .unwrap()
            .iter()
            .all(|call| call != "resume"));
        assert!(f.adapters.lock().unwrap()[1]
            .calls
            .lock()
            .unwrap()
            .contains(&"resume".into()));
        assert_eq!(
            s.session(&a.session_id).unwrap().thread_id.as_deref(),
            Some("thread")
        );
        s.shutdown().await.unwrap();
        assert_eq!(s.status(&b.task_id).unwrap().state, TaskState::Interrupted);
    }
    #[tokio::test]
    async fn rejects_execute_empty_prompt_unknown_agent_and_unknown_records() {
        let (s, _) = setup();
        let mut r = request();
        r.permission = PermissionMode::Execute;
        assert_eq!(s.run(r).unwrap_err().code, ErrorCode::UnsupportedPermission);
        let mut r = request();
        r.prompt = " ".into();
        assert_eq!(s.run(r).unwrap_err().code, ErrorCode::InvalidRequest);
        let mut r = request();
        r.agent = "unknown".into();
        assert_eq!(s.run(r).unwrap_err().code, ErrorCode::UnknownAgent);
        assert_eq!(s.status("none").unwrap_err().code, ErrorCode::TaskNotFound);
        assert_eq!(
            s.cancel("none").await.unwrap_err().code,
            ErrorCode::TaskNotFound
        );
    }
    #[tokio::test]
    async fn rejects_same_session_overlap_but_other_sessions_run_concurrently() {
        let (s, f) = setup();
        let a = s.run(request()).unwrap();
        running(&s, &a.task_id).await;
        assert_eq!(
            s.continue_session(ContinueRequest {
                session_id: a.session_id,
                prompt: "overlap".into(),
                timeout_secs: None,

                ..Default::default()
            })
            .unwrap_err()
            .code,
            ErrorCode::Busy
        );
        let b = s.run(request()).unwrap();
        running(&s, &b.task_id).await;
        assert_eq!(f.adapters.lock().unwrap().len(), 2);
        s.shutdown().await.unwrap();
    }
    #[tokio::test]
    async fn cancellation_waits_for_scope_cleanup_then_resumes_the_same_thread_on_a_new_connection()
    {
        use std::sync::atomic::Ordering;
        let (s, factory) = setup();
        let submitted = s.run(request()).unwrap();
        running(&s, &submitted.task_id).await;
        let fake = factory.adapters.lock().unwrap()[0].clone();
        let gate = Arc::new(tokio::sync::Notify::new());
        *fake.shutdown_wait.lock().unwrap() = Some(gate.clone());
        s.cancel(&submitted.task_id).await.unwrap();
        fake.finish(TurnOutcome::Interrupted, None);
        tokio::time::timeout(Duration::from_secs(1), async {
            while fake.shutdowns.load(Ordering::SeqCst) == 0
                && !s.status(&submitted.task_id).unwrap().state.is_terminal()
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(
            !s.status(&submitted.task_id).unwrap().state.is_terminal(),
            "cancelled must wait for actual scope cleanup"
        );
        assert_eq!(
            s.session(&submitted.session_id)
                .unwrap()
                .active_task_id
                .as_deref(),
            Some(submitted.task_id.as_str())
        );
        assert_eq!(fake.shutdowns.load(Ordering::SeqCst), 1);
        *fake.shutdown_wait.lock().unwrap() = None;
        gate.notify_one();
        assert_eq!(
            terminal(&s, &submitted.task_id).await.state,
            TaskState::Cancelled
        );
        let continued = s
            .continue_session(ContinueRequest {
                session_id: submitted.session_id.clone(),
                prompt: "continue after cancellation".into(),
                timeout_secs: None,

                ..Default::default()
            })
            .unwrap();
        running(&s, &continued.task_id).await;
        let second = factory.adapters.lock().unwrap()[1].clone();
        assert_eq!(second.calls.lock().unwrap()[0], "resume");
        assert_eq!(
            s.status(&continued.task_id).unwrap().thread_id,
            Some("thread".into())
        );
        second.finish(TurnOutcome::Completed, Some("resumed"));
        assert_eq!(
            terminal(&s, &continued.task_id).await.state,
            TaskState::Completed
        );
        s.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn cancellation_cleanup_failure_does_not_claim_cancelled_or_allow_continuation() {
        let (s, factory) = setup();
        let submitted = s.run(request()).unwrap();
        running(&s, &submitted.task_id).await;
        let fake = factory.adapters.lock().unwrap()[0].clone();
        fake.fail_shutdown_once
            .store(true, std::sync::atomic::Ordering::SeqCst);
        s.cancel(&submitted.task_id).await.unwrap();
        fake.finish(TurnOutcome::Interrupted, None);
        let task = terminal(&s, &submitted.task_id).await;
        assert_eq!(task.state, TaskState::Failed);
        assert!(task.error.unwrap().message.contains("cleanup"));
        assert!(s
            .continue_session(ContinueRequest {
                session_id: submitted.session_id,
                prompt: "unsafe continuation".into(),
                timeout_secs: None,

                ..Default::default()
            })
            .is_err());
    }

    #[tokio::test]
    async fn cancellation_acknowledgement_is_not_terminal_and_completion_wins_race() {
        let (s, f) = setup();
        let a = s.run(request()).unwrap();
        running(&s, &a.task_id).await;
        assert_eq!(
            s.cancel(&a.task_id).await.unwrap().state,
            TaskState::Running
        );
        f.adapters.lock().unwrap()[0].finish(TurnOutcome::Completed, Some("complete"));
        assert_eq!(terminal(&s, &a.task_id).await.state, TaskState::Completed);
        assert_eq!(
            s.cancel(&a.task_id).await.unwrap().state,
            TaskState::Completed
        );
        s.shutdown().await.unwrap();
    }
    #[tokio::test]
    async fn queued_cancel_does_not_start_process() {
        let (s, f) = setup();
        let a = s.run(request()).unwrap();
        assert_eq!(
            s.cancel(&a.task_id).await.unwrap().state,
            TaskState::Cancelled
        );
        tokio::task::yield_now().await;
        assert!(f.adapters.lock().unwrap().is_empty());
        s.shutdown().await.unwrap();
    }
    #[tokio::test]
    async fn success_requires_answer_and_unknown_or_process_exit_are_not_success() {
        for (outcome, answer, expected) in [
            (TurnOutcome::Completed, None, TaskState::Failed),
            (TurnOutcome::Completed, Some(" "), TaskState::Failed),
            (TurnOutcome::Unknown, Some("text"), TaskState::Failed),
            (TurnOutcome::Failed, None, TaskState::Failed),
            (TurnOutcome::Cancelled, None, TaskState::Cancelled),
            (TurnOutcome::Interrupted, None, TaskState::Interrupted),
        ] {
            let (s, f) = setup();
            let a = s.run(request()).unwrap();
            running(&s, &a.task_id).await;
            f.adapters.lock().unwrap()[0].finish(outcome, answer);
            assert_eq!(terminal(&s, &a.task_id).await.state, expected);
            s.shutdown().await.unwrap();
        }
        let (s, f) = setup();
        let a = s.run(request()).unwrap();
        running(&s, &a.task_id).await;
        f.adapters.lock().unwrap()[0]
            .tx
            .send(AdapterEvent::ProcessExited {
                message: "crash".into(),
            })
            .unwrap();
        let task = terminal(&s, &a.task_id).await;
        assert_eq!(task.state, TaskState::Interrupted);
        assert_eq!(task.error.unwrap().code, ErrorCode::ProcessExited);
        s.shutdown().await.unwrap();
    }
    #[tokio::test]
    async fn shutdown_closes_connections_and_rejects_new_work() {
        let (s, f) = setup();
        let a = s.run(request()).unwrap();
        running(&s, &a.task_id).await;
        s.shutdown().await.unwrap();
        assert_eq!(s.status(&a.task_id).unwrap().state, TaskState::Interrupted);
        assert_eq!(
            f.adapters.lock().unwrap()[0]
                .shutdowns
                .load(std::sync::atomic::Ordering::SeqCst),
            1
        );
        assert_eq!(s.run(request()).unwrap_err().code, ErrorCode::Closed);
    }
    struct SlowFactory {
        entered: tokio::sync::Notify,
        release: tokio::sync::Notify,
        fake: Arc<Fake>,
    }
    impl AdapterFactory for SlowFactory {
        fn descriptor(&self) -> AgentDescriptor {
            Factory {
                adapters: Mutex::new(vec![]),
            }
            .descriptor()
        }
        fn connect(&self) -> BoxFuture<'_, Result<Arc<dyn AgentAdapter>, AgentError>> {
            Box::pin(async move {
                self.entered.notify_one();
                self.release.notified().await;
                Ok(self.fake.clone() as Arc<dyn AgentAdapter>)
            })
        }
    }
    #[tokio::test]
    async fn cancellation_during_initialization_keeps_session_busy_until_cleanup() {
        let f = Arc::new(SlowFactory {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
            fake: Fake::new(),
        });
        let s = AgentService::new(vec![f.clone()]).unwrap();
        let a = s.run(request()).unwrap();
        f.entered.notified().await;
        let cancelled = s.cancel(&a.task_id).await.unwrap();
        assert!(
            !cancelled.state.is_terminal(),
            "initializing worker still owns session"
        );
        assert_eq!(
            s.continue_session(ContinueRequest {
                session_id: a.session_id,
                prompt: "next".into(),
                timeout_secs: None,

                ..Default::default()
            })
            .unwrap_err()
            .code,
            ErrorCode::Busy
        );
        f.release.notify_one();
        assert_eq!(terminal(&s, &a.task_id).await.state, TaskState::Cancelled);
        assert!(!f.fake.calls.lock().unwrap().contains(&"turn".into()));
        s.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn process_exit_cleans_connection_and_continuation_reconnects_original_thread() {
        let (s, f) = setup();
        let a = s.run(request()).unwrap();
        running(&s, &a.task_id).await;
        f.adapters.lock().unwrap()[0]
            .tx
            .send(AdapterEvent::ProcessExited {
                message: "crash".into(),
            })
            .unwrap();
        assert_eq!(terminal(&s, &a.task_id).await.state, TaskState::Interrupted);
        assert_eq!(
            f.adapters.lock().unwrap()[0]
                .shutdowns
                .load(std::sync::atomic::Ordering::SeqCst),
            1
        );
        let b = s
            .continue_session(ContinueRequest {
                session_id: a.session_id,
                prompt: "resume".into(),
                timeout_secs: None,

                ..Default::default()
            })
            .unwrap();
        running(&s, &b.task_id).await;
        assert_eq!(f.adapters.lock().unwrap().len(), 2);
        assert!(f.adapters.lock().unwrap()[1]
            .calls
            .lock()
            .unwrap()
            .contains(&"resume".into()));
        s.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn failed_interrupt_can_be_retried_without_claiming_cancellation() {
        let (s, f) = setup();
        let a = s.run(request()).unwrap();
        running(&s, &a.task_id).await;
        f.adapters.lock().unwrap()[0]
            .fail_interrupt
            .store(true, std::sync::atomic::Ordering::SeqCst);
        assert_eq!(
            s.cancel(&a.task_id).await.unwrap_err().code,
            ErrorCode::Adapter
        );
        assert_eq!(
            s.cancel(&a.task_id).await.unwrap().state,
            TaskState::Running
        );
        assert_eq!(
            f.adapters.lock().unwrap()[0]
                .calls
                .lock()
                .unwrap()
                .iter()
                .filter(|c| c.as_str() == "interrupt")
                .count(),
            2
        );
        f.adapters.lock().unwrap()[0].finish(TurnOutcome::Interrupted, None);
        assert_eq!(terminal(&s, &a.task_id).await.state, TaskState::Cancelled);
        s.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn transport_failure_cleans_before_releasing_session_and_failed_cleanup_blocks_resume() {
        for cleanup_fails in [false, true] {
            let fake = Fake::new();
            *fake.next_error.lock().unwrap() = Some(error(ErrorCode::Adapter, "broken reader"));
            fake.fail_shutdown
                .store(cleanup_fails, std::sync::atomic::Ordering::SeqCst);
            let f = Arc::new(SlowFactory {
                entered: tokio::sync::Notify::new(),
                release: tokio::sync::Notify::new(),
                fake: fake.clone(),
            });
            let s = AgentService::new(vec![f.clone()]).unwrap();
            let a = s.run(request()).unwrap();
            f.entered.notified().await;
            f.release.notify_one();
            let task = terminal(&s, &a.task_id).await;
            assert_eq!(task.state, TaskState::Failed);
            assert!(task.error.unwrap().message.contains("broken reader"));
            assert_eq!(fake.shutdowns.load(std::sync::atomic::Ordering::SeqCst), 1);
            if cleanup_fails {
                assert_eq!(
                    s.continue_session(ContinueRequest {
                        session_id: a.session_id,
                        prompt: "resume".into(),
                        timeout_secs: None,

                        ..Default::default()
                    })
                    .unwrap_err()
                    .message,
                    "cleanup failed"
                );
            }
            s.shutdown().await.unwrap();
        }
    }
    #[tokio::test]
    async fn ignores_other_turn_events_and_retains_progress_without_truncation() {
        let (s, f) = setup();
        let a = s.run(request()).unwrap();
        running(&s, &a.task_id).await;
        let fake = f.adapters.lock().unwrap()[0].clone();
        fake.tx
            .send(AdapterEvent::TurnFinished {
                thread_id: "other".into(),
                turn_id: "turn".into(),
                outcome: TurnOutcome::Completed,
                final_answer: Some("wrong".into()),
                error: None,
            })
            .unwrap();
        let message = "source evidence ".repeat(10000);
        fake.tx
            .send(AdapterEvent::Progress {
                thread_id: "thread".into(),
                turn_id: "turn".into(),
                kind: "analysis".into(),
                message: message.clone(),
            })
            .unwrap();
        fake.tx
            .send(AdapterEvent::Progress {
                thread_id: "thread".into(),
                turn_id: "turn".into(),
                kind: "analysis".into(),
                message: "authorization: Bearer sk-secretvalue123456".into(),
            })
            .unwrap();
        fake.finish(TurnOutcome::Completed, Some("right"));
        let task = terminal(&s, &a.task_id).await;
        assert_eq!(task.final_answer.as_deref(), Some("right"));
        assert_eq!(task.events[0].message, message);
        assert!(
            !task.events[1].message.contains("sk-secretvalue123456"),
            "persisted task events must be redacted: {}",
            task.events[1].message
        );
        s.shutdown().await.unwrap();
    }
    struct EphemeralFactory {
        last: Mutex<std::sync::Weak<Fake>>,
    }
    impl AdapterFactory for EphemeralFactory {
        fn descriptor(&self) -> AgentDescriptor {
            Factory {
                adapters: Mutex::new(vec![]),
            }
            .descriptor()
        }
        fn connect(&self) -> BoxFuture<'_, Result<Arc<dyn AgentAdapter>, AgentError>> {
            Box::pin(async move {
                let fake = Fake::new();
                *self.last.lock().unwrap() = Arc::downgrade(&fake);
                Ok(fake as Arc<dyn AgentAdapter>)
            })
        }
    }
    #[tokio::test]
    async fn dropping_service_aborts_worker_and_releases_its_adapter() {
        let f = Arc::new(EphemeralFactory {
            last: Mutex::new(std::sync::Weak::new()),
        });
        let s = AgentService::new(vec![f.clone()]).unwrap();
        let a = s.run(request()).unwrap();
        running(&s, &a.task_id).await;
        let weak = f.last.lock().unwrap().clone();
        assert!(weak.upgrade().is_some());
        drop(s);
        tokio::time::timeout(Duration::from_secs(3), async {
            while weak.upgrade().is_some() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
    }
    struct ErrorFactory;
    impl AdapterFactory for ErrorFactory {
        fn descriptor(&self) -> AgentDescriptor {
            Factory {
                adapters: Mutex::new(vec![]),
            }
            .descriptor()
        }
        fn connect(&self) -> BoxFuture<'_, Result<Arc<dyn AgentAdapter>, AgentError>> {
            Box::pin(async { Err(error(ErrorCode::Adapter, "not authenticated")) })
        }
    }
    #[tokio::test]
    async fn connection_failure_is_visible_and_does_not_leave_busy_session() {
        let s = AgentService::new(vec![Arc::new(ErrorFactory)]).unwrap();
        let a = s.run(request()).unwrap();
        let task = terminal(&s, &a.task_id).await;
        assert_eq!(task.state, TaskState::Failed);
        assert_eq!(task.error.unwrap().message, "not authenticated");
        assert!(s.session(&a.session_id).unwrap().active_task_id.is_none());
        let b = s
            .continue_session(ContinueRequest {
                session_id: a.session_id,
                prompt: "retry".into(),
                timeout_secs: None,

                ..Default::default()
            })
            .unwrap();
        assert_eq!(terminal(&s, &b.task_id).await.state, TaskState::Failed);
        s.shutdown().await.unwrap();
    }

    // ---- 第二阶段：持久化 / 重启恢复 / 对账 ----

    /// 等待 worker 建立 Adapter 连接；不得在持有锁时 await，否则单线程 runtime 会死锁。
    async fn wait_for_adapter(factory: &Arc<Factory>) -> Arc<Fake> {
        loop {
            if let Some(adapter) = factory.adapters.lock().unwrap().first().cloned() {
                return adapter;
            }
            tokio::task::yield_now().await;
        }
    }

    fn sqlite_store(dir: &std::path::Path) -> Arc<dyn TaskStore> {
        let pool = crate::storage::db::init_database(&dir.to_path_buf()).unwrap();
        super::super::store::SqliteStore::new(pool)
    }

    fn persisted_session(id: &str) -> SessionRecord {
        SessionRecord {
            session_id: id.into(),
            agent: "test".into(),
            cwd: std::env::current_dir().unwrap(),
            permission: PermissionMode::ReadOnly,
            thread_id: Some("thread".into()),
            active_task_id: None,
            task_ids: vec![],
            created_at: "2026-01-01T00:00:00Z".into(),

            ..Default::default()
        }
    }

    fn persisted_task(id: &str, session_id: &str, state: TaskState) -> TaskRecord {
        TaskRecord {
            task_id: id.into(),
            session_id: session_id.into(),
            prompt: "audit".into(),
            state,
            thread_id: Some("thread".into()),
            turn_id: Some("turn".into()),
            final_answer: None,
            error: None,
            events: vec![],
            cancel_requested: false,
            created_at: "2026-01-01T00:00:00Z".into(),
            started_at: None,
            timeout_secs: None,
            finished_at: None,

            ..Default::default()
        }
    }

    #[tokio::test]
    async fn completed_result_is_readable_after_a_new_service_instance() {
        let dir = tempfile::tempdir().unwrap();
        let answer = "full audit answer ".repeat(5000);
        let task_id;
        {
            let factory = Arc::new(Factory {
                adapters: Mutex::new(vec![]),
            });
            let s =
                AgentService::with_store(vec![factory.clone()], sqlite_store(dir.path())).unwrap();
            let a = s.run(request()).unwrap();
            task_id = a.task_id.clone();
            let adapter = wait_for_adapter(&factory).await;
            // 先发出 terminal 事件再确认状态，确保写入路径真的走过。
            adapter.finish(TurnOutcome::Completed, Some(&answer));
            let task = terminal(&s, &task_id).await;
            assert_eq!(task.state, TaskState::Completed);
            s.shutdown().await.unwrap();
        }
        // 新进程/新连接池：只能从库里读到结果。
        let factory = Arc::new(Factory {
            adapters: Mutex::new(vec![]),
        });
        let reopened = AgentService::with_store(vec![factory], sqlite_store(dir.path())).unwrap();
        let task = reopened.status(&task_id).unwrap();
        assert_eq!(task.state, TaskState::Completed);
        assert_eq!(task.final_answer.as_deref(), Some(answer.as_str()));
        assert!(!task.thread_id.unwrap().is_empty());
        assert!(reopened.status(&task_id).unwrap().finished_at.is_some());
    }

    #[tokio::test]
    async fn restart_never_keeps_an_unfinished_task_running() {
        let dir = tempfile::tempdir().unwrap();
        let store = sqlite_store(dir.path());
        let mut session = persisted_session("s1");
        session.active_task_id = Some("t1".into());
        store.upsert_session(&session).unwrap();
        store
            .insert_task(&persisted_task("t1", "s1", TaskState::Running))
            .unwrap();

        let factory = Arc::new(Factory {
            adapters: Mutex::new(vec![]),
        });
        let s = AgentService::with_store(vec![factory], store.clone()).unwrap();
        let task = s.status("t1").unwrap();
        assert_eq!(task.state, TaskState::Interrupted);
        let error = task.error.unwrap();
        assert_eq!(error.code, ErrorCode::ProcessExited);
        assert!(error.message.contains("restarted"));
        assert!(s.session("s1").unwrap().active_task_id.is_none());
        // 降级必须落库，不能只改内存。
        assert_eq!(
            store.task("t1").unwrap().unwrap().state,
            TaskState::Interrupted
        );
        let again = AgentService::with_store(
            vec![Arc::new(Factory {
                adapters: Mutex::new(vec![]),
            })],
            store,
        )
        .unwrap();
        assert_eq!(again.status("t1").unwrap().state, TaskState::Interrupted);
    }

    #[tokio::test]
    async fn a_second_restart_can_still_reconcile_the_original_interrupted_turn() {
        let store = MemoryStore::new();
        store.upsert_session(&persisted_session("s1")).unwrap();
        store
            .insert_task(&persisted_task("t1", "s1", TaskState::Running))
            .unwrap();
        let factory = || {
            Arc::new(ReconcileFactory(Reconcile::Completed("confirmed"))) as Arc<dyn AdapterFactory>
        };
        drop(AgentService::with_store(vec![factory()], store.clone()).unwrap());
        let restarted_again = AgentService::with_store(vec![factory()], store).unwrap();
        assert_eq!(restarted_again.reconcile_interrupted().await.unwrap(), 1);
        assert_eq!(
            restarted_again.status("t1").unwrap().state,
            TaskState::Completed
        );
    }

    enum Reconcile {
        Completed(&'static str),
        Failed,
        Unavailable,
    }

    struct ReconcileFactory(Reconcile);
    impl AdapterFactory for ReconcileFactory {
        fn descriptor(&self) -> AgentDescriptor {
            AgentDescriptor {
                id: "test".into(),
                name: "test".into(),
                permissions: vec![PermissionMode::ReadOnly],
                supports_continuation: true,
                supports_cancel: true,

                ..Default::default()
            }
        }
        fn connect(&self) -> BoxFuture<'_, Result<Arc<dyn AgentAdapter>, AgentError>> {
            Box::pin(async { Err(error(ErrorCode::Adapter, "not used")) })
        }
        fn reconcile<'a>(
            &'a self,
            _session: &'a SessionRecord,
            _task: &'a TaskRecord,
        ) -> BoxFuture<'a, Result<Option<RecoveredTurn>, AgentError>> {
            Box::pin(async move {
                Ok(match self.0 {
                    Reconcile::Completed(answer) => Some(RecoveredTurn {
                        outcome: TurnOutcome::Completed,
                        final_answer: Some(answer.into()),
                        error: None,
                    }),
                    Reconcile::Failed => Some(RecoveredTurn {
                        outcome: TurnOutcome::Failed,
                        final_answer: None,
                        error: Some(error(ErrorCode::Adapter, "provider says failed")),
                    }),
                    Reconcile::Unavailable => None,
                })
            })
        }
    }

    #[tokio::test]
    async fn reconcile_only_completes_a_provider_confirmed_turn() {
        let dir = tempfile::tempdir().unwrap();
        let store = sqlite_store(dir.path());
        let session = persisted_session("s1");
        store.upsert_session(&session).unwrap();
        for (id, state) in [("t1", TaskState::Running), ("t2", TaskState::Queued)] {
            store.insert_task(&persisted_task(id, "s1", state)).unwrap();
        }
        let s = AgentService::with_store(
            vec![Arc::new(ReconcileFactory(Reconcile::Completed(
                "confirmed answer",
            )))],
            store.clone(),
        )
        .unwrap();
        // 恢复时先降级，避免僵死 running。
        assert_eq!(s.status("t1").unwrap().state, TaskState::Interrupted);
        assert_eq!(s.reconcile_interrupted().await.unwrap(), 2);
        let t1 = s.status("t1").unwrap();
        assert_eq!(t1.state, TaskState::Completed);
        assert_eq!(t1.final_answer.as_deref(), Some("confirmed answer"));
        assert_eq!(
            store.task("t1").unwrap().unwrap().state,
            TaskState::Completed
        );

        // provider 无法查证时保持 interrupted，不得伪装完成。
        let dir2 = tempfile::tempdir().unwrap();
        let store2 = sqlite_store(dir2.path());
        store2.upsert_session(&persisted_session("s2")).unwrap();
        store2
            .insert_task(&persisted_task("t3", "s2", TaskState::Running))
            .unwrap();
        let s2 = AgentService::with_store(
            vec![Arc::new(ReconcileFactory(Reconcile::Unavailable))],
            store2,
        )
        .unwrap();
        assert_eq!(s2.reconcile_interrupted().await.unwrap(), 0);
        assert_eq!(s2.status("t3").unwrap().state, TaskState::Interrupted);

        // provider 确认失败：按真实终局记为 failed，并保留错误。
        let dir3 = tempfile::tempdir().unwrap();
        let store3 = sqlite_store(dir3.path());
        store3.upsert_session(&persisted_session("s3")).unwrap();
        store3
            .insert_task(&persisted_task("t4", "s3", TaskState::Running))
            .unwrap();
        let s3 =
            AgentService::with_store(vec![Arc::new(ReconcileFactory(Reconcile::Failed))], store3)
                .unwrap();
        assert_eq!(s3.reconcile_interrupted().await.unwrap(), 1);
        let t4 = s3.status("t4").unwrap();
        assert_eq!(t4.state, TaskState::Failed);
        assert_eq!(t4.error.unwrap().message, "provider says failed");
    }

    #[tokio::test]
    async fn rejected_task_insert_does_not_leave_a_persisted_session_busy() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::storage::db::init_database(&dir.path().to_path_buf()).unwrap();
        pool.get().unwrap().execute_batch(
            "CREATE TRIGGER reject_task BEFORE INSERT ON agent_tasks BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
        ).unwrap();
        let store = super::super::store::SqliteStore::new(pool);
        let s = AgentService::with_store(
            vec![Arc::new(Factory {
                adapters: Mutex::new(vec![]),
            })],
            store.clone(),
        )
        .unwrap();
        assert_eq!(s.run(request()).unwrap_err().code, ErrorCode::Storage);
        assert!(store
            .load()
            .unwrap()
            .0
            .iter()
            .all(|s| s.active_task_id.is_none()));
    }

    #[tokio::test]
    async fn failed_cancel_write_does_not_apply_cancellation_in_memory() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::storage::db::init_database(&dir.path().to_path_buf()).unwrap();
        let factory = Arc::new(Factory {
            adapters: Mutex::new(vec![]),
        });
        let store = super::super::store::SqliteStore::new(pool.clone());
        let s = AgentService::with_store(vec![factory], store).unwrap();
        let a = s.run(request()).unwrap();
        running(&s, &a.task_id).await;
        pool.get().unwrap().execute_batch(
            "CREATE TRIGGER reject_cancel BEFORE UPDATE ON agent_tasks WHEN NEW.cancel_requested=1 BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
        ).unwrap();
        assert_eq!(
            s.cancel(&a.task_id).await.unwrap_err().code,
            ErrorCode::Storage
        );
        assert!(!s.status(&a.task_id).unwrap().cancel_requested);
        s.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn continuing_a_persisted_unregistered_agent_returns_unknown_agent() {
        let store = MemoryStore::new();
        store.upsert_session(&persisted_session("old")).unwrap();
        let s = AgentService::with_store(vec![], store).unwrap();
        assert_eq!(
            s.continue_session(ContinueRequest {
                session_id: "old".into(),
                prompt: "next".into(),
                timeout_secs: None,

                ..Default::default()
            })
            .unwrap_err()
            .code,
            ErrorCode::UnknownAgent
        );
    }

    #[tokio::test]
    async fn reconciliation_write_failure_does_not_report_completed() {
        let store = Arc::new(FailingStore {
            inner: MemoryStore::default(),
        });
        store.upsert_session(&persisted_session("s1")).unwrap();
        store
            .insert_task(&persisted_task("t1", "s1", TaskState::Running))
            .unwrap();
        let s = AgentService::with_store(
            vec![Arc::new(ReconcileFactory(Reconcile::Completed("answer")))],
            store.clone(),
        )
        .unwrap();
        assert_eq!(
            s.reconcile_interrupted().await.unwrap_err().code,
            ErrorCode::Storage
        );
        assert_eq!(s.status("t1").unwrap().state, TaskState::Interrupted);
        assert_eq!(
            store.task("t1").unwrap().unwrap().state,
            TaskState::Interrupted
        );
    }

    #[tokio::test]
    async fn failed_thread_mapping_write_keeps_the_persisted_mapping_authoritative() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::storage::db::init_database(&dir.path().to_path_buf()).unwrap();
        pool.get().unwrap().execute_batch(
            "CREATE TRIGGER reject_thread BEFORE UPDATE ON agent_sessions WHEN NEW.provider_session_id IS NOT NULL BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
        ).unwrap();
        let s = AgentService::with_store(
            vec![Arc::new(Factory {
                adapters: Mutex::new(vec![]),
            })],
            super::super::store::SqliteStore::new(pool),
        )
        .unwrap();
        let a = s.run(request()).unwrap();
        let task = terminal(&s, &a.task_id).await;
        assert_eq!(task.state, TaskState::Failed);
        assert_eq!(task.error.unwrap().code, ErrorCode::Storage);
        assert!(task.thread_id.is_none());
        assert!(s.session(&a.session_id).unwrap().thread_id.is_none());
        s.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn failed_running_write_does_not_publish_an_undurable_running_state() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::storage::db::init_database(&dir.path().to_path_buf()).unwrap();
        pool.get().unwrap().execute_batch(
            "CREATE TRIGGER reject_running BEFORE UPDATE ON agent_tasks WHEN NEW.status='running' BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
        ).unwrap();
        let fake = Fake::new();
        let gate = Arc::new(tokio::sync::Notify::new());
        *fake.shutdown_wait.lock().unwrap() = Some(gate.clone());
        let factory = Arc::new(SlowFactory {
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
            fake: fake.clone(),
        });
        let s = AgentService::with_store(
            vec![factory.clone()],
            super::super::store::SqliteStore::new(pool),
        )
        .unwrap();
        let a = s.run(request()).unwrap();
        factory.entered.notified().await;
        factory.release.notify_one();
        tokio::time::timeout(Duration::from_secs(2), async {
            while fake.shutdowns.load(std::sync::atomic::Ordering::SeqCst) == 0 {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(s.status(&a.task_id).unwrap().state, TaskState::Queued);
        gate.notify_one();
        assert_eq!(terminal(&s, &a.task_id).await.state, TaskState::Failed);
        s.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn terminal_storage_failure_is_visible_and_does_not_release_the_session() {
        let dir = tempfile::tempdir().unwrap();
        let pool = crate::storage::db::init_database(&dir.path().to_path_buf()).unwrap();
        let factory = Arc::new(Factory {
            adapters: Mutex::new(vec![]),
        });
        let store = super::super::store::SqliteStore::new(pool.clone());
        let s = AgentService::with_store(vec![factory.clone()], store.clone()).unwrap();
        let a = s.run(request()).unwrap();
        running(&s, &a.task_id).await;
        pool.get().unwrap().execute_batch(
            "CREATE TRIGGER reject_terminal BEFORE UPDATE ON agent_tasks WHEN NEW.status IN ('completed', 'failed', 'interrupted', 'cancelled') BEGIN SELECT RAISE(ABORT, 'disk full'); END;"
        ).unwrap();
        factory.adapters.lock().unwrap()[0].finish(TurnOutcome::Completed, Some("answer"));
        let result = tokio::time::timeout(Duration::from_secs(2), async {
            loop {
                match s.status(&a.task_id) {
                    Err(error) => break error,
                    Ok(task) if task.state.is_terminal() => {
                        panic!("undurable terminal state reported: {:?}", task.state)
                    }
                    _ => tokio::task::yield_now().await,
                }
            }
        })
        .await
        .unwrap();
        assert_eq!(result.code, ErrorCode::Storage);
        assert_eq!(
            store.task(&a.task_id).unwrap().unwrap().state,
            TaskState::Running
        );
        assert_eq!(
            s.session(&a.session_id).unwrap().active_task_id.as_deref(),
            Some(a.task_id.as_str())
        );
        assert!(s.shutdown().await.is_err());
    }

    struct FailingStore {
        inner: MemoryStore,
    }
    impl TaskStore for FailingStore {
        fn upsert_session(&self, s: &SessionRecord) -> Result<(), AgentError> {
            self.inner.upsert_session(s)
        }
        fn insert_task(&self, t: &TaskRecord) -> Result<(), AgentError> {
            self.inner.insert_task(t)
        }
        fn submit_task(&self, t: &TaskRecord, s: &SessionRecord) -> Result<(), AgentError> {
            self.inner.submit_task(t, s)
        }
        fn update_task(&self, t: &TaskRecord) -> Result<(), AgentError> {
            self.inner.update_task(t)
        }
        fn finish_task(&self, t: &TaskRecord, s: &SessionRecord) -> Result<(), AgentError> {
            if t.state == TaskState::Completed {
                return Err(error(ErrorCode::Storage, "disk full"));
            }
            self.inner.finish_task(t, s)
        }
        fn task(&self, id: &str) -> Result<Option<TaskRecord>, AgentError> {
            self.inner.task(id)
        }
        fn session(&self, id: &str) -> Result<Option<SessionRecord>, AgentError> {
            self.inner.session(id)
        }
        fn load(&self) -> Result<(Vec<SessionRecord>, Vec<TaskRecord>), AgentError> {
            self.inner.load()
        }
    }

    #[tokio::test]
    async fn a_result_that_cannot_be_persisted_is_never_reported_completed() {
        let factory = Arc::new(Factory {
            adapters: Mutex::new(vec![]),
        });
        let store: Arc<dyn TaskStore> = Arc::new(FailingStore {
            inner: MemoryStore::default(),
        });
        let s = AgentService::with_store(vec![factory.clone()], store.clone()).unwrap();
        let a = s.run(request()).unwrap();
        let adapter = wait_for_adapter(&factory).await;
        adapter.finish(TurnOutcome::Completed, Some("valuable answer"));
        let task = terminal(&s, &a.task_id).await;
        assert_eq!(task.state, TaskState::Failed);
        assert!(task.final_answer.is_none());
        assert_eq!(task.error.as_ref().unwrap().code, ErrorCode::Storage);
        assert_eq!(
            store.task(&a.task_id).unwrap().unwrap().state,
            TaskState::Failed
        );
    }

    #[tokio::test]
    async fn a_task_over_its_time_limit_is_stopped_and_marked() {
        let (service, factory) = setup();
        assert_eq!(
            service
                .run(RunRequest {
                    timeout_secs: Some(0),
                    ..request()
                })
                .unwrap_err()
                .code,
            ErrorCode::InvalidRequest
        );
        let submission = service
            .run(RunRequest {
                timeout_secs: Some(1),
                ..request()
            })
            .unwrap();
        let task = terminal(&service, &submission.task_id).await;
        assert_eq!(task.state, TaskState::Failed);
        assert!(task.error.as_ref().unwrap().timed_out);
        assert!(task.started_at.is_some());
        let fake = factory.adapters.lock().unwrap()[0].clone();
        assert_eq!(fake.shutdowns.load(std::sync::atomic::Ordering::SeqCst), 1);
        let page = service.tasks(&TaskQuery::default());
        assert_eq!(page.tasks[0].timeout_secs, Some(1));
        assert!(page.tasks[0].error.as_ref().unwrap().timed_out);
    }

    #[tokio::test]
    async fn closing_when_idle_never_interrupts_a_running_task() {
        let (service, factory) = setup();
        let submission = service.run(request()).unwrap();
        assert_eq!(service.close_if_idle(), vec![submission.task_id.clone()]);
        running(&service, &submission.task_id).await;
        factory.adapters.lock().unwrap()[0].finish(TurnOutcome::Completed, Some("done"));
        assert_eq!(
            terminal(&service, &submission.task_id).await.state,
            TaskState::Completed
        );
        assert!(service.close_if_idle().is_empty());
        // 确认空闲之后再提交，必须被拒绝，不能被随后的停止打断。
        assert_eq!(service.run(request()).unwrap_err().code, ErrorCode::Closed);
        service.shutdown().await.unwrap();
    }

    fn write_request(cwd: &Path) -> RunRequest {
        RunRequest {
            agent: "test".into(),
            cwd: cwd.to_path_buf(),
            prompt: "implement the feature".into(),
            permission: PermissionMode::WorkspaceWrite,
            timeout_secs: None,
            ..Default::default()
        }
    }

    #[tokio::test]
    async fn workspace_write_lease_changes_and_release() {
        let (s, f) = setup();
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("existing.txt"), "before").unwrap();
        let first = s.run(write_request(dir.path())).unwrap();
        running(&s, &first.task_id).await;
        // Same workspace: a second independent writer is rejected with workspace_busy.
        let busy = s.run(write_request(dir.path())).unwrap_err();
        assert_eq!(busy.code, ErrorCode::WorkspaceBusy);
        assert!(busy.message.contains(&first.task_id));
        // Concurrent read-only access to the same workspace remains allowed.
        let reader = s
            .run(RunRequest {
                agent: "test".into(),
                cwd: dir.path().to_path_buf(),
                prompt: "audit".into(),
                ..Default::default()
            })
            .unwrap();
        running(&s, &reader.task_id).await;
        // Simulate real edits made by the executing agent.
        std::fs::write(dir.path().join("existing.txt"), "after").unwrap();
        std::fs::write(dir.path().join("created.txt"), "new").unwrap();
        f.adapters.lock().unwrap()[0].finish(TurnOutcome::Completed, Some("done"));
        let done = terminal(&s, &first.task_id).await;
        assert_eq!(done.state, TaskState::Completed);
        let changes = done
            .changes
            .as_ref()
            .expect("changes report must be captured");
        let paths: Vec<&str> = changes.files.iter().map(|f| f.path.as_str()).collect();
        assert!(paths.contains(&"existing.txt"), "changes: {paths:?}");
        assert!(paths.contains(&"created.txt"), "changes: {paths:?}");
        f.adapters.lock().unwrap()[1].finish(TurnOutcome::Completed, Some("ok"));
        let _ = terminal(&s, &reader.task_id).await;
        // The lease is released after the writer reaches a terminal state.
        let second = s.run(write_request(dir.path())).unwrap();
        running(&s, &second.task_id).await;
        s.cancel(&second.task_id).await.unwrap();
        s.cancel(&reader.task_id).await.unwrap();
        s.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn caller_token_controls_inheritance_recursion_and_task_tree() {
        let (s, f) = setup();
        let dir = tempfile::tempdir().unwrap();
        let parent = s
            .run(RunRequest {
                agent: "test".into(),
                cwd: dir.path().to_path_buf(),
                prompt: "coordinate".into(),
                ..Default::default()
            })
            .unwrap();
        running(&s, &parent.task_id).await;
        let token = "caller-secret-token".to_string();
        s.inner
            .state
            .lock()
            .unwrap()
            .caller_tokens
            .insert(parent.task_id.clone(), token.clone());
        let auth = CallerAuth {
            task_id: parent.task_id.clone(),
            token: token.clone(),
        };
        // A read-only parent cannot escalate a child to workspace_write through token auth.
        let denied = s
            .run_with_caller(write_request(dir.path()), Some(auth.clone()))
            .unwrap_err();
        assert_eq!(denied.code, ErrorCode::PermissionDenied);
        // Invalid caller token is rejected, not trusted from request parameters.
        let bad = s
            .run_with_caller(
                RunRequest {
                    agent: "test".into(),
                    cwd: dir.path().to_path_buf(),
                    prompt: "child".into(),
                    ..Default::default()
                },
                Some(CallerAuth {
                    task_id: parent.task_id.clone(),
                    token: "wrong".into(),
                }),
            )
            .unwrap_err();
        assert_eq!(bad.code, ErrorCode::Unauthorized);
        // A valid read-only delegation is recorded with lineage.
        let child = s
            .run_with_caller(
                RunRequest {
                    agent: "test".into(),
                    cwd: dir.path().to_path_buf(),
                    prompt: "child".into(),
                    ..Default::default()
                },
                Some(auth),
            )
            .unwrap();
        running(&s, &child.task_id).await;
        let child_task = s.status(&child.task_id).unwrap();
        assert_eq!(
            child_task.parent_task_id.as_deref(),
            Some(parent.task_id.as_str())
        );
        assert_eq!(
            child_task.root_task_id.as_deref(),
            Some(parent.task_id.as_str())
        );
        assert_eq!(child_task.delegation_depth, 1);
        let tree = s.task_tree(&parent.task_id).unwrap();
        assert_eq!(tree.tasks.len(), 2);
        assert!(tree.tasks.iter().any(|n| n.task_id == child.task_id));
        assert_eq!(
            tree.budget.as_ref().unwrap().max_depth,
            policy::DEFAULT_MAX_DEPTH
        );
        f.adapters.lock().unwrap()[1].finish(TurnOutcome::Completed, Some("child done"));
        let _ = terminal(&s, &child.task_id).await;
        f.adapters.lock().unwrap()[0].finish(TurnOutcome::Completed, Some("parent done"));
        let _ = terminal(&s, &parent.task_id).await;
        s.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn approval_decisions_are_one_shot_expire_and_reject_acting_subtree() {
        let (s, _f) = setup();
        let dir = tempfile::tempdir().unwrap();
        let submission = s
            .run(RunRequest {
                agent: "test".into(),
                cwd: dir.path().to_path_buf(),
                prompt: "run command".into(),
                permission: PermissionMode::WorkspaceWrite,
                ..Default::default()
            })
            .unwrap();
        running(&s, &submission.task_id).await;
        let task = s.status(&submission.task_id).unwrap();
        let make = |id: &str, expires: &str| ApprovalRequestRecord {
            approval_id: id.into(),
            root_task_id: task.task_id.clone(),
            parent_task_id: None,
            task_id: task.task_id.clone(),
            session_id: task.session_id.clone(),
            run_id: task.run_id.clone(),
            agent_id: "test".into(),
            caller_id: None,
            workspace_id: task.workspace_id.clone(),
            operation: "command_execution".into(),
            requested_scope: "workspace_write".into(),
            file_targets: vec![],
            command_summary: Some("echo hi".into()),
            description: "run a command in the workspace".into(),
            risk_level: "high".into(),
            created_at: now(),
            expires_at: expires.into(),
            status: ApprovalStatus::Pending,
            decision: None,
            decided_by: None,
            decided_at: None,
        };
        let future = "2999-01-01T00:00:00+00:00";
        let pending = make("ap-1", future);
        s.inner.store.save_approval(&pending).unwrap();
        s.inner
            .state
            .lock()
            .unwrap()
            .approvals
            .insert(pending.approval_id.clone(), pending.clone());
        // Acting task subtree (including the task itself) can never approve its own escalation.
        let token = "own-token".to_string();
        s.inner
            .state
            .lock()
            .unwrap()
            .caller_tokens
            .insert(task.task_id.clone(), token.clone());
        let denied = s
            .respond_approval(
                &ApprovalRespondRequest {
                    approval_id: "ap-1".into(),
                    decision: "allow_once".into(),
                    responder: Some("self".into()),
                },
                Some(CallerAuth {
                    task_id: task.task_id.clone(),
                    token: token.clone(),
                }),
            )
            .await
            .unwrap_err();
        assert_eq!(denied.code, ErrorCode::PermissionDenied);
        // A user-level caller can approve exactly once; replay is rejected.
        let approved = s
            .respond_approval(
                &ApprovalRespondRequest {
                    approval_id: "ap-1".into(),
                    decision: "allow_once".into(),
                    responder: Some("desktop".into()),
                },
                None,
            )
            .await
            .unwrap();
        assert_eq!(approved.status, ApprovalStatus::AllowedOnce);
        assert_eq!(approved.decision, Some(GatewayApprovalDecision::AllowOnce));
        let replay = s
            .respond_approval(
                &ApprovalRespondRequest {
                    approval_id: "ap-1".into(),
                    decision: "deny".into(),
                    responder: None,
                },
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(replay.code, ErrorCode::InvalidRequest);
        // An expired request is rejected and marked expired.
        let expired = make("ap-old", "2000-01-01T00:00:00+00:00");
        s.inner.store.save_approval(&expired).unwrap();
        s.inner
            .state
            .lock()
            .unwrap()
            .approvals
            .insert(expired.approval_id.clone(), expired);
        let out = s
            .respond_approval(
                &ApprovalRespondRequest {
                    approval_id: "ap-old".into(),
                    decision: "allow_once".into(),
                    responder: None,
                },
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(out.code, ErrorCode::ApprovalExpired);
        assert_eq!(
            s.approval("ap-old").unwrap().status,
            ApprovalStatus::Expired
        );
        s.cancel(&submission.task_id).await.unwrap();
        s.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn steer_falls_back_to_follow_up_queue_in_the_same_session() {
        let (s, f) = setup();
        let dir = tempfile::tempdir().unwrap();
        let first = s
            .run(RunRequest {
                agent: "test".into(),
                cwd: dir.path().to_path_buf(),
                prompt: "main task".into(),
                ..Default::default()
            })
            .unwrap();
        running(&s, &first.task_id).await;
        // Fake adapter reports no native steer capability -> auto steer queues a follow-up.
        let response = s
            .steer(
                SteerRequest {
                    task_id: first.task_id.clone(),
                    prompt: "also handle windows".into(),
                    mode: SteerMode::Auto,
                    request_id: None,
                },
                None,
            )
            .await
            .unwrap();
        assert_eq!(response.status, SteerStatus::Queued);
        assert!(!response.native_steer);
        assert_eq!(response.queued_followups, 1);
        // Explicit native steer is refused honestly when unsupported.
        let refused = s
            .steer(
                SteerRequest {
                    task_id: first.task_id.clone(),
                    prompt: "native only".into(),
                    mode: SteerMode::Steer,
                    request_id: None,
                },
                None,
            )
            .await
            .unwrap_err();
        assert_eq!(refused.code, ErrorCode::UnsupportedCapability);
        f.adapters.lock().unwrap()[0].finish(TurnOutcome::Completed, Some("first done"));
        let _ = terminal(&s, &first.task_id).await;
        // The queued follow-up becomes a new task on the same Gateway session.
        let follow_id = tokio::time::timeout(std::time::Duration::from_secs(3), async {
            loop {
                let tasks = s.tasks(&TaskQuery::default()).tasks;
                if let Some(next) = tasks.iter().find(|t| t.task_id != first.task_id) {
                    break next.task_id.clone();
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        let follow = s.status(&follow_id).unwrap();
        assert_eq!(follow.session_id, first.session_id);
        assert_eq!(follow.prompt, "also handle windows");
        running(&s, &follow.task_id).await;
        f.adapters.lock().unwrap()[1].finish(TurnOutcome::Completed, Some("follow-up done"));
        let done = terminal(&s, &follow.task_id).await;
        assert_eq!(done.state, TaskState::Completed);
        assert_eq!(done.session_id, first.session_id);
        s.shutdown().await.unwrap();
    }

    #[tokio::test]
    async fn continue_cannot_change_permission_in_place() {
        let (s, f) = setup();
        let dir = tempfile::tempdir().unwrap();
        let task = s.run(write_request(dir.path())).unwrap();
        running(&s, &task.task_id).await;
        f.adapters.lock().unwrap()[0].finish(TurnOutcome::Completed, Some("done"));
        let _ = terminal(&s, &task.task_id).await;
        let down = s
            .continue_session(ContinueRequest {
                session_id: task.session_id.clone(),
                prompt: "continue".into(),
                permission: Some(PermissionMode::ReadOnly),
                timeout_secs: None,
                ..Default::default()
            })
            .unwrap_err();
        assert_eq!(down.code, ErrorCode::PermissionDenied);
        let same = s
            .continue_session(ContinueRequest {
                session_id: task.session_id.clone(),
                prompt: "continue".into(),
                permission: Some(PermissionMode::WorkspaceWrite),
                timeout_secs: None,
                ..Default::default()
            })
            .unwrap();
        running(&s, &same.task_id).await;
        assert_eq!(
            s.status(&same.task_id).unwrap().permission,
            PermissionMode::WorkspaceWrite
        );
        s.cancel(&same.task_id).await.unwrap();
        s.shutdown().await.unwrap();
    }
}
