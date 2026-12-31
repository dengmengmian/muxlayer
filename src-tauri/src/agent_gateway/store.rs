//! Agent Task / Session 持久化。
//!
//! SQLite 是 Agent Gateway 任务与会话状态的唯一真相源。Service 运行时的内存态是
//! 写穿缓存：每次状态变更都同步落库，重启后从库恢复。
//!
//! 与 Model Gateway 的 `gateway/session_store.rs`（模型响应缓存）完全独立：
//! 这里只存 Agent Task / Session，不复用也不修改原来的 session store。
//! 表结构见 `storage/migrations.rs` v13。
use super::protocol::*;
use crate::storage::db::DbPool;
use rusqlite::{params, Connection, OptionalExtension};
use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
};

/// Task / Session 的持久化接口。所有实现必须是幂等可重入的安全写入。
pub trait TaskStore: Send + Sync {
    fn upsert_session(&self, session: &SessionRecord) -> Result<(), AgentError>;
    fn insert_task(&self, task: &TaskRecord) -> Result<(), AgentError>;
    /// 原子提交任务与 Session 占位，失败时两者都不改变。
    fn submit_task(&self, task: &TaskRecord, session: &SessionRecord) -> Result<(), AgentError>;
    /// 回滚一次尚未真正入队的任务占位（如 request_id 幂等记录写入失败时）。
    fn delete_task(&self, task_id: &str) -> Result<(), AgentError> {
        Err(AgentError::new(
            ErrorCode::Storage,
            format!("store does not support deleting task {task_id}"),
        ))
    }
    /// 回滚首次提交失败时刚写入的空 Session 行。
    fn delete_session(&self, session_id: &str) -> Result<(), AgentError> {
        Err(AgentError::new(
            ErrorCode::Storage,
            format!("store does not support deleting session {session_id}"),
        ))
    }
    fn update_task(&self, task: &TaskRecord) -> Result<(), AgentError>;
    /// 原子完成：终态结果与 Session 占位清空在同一事务里提交。
    /// 不允许先写半个结果再宣布 Completed。
    fn finish_task(&self, task: &TaskRecord, session: &SessionRecord) -> Result<(), AgentError>;
    fn task(&self, task_id: &str) -> Result<Option<TaskRecord>, AgentError>;
    fn session(&self, session_id: &str) -> Result<Option<SessionRecord>, AgentError>;
    /// 全量装载（服务启动恢复用），按创建顺序返回。
    fn load(&self) -> Result<(Vec<SessionRecord>, Vec<TaskRecord>), AgentError>;

    // ---- 内存有界化：按需读取，避免全量历史驻留（默认实现供测试 double 使用）----
    /// 仅装载未终态任务与需要重启对账的 interrupted 任务，以及它们引用的 Session。
    fn load_unfinished(&self) -> Result<(Vec<SessionRecord>, Vec<TaskRecord>), AgentError> {
        let (sessions, tasks) = self.load()?;
        let wanted: Vec<TaskRecord> = tasks
            .into_iter()
            .filter(|task| {
                !task.state.is_terminal()
                    || (task.state == TaskState::Interrupted
                        && task.error.as_ref().is_some_and(|e| {
                            e.code == ErrorCode::ProcessExited
                                && e.message == "service restarted before the task reached a terminal state; provider execution state is unknown until reconciled"
                        }))
            })
            .collect();
        let sessions: Vec<SessionRecord> = sessions
            .into_iter()
            .filter(|session| {
                wanted
                    .iter()
                    .any(|task| task.session_id == session.session_id)
            })
            .collect();
        Ok((sessions, wanted))
    }
    /// 精简任务摘要，用于在内存淘汰历史任务后重建任务列表。
    fn task_summaries(&self) -> Result<Vec<TaskSummary>, AgentError> {
        let (sessions, tasks) = self.load()?;
        let agents: HashMap<String, String> = sessions
            .into_iter()
            .map(|session| (session.session_id, session.agent))
            .collect();
        Ok(tasks
            .iter()
            .map(|task| {
                let agent = agents
                    .get(&task.session_id)
                    .map(String::as_str)
                    .unwrap_or_default();
                TaskSummary::new(task, agent)
            })
            .collect())
    }
    /// 带 Gateway 管理 worktree 的历史任务（服务重启后内存中可能已没有）。
    fn worktree_tasks(&self) -> Result<Vec<TaskRecord>, AgentError> {
        Ok(self
            .load()?
            .1
            .into_iter()
            .filter(|task| task.worktree_path.is_some())
            .collect())
    }
    fn all_sessions(&self) -> Result<Vec<SessionRecord>, AgentError> {
        Ok(self.load()?.0)
    }
    fn approvals_filtered(
        &self,
        task_id: Option<&str>,
        status: Option<ApprovalStatus>,
        limit: usize,
    ) -> Result<Vec<ApprovalRequestRecord>, AgentError> {
        let mut records: Vec<ApprovalRequestRecord> = self
            .approvals()?
            .into_iter()
            .filter(|record| task_id.is_none_or(|task_id| task_id == record.task_id))
            .filter(|record| status.is_none_or(|status| status == record.status))
            .collect();
        records.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        records.truncate(limit.clamp(1, 500));
        Ok(records)
    }
    fn approval_by_id(
        &self,
        approval_id: &str,
    ) -> Result<Option<ApprovalRequestRecord>, AgentError> {
        Ok(self
            .approvals()?
            .into_iter()
            .find(|record| record.approval_id == approval_id))
    }
    fn active_controls(&self) -> Result<Vec<ControlRecord>, AgentError> {
        Ok(self
            .controls()?
            .into_iter()
            .filter(|control| matches!(control.status.as_str(), "queued" | "accepted"))
            .collect())
    }
    fn active_leases(&self) -> Result<Vec<WorkspaceLeaseRecord>, AgentError> {
        Ok(self
            .leases()?
            .into_iter()
            .filter(|lease| matches!(lease.state.as_str(), "active" | "orphaned"))
            .collect())
    }

    // ---- R0 追加能力：默认实现让旧测试 double 无需改动 ----
    /// 追加一条持久化事件；`seq == 0` 时由存储分配下一个 task 内单调序号。
    fn append_event(&self, event: &AgentEventRecord) -> Result<AgentEventRecord, AgentError> {
        Ok(event.clone())
    }
    fn events(
        &self,
        task_id: &str,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<AgentEventRecord>, AgentError> {
        let _ = (task_id, after_seq, limit);
        Ok(Vec::new())
    }
    fn max_event_seq(&self, task_id: &str) -> Result<u64, AgentError> {
        let _ = task_id;
        Ok(0)
    }
    fn request(&self, request_id: &str) -> Result<Option<RequestRecord>, AgentError> {
        let _ = request_id;
        Ok(None)
    }
    fn save_request(&self, record: &RequestRecord) -> Result<(), AgentError> {
        let _ = record;
        Ok(())
    }
    fn registry_state(&self, agent_id: &str) -> Result<Option<RegistryAgentState>, AgentError> {
        let _ = agent_id;
        Ok(None)
    }
    fn registry_states(&self) -> Result<Vec<RegistryAgentState>, AgentError> {
        Ok(Vec::new())
    }
    fn set_registry_state(&self, state: &RegistryAgentState) -> Result<(), AgentError> {
        let _ = state;
        Ok(())
    }
    fn discovery_cache(&self) -> Result<Vec<DiscoveryCacheRecord>, AgentError> {
        Ok(Vec::new())
    }
    fn save_discovery_cache(&self, records: &[DiscoveryCacheRecord]) -> Result<(), AgentError> {
        let _ = records;
        Ok(())
    }
    // ---- R1 追加能力：审批 / 控制输入 / Workspace Lease ----
    fn save_approval(&self, approval: &ApprovalRequestRecord) -> Result<(), AgentError> {
        let _ = approval;
        Ok(())
    }
    fn approvals(&self) -> Result<Vec<ApprovalRequestRecord>, AgentError> {
        Ok(Vec::new())
    }
    fn save_control(&self, control: &ControlRecord) -> Result<(), AgentError> {
        let _ = control;
        Ok(())
    }
    fn controls(&self) -> Result<Vec<ControlRecord>, AgentError> {
        Ok(Vec::new())
    }
    fn save_lease(&self, lease: &WorkspaceLeaseRecord) -> Result<(), AgentError> {
        let _ = lease;
        Ok(())
    }
    fn leases(&self) -> Result<Vec<WorkspaceLeaseRecord>, AgentError> {
        Ok(Vec::new())
    }
}

fn now() -> String {
    chrono::Utc::now().to_rfc3339()
}

fn store_error(what: &str, e: impl std::fmt::Display) -> AgentError {
    AgentError::new(ErrorCode::Storage, format!("{what}: {e}"))
}

fn mode_str(mode: PermissionMode) -> &'static str {
    mode.as_str()
}

fn parse_mode(raw: &str) -> Result<PermissionMode, AgentError> {
    PermissionMode::parse(raw).ok_or_else(|| store_error("session mode", format!("unknown {raw}")))
}

fn state_str(state: TaskState) -> &'static str {
    match state {
        TaskState::Queued => "queued",
        TaskState::Running => "running",
        TaskState::Completed => "completed",
        TaskState::Failed => "failed",
        TaskState::Cancelled => "cancelled",
        TaskState::Interrupted => "interrupted",
        TaskState::WaitingApproval => "waiting_approval",
    }
}

fn parse_state(raw: &str) -> Result<TaskState, AgentError> {
    Ok(match raw {
        "queued" => TaskState::Queued,
        "running" => TaskState::Running,
        "completed" => TaskState::Completed,
        "failed" => TaskState::Failed,
        "cancelled" => TaskState::Cancelled,
        "interrupted" => TaskState::Interrupted,
        "waiting_approval" => TaskState::WaitingApproval,
        other => return Err(store_error("task status", format!("unknown {other}"))),
    })
}

fn encode_events(events: &[TaskEvent]) -> Result<String, AgentError> {
    serde_json::to_string(events).map_err(|e| store_error("encode events", e))
}

fn decode_events(raw: Option<String>) -> Result<Vec<TaskEvent>, AgentError> {
    match raw {
        Some(raw) if !raw.is_empty() => {
            serde_json::from_str(&raw).map_err(|e| store_error("decode events", e))
        }
        _ => Ok(vec![]),
    }
}

fn encode_error(error: &Option<AgentError>) -> Result<Option<String>, AgentError> {
    match error {
        Some(e) => serde_json::to_string(e)
            .map(Some)
            .map_err(|e| store_error("encode error", e)),
        None => Ok(None),
    }
}

fn decode_error(raw: Option<String>) -> Result<Option<AgentError>, AgentError> {
    match raw {
        Some(raw) if !raw.is_empty() => {
            serde_json::from_str(&raw).map_err(|e| store_error("decode error", e))
        }
        _ => Ok(None),
    }
}

fn encode_optional_json<T: serde::Serialize>(
    value: &Option<T>,
) -> Result<Option<String>, AgentError> {
    match value {
        Some(value) => serde_json::to_string(value)
            .map(Some)
            .map_err(|e| store_error("encode json", e)),
        None => Ok(None),
    }
}

fn decode_optional_json<T: serde::de::DeserializeOwned>(
    raw: Option<String>,
) -> Result<Option<T>, AgentError> {
    match raw {
        Some(raw) if !raw.is_empty() => {
            serde_json::from_str(&raw).map_err(|e| store_error("decode json", e))
        }
        _ => Ok(None),
    }
}

fn encode_identity(identity: &Option<IdentityRecord>) -> Result<Option<String>, AgentError> {
    match identity {
        Some(identity) => serde_json::to_string(identity)
            .map(Some)
            .map_err(|e| store_error("encode identity", e)),
        None => Ok(None),
    }
}

fn decode_identity(raw: Option<String>) -> Result<Option<IdentityRecord>, AgentError> {
    match raw {
        Some(raw) if !raw.is_empty() => {
            serde_json::from_str(&raw).map_err(|e| store_error("decode identity", e))
        }
        _ => Ok(None),
    }
}

/// 共享的列写入逻辑；`insert` 与 `update` 的列集合完全一致，避免两条路径漂移。
fn write_task(conn: &Connection, task: &TaskRecord, insert: bool) -> Result<(), AgentError> {
    let error_json = encode_error(&task.error)?;
    let events_json = encode_events(&task.events)?;
    let identity_json = encode_identity(&task.identity)?;
    let budget_json = encode_optional_json(&task.budget)?;
    let changes_json = encode_optional_json(&task.changes)?;
    let updated = now();
    if insert {
        conn.execute(
            "INSERT INTO agent_tasks (task_id, session_id, provider_turn_id, status, prompt,
                 final_answer, error_json, events_json, cancel_requested, created_at, updated_at,
                 completed_at, started_at, timeout_secs, run_id, request_id, profile_id, model,
                 provider, reasoning_effort, caller, caller_depth, identity_json,
                 permission, root_task_id, parent_task_id, delegation_depth, workspace_id,
                 workspace_mode, worktree_path, worktree_branch, base_commit, base_tree,
                 budget_json, changes_json)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,
                     ?21,?22,?23,?24,?25,?26,?27,?28,?29,?30,?31,?32,?33,?34,?35)",
            params![
                task.task_id,
                task.session_id,
                task.turn_id,
                state_str(task.state),
                task.prompt,
                task.final_answer,
                error_json,
                events_json,
                task.cancel_requested as i64,
                task.created_at,
                updated,
                task.finished_at,
                task.started_at,
                task.timeout_secs.map(|secs| secs as i64),
                task.run_id,
                task.request_id,
                task.profile_id,
                task.model,
                task.provider,
                task.reasoning_effort,
                task.caller,
                task.caller_depth.map(|d| d as i64),
                identity_json,
                task.permission.as_str(),
                task.root_task_id,
                task.parent_task_id,
                task.delegation_depth as i64,
                task.workspace_id,
                task.workspace_mode.as_str(),
                task.worktree_path,
                task.worktree_branch,
                task.base_commit,
                task.base_tree,
                budget_json,
                changes_json,
            ],
        )
        .map_err(|e| store_error("insert task", e))?;
    } else {
        conn.execute(
            "UPDATE agent_tasks SET provider_turn_id=?2, status=?3, prompt=?4, final_answer=?5,
                 error_json=?6, events_json=?7, cancel_requested=?8, updated_at=?9, completed_at=?10,
                 started_at=?11, timeout_secs=?12, run_id=?13, request_id=?14, profile_id=?15,
                 model=?16, provider=?17, reasoning_effort=?18, caller=?19, caller_depth=?20,
                 identity_json=?21, permission=?22, root_task_id=?23, parent_task_id=?24,
                 delegation_depth=?25, workspace_id=?26, workspace_mode=?27, worktree_path=?28,
                 worktree_branch=?29, base_commit=?30, base_tree=?31, budget_json=?32,
                 changes_json=?33
             WHERE task_id=?1",
            params![
                task.task_id,
                task.turn_id,
                state_str(task.state),
                task.prompt,
                task.final_answer,
                error_json,
                events_json,
                task.cancel_requested as i64,
                updated,
                task.finished_at,
                task.started_at,
                task.timeout_secs.map(|secs| secs as i64),
                task.run_id,
                task.request_id,
                task.profile_id,
                task.model,
                task.provider,
                task.reasoning_effort,
                task.caller,
                task.caller_depth.map(|d| d as i64),
                identity_json,
                task.permission.as_str(),
                task.root_task_id,
                task.parent_task_id,
                task.delegation_depth as i64,
                task.workspace_id,
                task.workspace_mode.as_str(),
                task.worktree_path,
                task.worktree_branch,
                task.base_commit,
                task.base_tree,
                budget_json,
                changes_json,
            ],
        )
        .map_err(|e| store_error("update task", e))?;
    }
    Ok(())
}

fn write_session(
    conn: &Connection,
    session: &SessionRecord,
    insert: bool,
) -> Result<(), AgentError> {
    let updated = now();
    let cwd = session.cwd.to_string_lossy().to_string();
    if insert {
        conn.execute(
            "INSERT INTO agent_sessions (session_id, agent, provider_session_id, cwd, mode,
                 active_task_id, created_at, updated_at, installation_id, adapter_id, profile_id,
                 model, provider, reasoning_effort, workspace_id, workspace_mode)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16)",
            params![
                session.session_id,
                session.agent,
                session.thread_id,
                cwd,
                mode_str(session.permission),
                session.active_task_id,
                session.created_at,
                updated,
                session.installation_id,
                session.adapter_id,
                session.profile_id,
                session.model,
                session.provider,
                session.reasoning_effort,
                session.workspace_id,
                session.workspace_mode.as_str(),
            ],
        )
        .map_err(|e| store_error("insert session", e))?;
    } else {
        conn.execute(
            "UPDATE agent_sessions SET agent=?2, provider_session_id=?3, cwd=?4, mode=?5,
                 active_task_id=?6, updated_at=?7, installation_id=?8, adapter_id=?9, profile_id=?10,
                 model=?11, provider=?12, reasoning_effort=?13, workspace_id=?14, workspace_mode=?15
             WHERE session_id=?1",
            params![
                session.session_id,
                session.agent,
                session.thread_id,
                cwd,
                mode_str(session.permission),
                session.active_task_id,
                updated,
                session.installation_id,
                session.adapter_id,
                session.profile_id,
                session.model,
                session.provider,
                session.reasoning_effort,
                session.workspace_id,
                session.workspace_mode.as_str(),
            ],
        )
        .map_err(|e| store_error("update session", e))?;
    }
    Ok(())
}

fn read_session(row: &rusqlite::Row<'_>) -> rusqlite::Result<SessionRecord> {
    let cwd: String = row.get("cwd")?;
    let mode: String = row.get("mode")?;
    let workspace_mode: Option<String> = added_column(row, "workspace_mode")?;
    Ok(SessionRecord {
        session_id: row.get("session_id")?,
        agent: row.get("agent")?,
        cwd: PathBuf::from(cwd),
        permission: parse_mode(&mode).map_err(to_sql_error)?,
        thread_id: row.get("provider_session_id")?,
        active_task_id: row.get("active_task_id")?,
        task_ids: vec![],
        created_at: row.get("created_at")?,
        installation_id: added_column(row, "installation_id")?,
        adapter_id: added_column(row, "adapter_id")?,
        profile_id: added_column(row, "profile_id")?,
        model: added_column(row, "model")?,
        provider: added_column(row, "provider")?,
        reasoning_effort: added_column(row, "reasoning_effort")?,
        workspace_id: added_column(row, "workspace_id")?,
        workspace_mode: workspace_mode
            .as_deref()
            .and_then(WorkspaceMode::parse)
            .unwrap_or_default(),
    })
}

/// 把持久化解码错误捧回 rusqlite，避免静默兜底（silent fallback）。
fn to_sql_error(e: AgentError) -> rusqlite::Error {
    rusqlite::Error::FromSqlConversionFailure(
        0,
        rusqlite::types::Type::Text,
        Box::new(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            e.message,
        )),
    )
}

/// 后来才加的列。旧版本服务建的库里没有，按没记录处理；其它读取错误照样上报。
fn added_column<T: rusqlite::types::FromSql>(
    row: &rusqlite::Row<'_>,
    name: &str,
) -> rusqlite::Result<Option<T>> {
    match row.get(name) {
        Err(rusqlite::Error::InvalidColumnName(_)) => Ok(None),
        other => other,
    }
}

/// 服务没在跑，或版本太旧不支持列表时，只读打开它的数据库取任务列表。
/// `service_running` 为假时，库里还没结束的任务已经没有执行者，按已中断报告。
pub fn read_task_page(
    db_path: &std::path::Path,
    query: &TaskQuery,
    service_running: bool,
) -> Result<TaskPage, AgentError> {
    let summaries = read_records(db_path, None)?
        .into_iter()
        .map(|(task, agent)| TaskSummary::new(&without_executor(task, service_running), &agent));
    Ok(page_tasks(summaries, query))
}

/// 同上，取一条完整记录。
pub fn read_task_record(
    db_path: &std::path::Path,
    task_id: &str,
    service_running: bool,
) -> Result<Option<TaskRecord>, AgentError> {
    Ok(read_records(db_path, Some(task_id))?
        .pop()
        .map(|(task, _)| without_executor(task, service_running)))
}

fn without_executor(mut task: TaskRecord, service_running: bool) -> TaskRecord {
    if !service_running && !task.state.is_terminal() {
        task.state = TaskState::Interrupted;
        task.error = Some(AgentError::new(
            ErrorCode::ProcessExited,
            "agent service stopped before the task finished",
        ));
    }
    task
}

fn read_records(
    db_path: &std::path::Path,
    task_id: Option<&str>,
) -> Result<Vec<(TaskRecord, String)>, AgentError> {
    if !db_path.exists() {
        return Ok(Vec::new());
    }
    let conn = Connection::open_with_flags(
        db_path,
        rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| store_error("open task database", e))?;
    conn.busy_timeout(std::time::Duration::from_secs(2))
        .map_err(|e| store_error("open task database", e))?;
    let has_tasks = conn
        .query_row(
            "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'agent_tasks'",
            [],
            |_| Ok(()),
        )
        .optional()
        .map_err(|e| store_error("inspect task database", e))?
        .is_some();
    if !has_tasks {
        return Ok(Vec::new());
    }
    let mut stmt = conn
        .prepare(
            "SELECT t.*, s.provider_session_id AS thread_id, s.agent AS agent FROM agent_tasks t
               JOIN agent_sessions s ON s.session_id = t.session_id
              WHERE ?1 IS NULL OR t.task_id = ?1
              ORDER BY t.rowid",
        )
        .map_err(|e| store_error("prepare task list", e))?;
    let rows = stmt
        .query_map(params![task_id], |row| {
            let thread: Option<String> = row.get("thread_id")?;
            Ok((read_task(row, thread)?, row.get("agent")?))
        })
        .map_err(|e| store_error("query task list", e))?;
    rows.collect::<rusqlite::Result<_>>()
        .map_err(|e| store_error("read task list", e))
}

fn read_task(row: &rusqlite::Row<'_>, thread_id: Option<String>) -> rusqlite::Result<TaskRecord> {
    let status: String = row.get("status")?;
    let error_json: Option<String> = row.get("error_json")?;
    let events_json: Option<String> = row.get("events_json")?;
    Ok(TaskRecord {
        task_id: row.get("task_id")?,
        session_id: row.get("session_id")?,
        prompt: row.get("prompt")?,
        state: parse_state(&status).map_err(to_sql_error)?,
        thread_id,
        turn_id: row.get("provider_turn_id")?,
        final_answer: row.get("final_answer")?,
        error: decode_error(error_json).map_err(to_sql_error)?,
        events: decode_events(events_json).map_err(to_sql_error)?,
        cancel_requested: row.get::<_, i64>("cancel_requested")? != 0,
        created_at: row.get("created_at")?,
        finished_at: row.get("completed_at")?,
        started_at: added_column(row, "started_at")?,
        timeout_secs: added_column::<i64>(row, "timeout_secs")?.map(|secs| secs.max(0) as u64),
        run_id: added_column(row, "run_id")?.unwrap_or_default(),
        request_id: added_column(row, "request_id")?,
        profile_id: added_column(row, "profile_id")?,
        model: added_column(row, "model")?,
        provider: added_column(row, "provider")?,
        reasoning_effort: added_column(row, "reasoning_effort")?,
        caller: added_column(row, "caller")?,
        caller_depth: added_column::<i64>(row, "caller_depth")?.map(|d| d.max(0) as u32),
        identity: decode_identity(added_column(row, "identity_json")?).map_err(to_sql_error)?,
        permission: added_column::<String>(row, "permission")?
            .and_then(|raw| PermissionMode::parse(&raw))
            .unwrap_or_default(),
        root_task_id: added_column(row, "root_task_id")?,
        parent_task_id: added_column(row, "parent_task_id")?,
        delegation_depth: added_column::<i64>(row, "delegation_depth")?
            .map(|d| d.max(0) as u32)
            .unwrap_or(0),
        workspace_id: added_column(row, "workspace_id")?,
        workspace_mode: added_column::<String>(row, "workspace_mode")?
            .as_deref()
            .and_then(WorkspaceMode::parse)
            .unwrap_or_default(),
        worktree_path: added_column(row, "worktree_path")?,
        worktree_branch: added_column(row, "worktree_branch")?,
        base_commit: added_column(row, "base_commit")?,
        base_tree: added_column(row, "base_tree")?,
        budget: decode_optional_json(added_column(row, "budget_json")?).map_err(to_sql_error)?,
        changes: decode_optional_json(added_column(row, "changes_json")?).map_err(to_sql_error)?,
    })
}

/// MuxLayer 现有 SQLite 基础设施（`storage::db::DbPool` + migrations）。
pub struct SqliteStore {
    pool: DbPool,
}

impl SqliteStore {
    pub fn new(pool: DbPool) -> Arc<Self> {
        Arc::new(Self { pool })
    }

    fn conn(&self) -> Result<crate::storage::db::DbConn, AgentError> {
        self.pool
            .get()
            .map_err(|e| store_error("db pool unavailable", e))
    }
}

impl TaskStore for SqliteStore {
    fn upsert_session(&self, session: &SessionRecord) -> Result<(), AgentError> {
        let conn = self.conn()?;
        let exists: Option<i64> = conn
            .query_row(
                "SELECT 1 FROM agent_sessions WHERE session_id=?1",
                params![session.session_id],
                |r| r.get(0),
            )
            .optional()
            .map_err(|e| store_error("lookup session", e))?;
        write_session(&conn, session, exists.is_none())
    }

    fn insert_task(&self, task: &TaskRecord) -> Result<(), AgentError> {
        let conn = self.conn()?;
        write_task(&conn, task, true)
    }

    fn submit_task(&self, task: &TaskRecord, session: &SessionRecord) -> Result<(), AgentError> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction()
            .map_err(|e| store_error("begin submit tx", e))?;
        write_session(&tx, session, false)?;
        write_task(&tx, task, true)?;
        tx.commit().map_err(|e| store_error("commit submit tx", e))
    }

    fn delete_task(&self, task_id: &str) -> Result<(), AgentError> {
        let conn = self.conn()?;
        conn.execute(
            "DELETE FROM agent_tasks WHERE task_id = ?1",
            params![task_id],
        )
        .map_err(|e| store_error("delete rolled back task", e))?;
        Ok(())
    }

    fn delete_session(&self, session_id: &str) -> Result<(), AgentError> {
        let conn = self.conn()?;
        conn.execute(
            "DELETE FROM agent_sessions WHERE session_id = ?1",
            params![session_id],
        )
        .map_err(|e| store_error("delete rolled back session", e))?;
        Ok(())
    }

    fn update_task(&self, task: &TaskRecord) -> Result<(), AgentError> {
        let conn = self.conn()?;
        write_task(&conn, task, false)
    }

    fn finish_task(&self, task: &TaskRecord, session: &SessionRecord) -> Result<(), AgentError> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction()
            .map_err(|e| store_error("begin finish tx", e))?;
        write_task(&tx, task, false)?;
        write_session(&tx, session, false)?;
        tx.commit().map_err(|e| store_error("commit finish tx", e))
    }

    fn task(&self, task_id: &str) -> Result<Option<TaskRecord>, AgentError> {
        let conn = self.conn()?;
        conn.query_row(
            "SELECT t.*, s.provider_session_id AS thread_id FROM agent_tasks t
               JOIN agent_sessions s ON s.session_id = t.session_id
              WHERE t.task_id = ?1",
            params![task_id],
            |row| {
                let thread: Option<String> = row.get("thread_id")?;
                read_task(row, thread)
            },
        )
        .optional()
        .map_err(|e| store_error("read task", e))
    }

    fn session(&self, session_id: &str) -> Result<Option<SessionRecord>, AgentError> {
        let conn = self.conn()?;
        let mut session = conn
            .query_row(
                "SELECT * FROM agent_sessions WHERE session_id = ?1",
                params![session_id],
                read_session,
            )
            .optional()
            .map_err(|e| store_error("read session", e))?;
        if let Some(session) = session.as_mut() {
            let mut stmt = conn
                .prepare("SELECT task_id FROM agent_tasks WHERE session_id=?1 ORDER BY rowid")
                .map_err(|e| store_error("prepare task ids", e))?;
            let ids = stmt
                .query_map(params![session_id], |r| r.get::<_, String>(0))
                .map_err(|e| store_error("query task ids", e))?
                .collect::<rusqlite::Result<Vec<_>>>()
                .map_err(|e| store_error("collect task ids", e))?;
            session.task_ids = ids;
        }
        Ok(session)
    }

    fn load(&self) -> Result<(Vec<SessionRecord>, Vec<TaskRecord>), AgentError> {
        let conn = self.conn()?;
        let mut sessions = Vec::new();
        {
            let mut stmt = conn
                .prepare("SELECT * FROM agent_sessions ORDER BY created_at, rowid")
                .map_err(|e| store_error("prepare sessions", e))?;
            let rows = stmt
                .query_map([], read_session)
                .map_err(|e| store_error("query sessions", e))?;
            for row in rows {
                sessions.push(row.map_err(|e| store_error("read session row", e))?);
            }
        }
        let mut tasks = Vec::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT t.*, s.provider_session_id AS thread_id FROM agent_tasks t
                       JOIN agent_sessions s ON s.session_id = t.session_id
                      ORDER BY t.rowid",
                )
                .map_err(|e| store_error("prepare tasks", e))?;
            let rows = stmt
                .query_map([], |row| {
                    let thread: Option<String> = row.get("thread_id")?;
                    read_task(row, thread)
                })
                .map_err(|e| store_error("query tasks", e))?;
            for row in rows {
                tasks.push(row.map_err(|e| store_error("read task row", e))?);
            }
        }
        // task_ids 由有序任务关系派生，与 session 查询保持一致。
        let mut by_session: HashMap<String, Vec<String>> = HashMap::new();
        for task in &tasks {
            by_session
                .entry(task.session_id.clone())
                .or_default()
                .push(task.task_id.clone());
        }
        for session in sessions.iter_mut() {
            if let Some(ids) = by_session.get(&session.session_id) {
                session.task_ids = ids.clone();
            }
        }
        Ok((sessions, tasks))
    }

    fn load_unfinished(&self) -> Result<(Vec<SessionRecord>, Vec<TaskRecord>), AgentError> {
        let conn = self.conn()?;
        let mut tasks = Vec::new();
        {
            let mut stmt = conn
                .prepare(
                    "SELECT t.*, s.provider_session_id AS thread_id FROM agent_tasks t
                       JOIN agent_sessions s ON s.session_id = t.session_id
                      WHERE t.status NOT IN ('completed','failed','cancelled','interrupted')
                         OR (t.status = 'interrupted' AND t.error_json LIKE '%service restarted before the task reached a terminal state; provider execution state is unknown until reconciled%')
                      ORDER BY t.rowid",
                )
                .map_err(|e| store_error("prepare unfinished tasks", e))?;
            let rows = stmt
                .query_map([], |row| {
                    let thread: Option<String> = row.get("thread_id")?;
                    read_task(row, thread)
                })
                .map_err(|e| store_error("query unfinished tasks", e))?;
            for row in rows {
                tasks.push(row.map_err(|e| store_error("read unfinished task row", e))?);
            }
        }
        let mut session_ids: Vec<String> =
            tasks.iter().map(|task| task.session_id.clone()).collect();
        session_ids.sort();
        session_ids.dedup();
        let mut sessions = Vec::new();
        for session_id in session_ids {
            if let Some(session) = self.session(&session_id)? {
                sessions.push(session);
            }
        }
        Ok((sessions, tasks))
    }

    fn task_summaries(&self) -> Result<Vec<TaskSummary>, AgentError> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT t.task_id, t.session_id, t.status, substr(t.prompt, 1, 1024) AS prompt,
                        CASE WHEN t.final_answer IS NOT NULL AND trim(t.final_answer) <> '' THEN 1 ELSE 0 END AS has_answer,
                        t.error_json, t.cancel_requested, t.created_at, t.started_at, t.completed_at AS finished_at,
                        t.timeout_secs, t.permission, t.root_task_id, t.parent_task_id,
                        t.delegation_depth, t.workspace_id, t.workspace_mode, t.worktree_path,
                        t.model,
                        CASE WHEN t.changes_json IS NOT NULL AND t.changes_json <> ''
                                  AND t.changes_json NOT LIKE '%\"files\":[]%' THEN 1 ELSE 0 END AS has_changes,
                        s.agent
                   FROM agent_tasks t JOIN agent_sessions s ON s.session_id = t.session_id
                  ORDER BY t.rowid",
            )
            .map_err(|e| store_error("prepare task summaries", e))?;
        let rows = stmt
            .query_map([], |row| {
                let status: String = row.get("status")?;
                Ok((
                    row.get::<_, String>("task_id")?,
                    row.get::<_, String>("session_id")?,
                    status,
                    row.get::<_, String>("prompt")?,
                    row.get::<_, i64>("has_answer")? != 0,
                    row.get::<_, Option<String>>("error_json")?,
                    row.get::<_, i64>("cancel_requested")? != 0,
                    row.get::<_, String>("created_at")?,
                    row.get::<_, Option<String>>("started_at")?,
                    row.get::<_, Option<String>>("finished_at")?,
                    row.get::<_, Option<i64>>("timeout_secs")?,
                    row.get::<_, Option<String>>("permission")?
                        .unwrap_or_else(|| "read_only".into()),
                    row.get::<_, Option<String>>("root_task_id")?,
                    row.get::<_, Option<String>>("parent_task_id")?,
                    row.get::<_, Option<i64>>("delegation_depth")?,
                    row.get::<_, Option<String>>("workspace_id")?,
                    row.get::<_, Option<String>>("workspace_mode")?
                        .unwrap_or_else(|| "current".into()),
                    row.get::<_, Option<String>>("worktree_path")?,
                    row.get::<_, Option<String>>("model")?,
                    row.get::<_, i64>("has_changes")? != 0,
                    row.get::<_, Option<String>>("agent")?.unwrap_or_default(),
                ))
            })
            .map_err(|e| store_error("query task summaries", e))?;
        let mut out = Vec::new();
        for row in rows {
            let (
                task_id,
                session_id,
                status,
                prompt,
                has_answer,
                error_json,
                cancel_requested,
                created_at,
                started_at,
                finished_at,
                timeout_secs,
                permission,
                root_task_id,
                parent_task_id,
                delegation_depth,
                workspace_id,
                workspace_mode,
                worktree_path,
                model,
                has_changes,
                agent,
            ) = row.map_err(|e| store_error("read task summary", e))?;
            out.push(TaskSummary {
                task_id,
                session_id,
                agent,
                state: parse_state(&status)?,
                prompt_preview: super::protocol::prompt_preview(&prompt),
                cancel_requested,
                created_at,
                started_at,
                finished_at,
                timeout_secs: timeout_secs.map(|secs| secs as u32),
                has_final_answer: has_answer,
                error: decode_error(error_json)?,
                permission: parse_mode(&permission)?,
                root_task_id,
                parent_task_id,
                delegation_depth: delegation_depth.unwrap_or(0) as u32,
                workspace_id,
                workspace_mode: WorkspaceMode::parse(&workspace_mode).ok_or_else(|| {
                    store_error("workspace mode", format!("unknown {workspace_mode}"))
                })?,
                worktree_path,
                model,
                has_changes,
            });
        }
        Ok(out)
    }

    fn worktree_tasks(&self) -> Result<Vec<TaskRecord>, AgentError> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT t.*, s.provider_session_id AS thread_id FROM agent_tasks t
                   JOIN agent_sessions s ON s.session_id = t.session_id
                  WHERE t.worktree_path IS NOT NULL AND t.worktree_path <> ''
                  ORDER BY t.rowid",
            )
            .map_err(|e| store_error("prepare worktree tasks", e))?;
        let rows = stmt
            .query_map([], |row| {
                let thread: Option<String> = row.get("thread_id")?;
                read_task(row, thread)
            })
            .map_err(|e| store_error("query worktree tasks", e))?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row.map_err(|e| store_error("read worktree task row", e))?);
        }
        Ok(out)
    }

    fn all_sessions(&self) -> Result<Vec<SessionRecord>, AgentError> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare("SELECT * FROM agent_sessions ORDER BY created_at, rowid")
            .map_err(|e| store_error("prepare all sessions", e))?;
        let rows = stmt
            .query_map([], read_session)
            .map_err(|e| store_error("query all sessions", e))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| store_error("read all sessions", e))
    }

    fn approvals_filtered(
        &self,
        task_id: Option<&str>,
        status: Option<ApprovalStatus>,
        limit: usize,
    ) -> Result<Vec<ApprovalRequestRecord>, AgentError> {
        let conn = self.conn()?;
        let has_table = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='agent_approvals'",
                [],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| store_error("inspect approvals", e))?
            .is_some();
        if !has_table {
            return Ok(Vec::new());
        }
        let status_text = status.map(approval_status_str);
        let mut stmt = conn
            .prepare(
                "SELECT * FROM agent_approvals
                  WHERE (?1 IS NULL OR task_id = ?1)
                    AND (?2 IS NULL OR status = ?2)
                  ORDER BY created_at DESC, rowid DESC
                  LIMIT ?3",
            )
            .map_err(|e| store_error("prepare approvals query", e))?;
        let rows = stmt
            .query_map(
                params![task_id, status_text, limit.clamp(1, 500) as i64],
                read_approval,
            )
            .map_err(|e| store_error("query approvals", e))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| store_error("read approvals", e))
    }

    fn approval_by_id(
        &self,
        approval_id: &str,
    ) -> Result<Option<ApprovalRequestRecord>, AgentError> {
        let conn = self.conn()?;
        let has_table = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='agent_approvals'",
                [],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| store_error("inspect approvals", e))?
            .is_some();
        if !has_table {
            return Ok(None);
        }
        conn.query_row(
            "SELECT * FROM agent_approvals WHERE approval_id = ?1",
            params![approval_id],
            read_approval,
        )
        .optional()
        .map_err(|e| store_error("read approval", e))
    }

    fn active_controls(&self) -> Result<Vec<ControlRecord>, AgentError> {
        Ok(self
            .controls()?
            .into_iter()
            .filter(|control| matches!(control.status.as_str(), "queued" | "accepted"))
            .collect())
    }

    fn active_leases(&self) -> Result<Vec<WorkspaceLeaseRecord>, AgentError> {
        Ok(self
            .leases()?
            .into_iter()
            .filter(|lease| matches!(lease.state.as_str(), "active" | "orphaned"))
            .collect())
    }

    fn append_event(&self, event: &AgentEventRecord) -> Result<AgentEventRecord, AgentError> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction()
            .map_err(|e| store_error("begin event tx", e))?;
        let next_seq: i64 = tx
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) + 1 FROM agent_events WHERE task_id=?1",
                params![event.task_id],
                |r| r.get(0),
            )
            .map_err(|e| store_error("next event seq", e))?;
        let seq = if event.seq == 0 {
            next_seq.max(1) as u64
        } else {
            // 调用方明确指定序号：使用 MAX(现有序号)+1 保证单调，避免主键/唯一键冲突。
            next_seq.max(event.seq as i64) as u64
        };
        let mut stored = event.clone();
        stored.seq = seq;
        if stored.event_id.is_empty() {
            stored.event_id = uuid::Uuid::new_v4().to_string();
        }
        if stored.ts.is_empty() {
            stored.ts = now();
        }
        let payload = serde_json::to_string(&stored.payload)
            .map_err(|e| store_error("encode event payload", e))?;
        tx.execute(
            "INSERT INTO agent_events (event_id, task_id, session_id, run_id, seq, ts, kind,
                 payload_json, source, truncated)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
            params![
                stored.event_id,
                stored.task_id,
                stored.session_id,
                stored.run_id,
                stored.seq as i64,
                stored.ts,
                stored.kind,
                payload,
                stored.source,
                stored.truncated as i64,
            ],
        )
        .map_err(|e| store_error("insert event", e))?;
        tx.commit().map_err(|e| store_error("commit event tx", e))?;
        Ok(stored)
    }

    fn events(
        &self,
        task_id: &str,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<AgentEventRecord>, AgentError> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT event_id, task_id, session_id, run_id, seq, ts, kind, payload_json,
                        source, truncated
                   FROM agent_events WHERE task_id=?1 AND seq>?2 ORDER BY seq ASC LIMIT ?3",
            )
            .map_err(|e| store_error("prepare events", e))?;
        let rows = stmt
            .query_map(params![task_id, after_seq as i64, limit as i64], read_event)
            .map_err(|e| store_error("query events", e))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| store_error("read events", e))
    }

    fn max_event_seq(&self, task_id: &str) -> Result<u64, AgentError> {
        let conn = self.conn()?;
        let seq: i64 = conn
            .query_row(
                "SELECT COALESCE(MAX(seq), 0) FROM agent_events WHERE task_id=?1",
                params![task_id],
                |r| r.get(0),
            )
            .map_err(|e| store_error("max event seq", e))?;
        Ok(seq.max(0) as u64)
    }

    fn request(&self, request_id: &str) -> Result<Option<RequestRecord>, AgentError> {
        let conn = self.conn()?;
        conn.query_row(
            "SELECT request_id, task_id, session_id, fingerprint, created_at
               FROM agent_requests WHERE request_id=?1",
            params![request_id],
            |row| {
                Ok(RequestRecord {
                    request_id: row.get(0)?,
                    task_id: row.get(1)?,
                    session_id: row.get(2)?,
                    fingerprint: row.get(3)?,
                    created_at: row.get(4)?,
                })
            },
        )
        .optional()
        .map_err(|e| store_error("read request", e))
    }

    fn save_request(&self, record: &RequestRecord) -> Result<(), AgentError> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT OR IGNORE INTO agent_requests (request_id, task_id, session_id, fingerprint, created_at)
             VALUES (?1,?2,?3,?4,?5)",
            params![
                record.request_id,
                record.task_id,
                record.session_id,
                record.fingerprint,
                record.created_at
            ],
        )
        .map_err(|e| store_error("save request", e))?;
        Ok(())
    }

    fn registry_state(&self, agent_id: &str) -> Result<Option<RegistryAgentState>, AgentError> {
        let states = self.registry_states()?;
        Ok(states.into_iter().find(|s| s.agent_id == agent_id))
    }

    fn registry_states(&self) -> Result<Vec<RegistryAgentState>, AgentError> {
        let conn = self.conn()?;
        let mut stmt = conn
            .prepare(
                "SELECT agent_id, enabled, trusted_sha256, trusted_at, updated_at
                   FROM agent_registry_state ORDER BY agent_id",
            )
            .map_err(|e| store_error("prepare registry states", e))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(RegistryAgentState {
                    agent_id: row.get(0)?,
                    enabled: row.get::<_, i64>(1)? != 0,
                    trusted_sha256: row.get(2)?,
                    trusted_at: row.get(3)?,
                    updated_at: row.get(4)?,
                })
            })
            .map_err(|e| store_error("query registry states", e))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| store_error("read registry states", e))
    }

    fn set_registry_state(&self, state: &RegistryAgentState) -> Result<(), AgentError> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT OR REPLACE INTO agent_registry_state
                (agent_id, enabled, trusted_sha256, trusted_at, updated_at)
             VALUES (?1,?2,?3,?4,?5)",
            params![
                state.agent_id,
                state.enabled as i64,
                state.trusted_sha256,
                state.trusted_at,
                state.updated_at
            ],
        )
        .map_err(|e| store_error("save registry state", e))?;
        Ok(())
    }

    fn discovery_cache(&self) -> Result<Vec<DiscoveryCacheRecord>, AgentError> {
        let conn = self.conn()?;
        let has_table = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='agent_discovery_cache'",
                [],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| store_error("inspect discovery cache", e))?
            .is_some();
        if !has_table {
            return Ok(Vec::new());
        }
        let mut stmt = conn
            .prepare(
                "SELECT agent_id, status, path, realpath, version, source, error, probed_at, executable_sha256
                   FROM agent_discovery_cache ORDER BY agent_id",
            )
            .map_err(|e| store_error("prepare discovery cache", e))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(DiscoveryCacheRecord {
                    agent_id: row.get(0)?,
                    status: row.get(1)?,
                    path: row.get(2)?,
                    realpath: row.get(3)?,
                    version: row.get(4)?,
                    source: row.get(5)?,
                    error: row.get(6)?,
                    probed_at: row.get(7)?,
                    executable_sha256: row.get(8)?,
                })
            })
            .map_err(|e| store_error("query discovery cache", e))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| store_error("read discovery cache", e))
    }

    fn save_discovery_cache(&self, records: &[DiscoveryCacheRecord]) -> Result<(), AgentError> {
        let mut conn = self.conn()?;
        let tx = conn
            .transaction()
            .map_err(|e| store_error("begin discovery cache tx", e))?;
        for record in records {
            tx.execute(
                "INSERT OR REPLACE INTO agent_discovery_cache
                    (agent_id, status, path, realpath, version, source, error, probed_at, executable_sha256)
                 VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                params![
                    record.agent_id,
                    record.status,
                    record.path,
                    record.realpath,
                    record.version,
                    record.source,
                    record.error,
                    record.probed_at,
                    record.executable_sha256
                ],
            )
            .map_err(|e| store_error("save discovery cache", e))?;
        }
        tx.commit()
            .map_err(|e| store_error("commit discovery cache tx", e))
    }

    fn save_approval(&self, approval: &ApprovalRequestRecord) -> Result<(), AgentError> {
        let conn = self.conn()?;
        let file_targets =
            serde_json::to_string(&approval.file_targets).unwrap_or_else(|_| "[]".into());
        conn.execute(
            "INSERT OR REPLACE INTO agent_approvals
                (approval_id, root_task_id, parent_task_id, task_id, session_id, run_id,
                 agent_id, caller_id, workspace_id, operation, requested_scope,
                 file_targets_json, command_summary, description, risk_level, created_at,
                 expires_at, status, decision, decided_by, decided_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22)",
            params![
                approval.approval_id,
                approval.root_task_id,
                approval.parent_task_id,
                approval.task_id,
                approval.session_id,
                approval.run_id,
                approval.agent_id,
                approval.caller_id,
                approval.workspace_id,
                approval.operation,
                approval.requested_scope,
                file_targets,
                approval.command_summary,
                approval.description,
                approval.risk_level,
                approval.created_at,
                approval.expires_at,
                approval_status_str(approval.status),
                approval.decision.map(GatewayApprovalDecision::as_str),
                approval.decided_by,
                approval.decided_at,
                now(),
            ],
        )
        .map_err(|e| store_error("save approval", e))?;
        Ok(())
    }

    fn approvals(&self) -> Result<Vec<ApprovalRequestRecord>, AgentError> {
        let conn = self.conn()?;
        let has_table = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='agent_approvals'",
                [],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| store_error("inspect approvals", e))?
            .is_some();
        if !has_table {
            return Ok(Vec::new());
        }
        let mut stmt = conn
            .prepare("SELECT * FROM agent_approvals ORDER BY created_at, rowid")
            .map_err(|e| store_error("prepare approvals", e))?;
        let rows = stmt
            .query_map([], read_approval)
            .map_err(|e| store_error("query approvals", e))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| store_error("read approvals", e))
    }

    fn save_control(&self, control: &ControlRecord) -> Result<(), AgentError> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT OR REPLACE INTO agent_controls
                (control_id, task_id, session_id, mode, status, prompt, created_at, updated_at)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8)",
            params![
                control.control_id,
                control.task_id,
                control.session_id,
                control.mode,
                control.status,
                control.prompt,
                control.created_at,
                control.updated_at,
            ],
        )
        .map_err(|e| store_error("save control", e))?;
        Ok(())
    }

    fn controls(&self) -> Result<Vec<ControlRecord>, AgentError> {
        let conn = self.conn()?;
        let has_table = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='agent_controls'",
                [],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| store_error("inspect controls", e))?
            .is_some();
        if !has_table {
            return Ok(Vec::new());
        }
        let mut stmt = conn
            .prepare("SELECT * FROM agent_controls ORDER BY created_at, rowid")
            .map_err(|e| store_error("prepare controls", e))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(ControlRecord {
                    control_id: row.get("control_id")?,
                    task_id: row.get("task_id")?,
                    session_id: row.get("session_id")?,
                    mode: row.get("mode")?,
                    status: row.get("status")?,
                    prompt: row.get("prompt")?,
                    created_at: row.get("created_at")?,
                    updated_at: row.get("updated_at")?,
                })
            })
            .map_err(|e| store_error("query controls", e))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| store_error("read controls", e))
    }

    fn save_lease(&self, lease: &WorkspaceLeaseRecord) -> Result<(), AgentError> {
        let conn = self.conn()?;
        conn.execute(
            "INSERT OR REPLACE INTO agent_workspace_leases
                (lease_id, workspace_id, canonical_path, mode, owner_task_id, root_task_id,
                 worktree_path, branch, created_at, renewed_at, expires_at, state)
             VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12)",
            params![
                lease.lease_id,
                lease.workspace_id,
                lease.canonical_path,
                lease.mode,
                lease.owner_task_id,
                lease.root_task_id,
                lease.worktree_path,
                lease.branch,
                lease.created_at,
                lease.renewed_at,
                lease.expires_at,
                lease.state,
            ],
        )
        .map_err(|e| store_error("save lease", e))?;
        Ok(())
    }

    fn leases(&self) -> Result<Vec<WorkspaceLeaseRecord>, AgentError> {
        let conn = self.conn()?;
        let has_table = conn
            .query_row(
                "SELECT 1 FROM sqlite_master WHERE type='table' AND name='agent_workspace_leases'",
                [],
                |_| Ok(()),
            )
            .optional()
            .map_err(|e| store_error("inspect leases", e))?
            .is_some();
        if !has_table {
            return Ok(Vec::new());
        }
        let mut stmt = conn
            .prepare("SELECT * FROM agent_workspace_leases ORDER BY created_at, rowid")
            .map_err(|e| store_error("prepare leases", e))?;
        let rows = stmt
            .query_map([], |row| {
                Ok(WorkspaceLeaseRecord {
                    lease_id: row.get("lease_id")?,
                    workspace_id: row.get("workspace_id")?,
                    canonical_path: row.get("canonical_path")?,
                    mode: row.get("mode")?,
                    owner_task_id: row.get("owner_task_id")?,
                    root_task_id: row.get("root_task_id")?,
                    worktree_path: row.get("worktree_path")?,
                    branch: row.get("branch")?,
                    created_at: row.get("created_at")?,
                    renewed_at: row.get("renewed_at")?,
                    expires_at: row.get("expires_at")?,
                    state: row.get("state")?,
                })
            })
            .map_err(|e| store_error("query leases", e))?;
        rows.collect::<rusqlite::Result<Vec<_>>>()
            .map_err(|e| store_error("read leases", e))
    }
}

fn approval_status_str(status: ApprovalStatus) -> &'static str {
    match status {
        ApprovalStatus::Pending => "pending",
        ApprovalStatus::AllowedOnce => "allowed_once",
        ApprovalStatus::AllowedTask => "allowed_task",
        ApprovalStatus::Denied => "denied",
        ApprovalStatus::Cancelled => "cancelled",
        ApprovalStatus::Expired => "expired",
    }
}

fn parse_approval_status(raw: &str) -> Option<ApprovalStatus> {
    Some(match raw {
        "pending" => ApprovalStatus::Pending,
        "allowed_once" => ApprovalStatus::AllowedOnce,
        "allowed_task" => ApprovalStatus::AllowedTask,
        "denied" => ApprovalStatus::Denied,
        "cancelled" => ApprovalStatus::Cancelled,
        "expired" => ApprovalStatus::Expired,
        _ => return None,
    })
}

fn read_approval(row: &rusqlite::Row<'_>) -> rusqlite::Result<ApprovalRequestRecord> {
    let file_targets_json: String = row.get("file_targets_json")?;
    let file_targets = serde_json::from_str(&file_targets_json).unwrap_or_default();
    let status_raw: String = row.get("status")?;
    let decision_raw: Option<String> = row.get("decision")?;
    Ok(ApprovalRequestRecord {
        approval_id: row.get("approval_id")?,
        root_task_id: row.get("root_task_id")?,
        parent_task_id: row.get("parent_task_id")?,
        task_id: row.get("task_id")?,
        session_id: row.get("session_id")?,
        run_id: row.get("run_id")?,
        agent_id: row.get("agent_id")?,
        caller_id: row.get("caller_id")?,
        workspace_id: row.get("workspace_id")?,
        operation: row.get("operation")?,
        requested_scope: row.get("requested_scope")?,
        file_targets,
        command_summary: row.get("command_summary")?,
        description: row.get("description")?,
        risk_level: row.get("risk_level")?,
        created_at: row.get("created_at")?,
        expires_at: row.get("expires_at")?,
        status: parse_approval_status(&status_raw).unwrap_or_default(),
        decision: decision_raw
            .as_deref()
            .and_then(GatewayApprovalDecision::parse),
        decided_by: row.get("decided_by")?,
        decided_at: row.get("decided_at")?,
    })
}

fn read_event(row: &rusqlite::Row<'_>) -> rusqlite::Result<AgentEventRecord> {
    let payload_json: String = row.get("payload_json")?;
    let payload = serde_json::from_str(&payload_json)
        .map_err(|e| to_sql_error(store_error("decode event payload", e)))?;
    Ok(AgentEventRecord {
        event_id: row.get("event_id")?,
        task_id: row.get("task_id")?,
        session_id: row.get("session_id")?,
        run_id: row.get("run_id")?,
        seq: row.get::<_, i64>("seq")?.max(0) as u64,
        ts: row.get("ts")?,
        kind: row.get("kind")?,
        payload,
        source: row.get("source")?,
        truncated: row.get::<_, i64>("truncated")? != 0,
    })
}

/// 纯内存实现：用于 `AgentService::new` 与单元测试。生产服务必须使用 SqliteStore。
#[derive(Default)]
pub struct MemoryStore {
    sessions: Mutex<HashMap<String, SessionRecord>>,
    tasks: Mutex<HashMap<String, TaskRecord>>,
    events: Mutex<Vec<AgentEventRecord>>,
    requests: Mutex<HashMap<String, RequestRecord>>,
    registry_states: Mutex<HashMap<String, RegistryAgentState>>,
    discovery_cache: Mutex<HashMap<String, DiscoveryCacheRecord>>,
    approvals: Mutex<HashMap<String, ApprovalRequestRecord>>,
    controls: Mutex<HashMap<String, ControlRecord>>,
    leases: Mutex<HashMap<String, WorkspaceLeaseRecord>>,
}

impl MemoryStore {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }
}

impl TaskStore for MemoryStore {
    fn upsert_session(&self, session: &SessionRecord) -> Result<(), AgentError> {
        self.sessions
            .lock()
            .unwrap()
            .insert(session.session_id.clone(), session.clone());
        Ok(())
    }
    fn insert_task(&self, task: &TaskRecord) -> Result<(), AgentError> {
        self.tasks
            .lock()
            .unwrap()
            .insert(task.task_id.clone(), task.clone());
        Ok(())
    }
    fn submit_task(&self, task: &TaskRecord, session: &SessionRecord) -> Result<(), AgentError> {
        let mut sessions = self.sessions.lock().unwrap();
        let mut tasks = self.tasks.lock().unwrap();
        sessions.insert(session.session_id.clone(), session.clone());
        tasks.insert(task.task_id.clone(), task.clone());
        Ok(())
    }
    fn delete_task(&self, task_id: &str) -> Result<(), AgentError> {
        self.tasks.lock().unwrap().remove(task_id);
        self.events
            .lock()
            .unwrap()
            .retain(|event| event.task_id != task_id);
        self.requests
            .lock()
            .unwrap()
            .retain(|_, request| request.task_id != task_id);
        Ok(())
    }
    fn delete_session(&self, session_id: &str) -> Result<(), AgentError> {
        self.sessions.lock().unwrap().remove(session_id);
        Ok(())
    }
    fn update_task(&self, task: &TaskRecord) -> Result<(), AgentError> {
        self.tasks
            .lock()
            .unwrap()
            .insert(task.task_id.clone(), task.clone());
        Ok(())
    }
    fn finish_task(&self, task: &TaskRecord, session: &SessionRecord) -> Result<(), AgentError> {
        self.upsert_session(session)?;
        self.update_task(task)
    }
    fn task(&self, task_id: &str) -> Result<Option<TaskRecord>, AgentError> {
        Ok(self.tasks.lock().unwrap().get(task_id).cloned())
    }
    fn session(&self, session_id: &str) -> Result<Option<SessionRecord>, AgentError> {
        Ok(self.sessions.lock().unwrap().get(session_id).cloned())
    }
    fn load(&self) -> Result<(Vec<SessionRecord>, Vec<TaskRecord>), AgentError> {
        let sessions = self.sessions.lock().unwrap();
        let tasks = self.tasks.lock().unwrap();
        let mut sessions: Vec<_> = sessions.values().cloned().collect();
        sessions.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        let mut tasks: Vec<_> = tasks.values().cloned().collect();
        tasks.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        for session in sessions.iter_mut() {
            session.task_ids = tasks
                .iter()
                .filter(|t| t.session_id == session.session_id)
                .map(|t| t.task_id.clone())
                .collect();
        }
        Ok((sessions, tasks))
    }

    fn append_event(&self, event: &AgentEventRecord) -> Result<AgentEventRecord, AgentError> {
        let mut events = self.events.lock().unwrap();
        let max_seq = events
            .iter()
            .filter(|e| e.task_id == event.task_id)
            .map(|e| e.seq)
            .max()
            .unwrap_or(0);
        let mut stored = event.clone();
        stored.seq = if event.seq == 0 {
            max_seq + 1
        } else {
            max_seq.max(event.seq)
        };
        if stored.event_id.is_empty() {
            stored.event_id = uuid::Uuid::new_v4().to_string();
        }
        if stored.ts.is_empty() {
            stored.ts = now();
        }
        events.push(stored.clone());
        Ok(stored)
    }

    fn events(
        &self,
        task_id: &str,
        after_seq: u64,
        limit: usize,
    ) -> Result<Vec<AgentEventRecord>, AgentError> {
        let events = self.events.lock().unwrap();
        let mut found: Vec<_> = events
            .iter()
            .filter(|e| e.task_id == task_id && e.seq > after_seq)
            .cloned()
            .collect();
        found.sort_by_key(|e| e.seq);
        found.truncate(limit);
        Ok(found)
    }

    fn max_event_seq(&self, task_id: &str) -> Result<u64, AgentError> {
        Ok(self
            .events
            .lock()
            .unwrap()
            .iter()
            .filter(|e| e.task_id == task_id)
            .map(|e| e.seq)
            .max()
            .unwrap_or(0))
    }

    fn request(&self, request_id: &str) -> Result<Option<RequestRecord>, AgentError> {
        Ok(self.requests.lock().unwrap().get(request_id).cloned())
    }

    fn save_request(&self, record: &RequestRecord) -> Result<(), AgentError> {
        self.requests
            .lock()
            .unwrap()
            .entry(record.request_id.clone())
            .or_insert_with(|| record.clone());
        Ok(())
    }

    fn registry_state(&self, agent_id: &str) -> Result<Option<RegistryAgentState>, AgentError> {
        Ok(self.registry_states.lock().unwrap().get(agent_id).cloned())
    }

    fn registry_states(&self) -> Result<Vec<RegistryAgentState>, AgentError> {
        Ok(self
            .registry_states
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect())
    }

    fn set_registry_state(&self, state: &RegistryAgentState) -> Result<(), AgentError> {
        self.registry_states
            .lock()
            .unwrap()
            .insert(state.agent_id.clone(), state.clone());
        Ok(())
    }

    fn save_approval(&self, approval: &ApprovalRequestRecord) -> Result<(), AgentError> {
        self.approvals
            .lock()
            .unwrap()
            .insert(approval.approval_id.clone(), approval.clone());
        Ok(())
    }

    fn approvals(&self) -> Result<Vec<ApprovalRequestRecord>, AgentError> {
        let mut values: Vec<_> = self.approvals.lock().unwrap().values().cloned().collect();
        values.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        Ok(values)
    }

    fn save_control(&self, control: &ControlRecord) -> Result<(), AgentError> {
        self.controls
            .lock()
            .unwrap()
            .insert(control.control_id.clone(), control.clone());
        Ok(())
    }

    fn controls(&self) -> Result<Vec<ControlRecord>, AgentError> {
        let mut values: Vec<_> = self.controls.lock().unwrap().values().cloned().collect();
        values.sort_by(|a, b| a.created_at.cmp(&b.created_at));
        Ok(values)
    }

    fn save_lease(&self, lease: &WorkspaceLeaseRecord) -> Result<(), AgentError> {
        self.leases
            .lock()
            .unwrap()
            .insert(lease.lease_id.clone(), lease.clone());
        Ok(())
    }

    fn leases(&self) -> Result<Vec<WorkspaceLeaseRecord>, AgentError> {
        Ok(self.leases.lock().unwrap().values().cloned().collect())
    }

    fn discovery_cache(&self) -> Result<Vec<DiscoveryCacheRecord>, AgentError> {
        Ok(self
            .discovery_cache
            .lock()
            .unwrap()
            .values()
            .cloned()
            .collect())
    }

    fn save_discovery_cache(&self, records: &[DiscoveryCacheRecord]) -> Result<(), AgentError> {
        let mut cache = self.discovery_cache.lock().unwrap();
        for record in records {
            cache.insert(record.agent_id.clone(), record.clone());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pool(dir: &std::path::Path) -> DbPool {
        crate::storage::db::init_database(&dir.to_path_buf()).expect("init db")
    }

    fn session(id: &str) -> SessionRecord {
        SessionRecord {
            session_id: id.into(),
            agent: "codex-native".into(),
            cwd: PathBuf::from("/tmp"),
            permission: PermissionMode::ReadOnly,
            thread_id: None,
            active_task_id: None,
            task_ids: vec![],
            created_at: "2026-01-01T00:00:00Z".into(),

            ..Default::default()
        }
    }

    fn task(id: &str, session_id: &str) -> TaskRecord {
        TaskRecord {
            task_id: id.into(),
            session_id: session_id.into(),
            prompt: "audit".into(),
            state: TaskState::Queued,
            thread_id: None,
            turn_id: None,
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

    #[test]
    fn migration_creates_agent_tables_without_bumping_user_version() {
        let dir = tempfile::tempdir().unwrap();
        let pool = pool(dir.path());
        let conn = pool.get().unwrap();
        for table in ["agent_sessions", "agent_tasks"] {
            let found: i64 = conn
                .query_row(
                    "SELECT count(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    params![table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(found, 1, "{table} missing");
        }
        let version: u32 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .unwrap();
        // 新增表不能 bump user_version：2.0.5 及更早版本看到更高版本会拒绝启动。
        assert_eq!(version, 12);
        // 幂等：再跑一次不能报错（升级路径与全新安装共用）。
        drop(conn);
        crate::storage::db::init_database(&dir.path().to_path_buf()).unwrap();
    }

    #[test]
    fn task_row_requires_an_existing_session() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::new(pool(dir.path()));
        let err = store
            .insert_task(&task("t1", "missing-session"))
            .expect_err("foreign key must reject orphan task");
        assert_eq!(err.code, ErrorCode::Storage);
    }

    #[test]
    fn session_and_task_round_trip_including_final_answer() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::new(pool(dir.path()));
        let mut s = session("s1");
        store.upsert_session(&s).unwrap();
        let mut t = task("t1", "s1");
        store.insert_task(&t).unwrap();

        s.thread_id = Some("thread-1".into());
        s.active_task_id = Some("t1".into());
        store.upsert_session(&s).unwrap();
        t.thread_id = Some("thread-1".into());
        t.turn_id = Some("turn-1".into());
        t.state = TaskState::Running;
        t.cancel_requested = true;
        t.events.push(TaskEvent {
            kind: "item/started".into(),
            message: "reading".into(),
        });
        store.update_task(&t).unwrap();

        t.state = TaskState::Completed;
        t.final_answer = Some("final answer\nwith newline".into());
        t.finished_at = Some("2026-01-01T00:01:00Z".into());
        let mut done_session = s.clone();
        done_session.active_task_id = None;
        store.finish_task(&t, &done_session).unwrap();

        let stored = store.task("t1").unwrap().unwrap();
        assert_eq!(stored.state, TaskState::Completed);
        assert_eq!(
            stored.final_answer.as_deref(),
            Some("final answer\nwith newline")
        );
        assert_eq!(stored.turn_id.as_deref(), Some("turn-1"));
        assert_eq!(stored.thread_id.as_deref(), Some("thread-1"));
        assert!(stored.cancel_requested);
        assert_eq!(stored.events.len(), 1);
        assert_eq!(stored.finished_at.as_deref(), Some("2026-01-01T00:01:00Z"));

        let stored_session = store.session("s1").unwrap().unwrap();
        assert_eq!(stored_session.thread_id.as_deref(), Some("thread-1"));
        assert!(stored_session.active_task_id.is_none());
        assert_eq!(stored_session.task_ids, vec!["t1".to_string()]);
    }

    #[test]
    fn completed_result_survives_a_new_store_instance() {
        let dir = tempfile::tempdir().unwrap();
        {
            let store = SqliteStore::new(pool(dir.path()));
            let s = session("s1");
            store.upsert_session(&s).unwrap();
            let mut t = task("t1", "s1");
            store.insert_task(&t).unwrap();
            t.state = TaskState::Completed;
            t.final_answer = Some("durable answer".into());
            t.finished_at = Some("2026-01-01T00:01:00Z".into());
            store.finish_task(&t, &s).unwrap();
        }
        let reopened = SqliteStore::new(pool(dir.path()));
        let (sessions, tasks) = reopened.load().unwrap();
        assert_eq!(sessions.len(), 1);
        assert_eq!(tasks.len(), 1);
        assert_eq!(tasks[0].state, TaskState::Completed);
        assert_eq!(tasks[0].final_answer.as_deref(), Some("durable answer"));
        assert_eq!(sessions[0].task_ids, vec!["t1".to_string()]);
    }

    #[test]
    fn error_and_state_are_decoded_not_silently_dropped() {
        let dir = tempfile::tempdir().unwrap();
        let store = SqliteStore::new(pool(dir.path()));
        store.upsert_session(&session("s1")).unwrap();
        let mut t = task("t1", "s1");
        store.insert_task(&t).unwrap();
        t.state = TaskState::Failed;
        t.error = Some(AgentError::new(ErrorCode::Adapter, "boom"));
        store.update_task(&t).unwrap();
        let stored = store.task("t1").unwrap().unwrap();
        assert_eq!(stored.error.unwrap().code, ErrorCode::Adapter);

        // 手工写入非法 status：必须报错，而不是悄悄映射成别的状态。
        let conn = store.conn().unwrap();
        conn.execute(
            "UPDATE agent_tasks SET status='weird' WHERE task_id='t1'",
            [],
        )
        .unwrap();
        assert!(store.task("t1").is_err());
    }

    #[test]
    fn memory_store_loads_in_creation_order() {
        let store = MemoryStore::new();
        let mut s = session("s1");
        store.upsert_session(&s).unwrap();
        for (id, created) in [
            ("t2", "2026-01-01T00:00:02Z"),
            ("t1", "2026-01-01T00:00:01Z"),
        ] {
            let mut t = task(id, "s1");
            t.created_at = created.into();
            store.insert_task(&t).unwrap();
            s.task_ids.push(id.into());
        }
        let (_, tasks) = store.load().unwrap();
        assert_eq!(
            tasks.iter().map(|t| t.task_id.as_str()).collect::<Vec<_>>(),
            vec!["t1", "t2"]
        );
    }

    #[test]
    fn the_task_list_can_be_read_while_the_service_is_stopped() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agentgate.db");
        let query = TaskQuery::default();
        assert!(read_task_page(&path, &query, false)
            .unwrap()
            .tasks
            .is_empty());
        let store =
            SqliteStore::new(crate::storage::db::init_database(&dir.path().into()).unwrap());
        store.upsert_session(&session("s1")).unwrap();
        let mut running = task("t1", "s1");
        running.state = TaskState::Running;
        running.started_at = Some("2026-01-01T00:00:01Z".into());
        running.timeout_secs = Some(60);
        store.insert_task(&running).unwrap();

        let live = read_task_page(&path, &query, true).unwrap();
        assert_eq!(live.tasks[0].state, TaskState::Running);
        assert_eq!(live.tasks[0].started_at, running.started_at);
        assert_eq!(live.tasks[0].timeout_secs, Some(60));
        // 没有服务就没有执行者，不能继续显示「运行中」；但也不改库。
        let stopped = read_task_page(&path, &query, false).unwrap();
        assert_eq!(stopped.tasks[0].state, TaskState::Interrupted);
        assert_eq!(stopped.running, 0);
        assert_eq!(store.task("t1").unwrap().unwrap().state, TaskState::Running);
        assert!(read_task_record(&path, "missing", false).unwrap().is_none());
    }

    #[test]
    fn a_task_database_from_an_older_version_is_still_listed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("agentgate.db");
        let conn = Connection::open(&path).unwrap();
        conn.execute_batch(
            "CREATE TABLE agent_sessions (session_id TEXT PRIMARY KEY, agent TEXT,
                provider_session_id TEXT, cwd TEXT, mode TEXT, active_task_id TEXT,
                created_at TEXT, updated_at TEXT);
             CREATE TABLE agent_tasks (task_id TEXT PRIMARY KEY, session_id TEXT,
                provider_turn_id TEXT, status TEXT, prompt TEXT, final_answer TEXT,
                error_json TEXT, events_json TEXT, cancel_requested INTEGER, created_at TEXT,
                updated_at TEXT, completed_at TEXT);
             INSERT INTO agent_sessions VALUES ('s','codex-native',NULL,'/','read_only',NULL,'1','1');
             INSERT INTO agent_tasks VALUES ('t','s',NULL,'completed','p','a',NULL,'[]',0,'1','1','2');",
        )
        .unwrap();
        let page = read_task_page(&path, &TaskQuery::default(), false).unwrap();
        assert_eq!(page.tasks[0].state, TaskState::Completed);
        assert_eq!(page.tasks[0].started_at, None);
    }
}
