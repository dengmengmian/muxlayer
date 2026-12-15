//! CodeLeveler 命令的操作台账。
//!
//! 每条会改变会话的命令在发出之前先落一行，结果回来再更新。应用重启后仍停在
//! 「已提交」的行只能说明命令发出过，改记为结果未知，绝不重发。
//! 台账不存正文，只存指纹。

use std::sync::{Arc, Mutex};

use rusqlite::{params, Connection, OptionalExtension, Row};
use serde::{Deserialize, Serialize};
use specta::Type;

use crate::storage::db::DbPool;

/// 建表语句。迁移和内存台账共用一份，避免两处列定义漂移。
pub const OPERATIONS_DDL: &str = "
    CREATE TABLE IF NOT EXISTS session_host_operations (
        agent TEXT NOT NULL,
        native_session_id TEXT NOT NULL,
        namespace TEXT NOT NULL,
        operation_id TEXT NOT NULL,
        kind TEXT NOT NULL,
        generation INTEGER NOT NULL,
        fingerprint TEXT NOT NULL,
        target TEXT NOT NULL,
        pre_sequence INTEGER,
        pre_user_count INTEGER NOT NULL DEFAULT 0,
        state TEXT NOT NULL,
        error_code TEXT,
        result_session_id TEXT,
        acknowledged_at TEXT,
        submitted_at TEXT NOT NULL,
        updated_at TEXT NOT NULL,
        PRIMARY KEY (agent, native_session_id, namespace, operation_id)
    );
    CREATE INDEX IF NOT EXISTS idx_session_host_operations_state
        ON session_host_operations(state, submitted_at);
";

const KEEP_SETTLED_DAYS: i64 = 30;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperationKind {
    CreateSession,
    OpenSession,
    Send,
    ResumeTask,
    Interrupt,
    Approval,
    Clarification,
}

impl OperationKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::CreateSession => "create_session",
            Self::OpenSession => "open_session",
            Self::Send => "send",
            Self::ResumeTask => "resume_task",
            Self::Interrupt => "interrupt",
            Self::Approval => "approval",
            Self::Clarification => "clarification",
        }
    }

    fn parse(value: &str) -> Option<Self> {
        [
            Self::CreateSession,
            Self::OpenSession,
            Self::Send,
            Self::ResumeTask,
            Self::Interrupt,
            Self::Approval,
            Self::Clarification,
        ]
        .into_iter()
        .find(|kind| kind.as_str() == value)
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, Type, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum OperationState {
    /// 已发出，还没有结果。
    Submitted,
    /// Runtime 确认收到，或由权威快照对账确认。
    Confirmed,
    /// 明确没有执行：没连上，或被 Runtime 拒绝。
    Failed,
    /// 可能执行了也可能没有。不会自动重发。
    Unknown,
}

impl OperationState {
    fn as_str(self) -> &'static str {
        match self {
            Self::Submitted => "submitted",
            Self::Confirmed => "confirmed",
            Self::Failed => "failed",
            Self::Unknown => "unknown",
        }
    }

    fn parse(value: &str) -> Self {
        match value {
            "submitted" => Self::Submitted,
            "confirmed" => Self::Confirmed,
            "failed" => Self::Failed,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionScope {
    pub agent: String,
    pub native_session_id: String,
    pub namespace: String,
}

#[derive(Debug, Clone)]
pub struct OperationRecord {
    pub scope: SessionScope,
    pub operation_id: String,
    pub kind: OperationKind,
    pub generation: u64,
    pub fingerprint: String,
    /// 对账用的目标：审批和澄清是请求编号，发消息是正文指纹。
    pub target: String,
    pub pre_sequence: Option<i64>,
    pub pre_user_count: usize,
    pub state: OperationState,
    pub error_code: Option<String>,
    pub result_session_id: Option<String>,
    pub acknowledged: bool,
    pub submitted_at: String,
    pub updated_at: String,
}

/// 给界面看的一条操作记录。
#[derive(Debug, Clone, Serialize, Deserialize, Type, PartialEq, Eq)]
pub struct SessionOperation {
    pub operation_id: String,
    pub kind: OperationKind,
    pub state: OperationState,
    pub generation: u32,
    pub error_code: Option<String>,
    /// 用户已经知道这条结果未知，不再计入待处理。
    pub acknowledged: bool,
    pub submitted_at: String,
    pub updated_at: String,
}

impl From<&OperationRecord> for SessionOperation {
    fn from(record: &OperationRecord) -> Self {
        Self {
            operation_id: record.operation_id.clone(),
            kind: record.kind,
            state: record.state,
            generation: record.generation as u32,
            error_code: record.error_code.clone(),
            acknowledged: record.acknowledged,
            submitted_at: record.submitted_at.clone(),
            updated_at: record.updated_at.clone(),
        }
    }
}

#[derive(Clone)]
enum Store {
    Pool(DbPool),
    Memory(Arc<Mutex<Connection>>),
    /// 应用数据库接不上。此时一律不发命令，宁可不可用也不丢记录。
    Unavailable(String),
}

#[derive(Clone)]
pub struct Ledger {
    store: Store,
}

impl Ledger {
    /// 没有接入应用数据库时使用，进程退出即丢失。
    pub fn in_memory() -> Self {
        let conn = Connection::open_in_memory().expect("in-memory sqlite is always available");
        conn.execute_batch(OPERATIONS_DDL)
            .expect("operation ledger schema is valid");
        Self {
            store: Store::Memory(Arc::new(Mutex::new(conn))),
        }
    }

    pub fn unavailable(reason: String) -> Self {
        Self {
            store: Store::Unavailable(reason),
        }
    }

    /// 接入应用数据库。上一次运行没等到结果的命令一律改记为结果未知。
    pub fn persistent(pool: DbPool) -> Result<Self, String> {
        let ledger = Self {
            store: Store::Pool(pool),
        };
        let cutoff = (chrono::Utc::now() - chrono::Duration::days(KEEP_SETTLED_DAYS)).to_rfc3339();
        ledger.with(|conn| {
            conn.execute(
                "UPDATE session_host_operations SET state = 'unknown', updated_at = ?1
                 WHERE state = 'submitted'",
                params![now()],
            )?;
            conn.execute(
                "DELETE FROM session_host_operations
                 WHERE state IN ('confirmed', 'failed') AND updated_at < ?1",
                params![cutoff],
            )
        })?;
        Ok(ledger)
    }

    fn with<T>(&self, run: impl FnOnce(&Connection) -> rusqlite::Result<T>) -> Result<T, String> {
        match &self.store {
            Store::Unavailable(reason) => Err(reason.clone()),
            Store::Pool(pool) => {
                let conn = pool.get().map_err(|err| err.to_string())?;
                run(&conn).map_err(|err| err.to_string())
            }
            Store::Memory(conn) => {
                let conn = conn.lock().unwrap_or_else(|err| err.into_inner());
                run(&conn).map_err(|err| err.to_string())
            }
        }
    }

    /// 发送前登记。同一编号已经登记过时返回 `false`，调用方不得发送。
    pub fn begin(&self, record: &OperationRecord) -> Result<bool, String> {
        let inserted = self.with(|conn| {
            conn.execute(
                "INSERT OR IGNORE INTO session_host_operations
                    (agent, native_session_id, namespace, operation_id, kind, generation,
                     fingerprint, target, pre_sequence, pre_user_count, state, submitted_at,
                     updated_at)
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 'submitted', ?11, ?11)",
                params![
                    record.scope.agent,
                    record.scope.native_session_id,
                    record.scope.namespace,
                    record.operation_id,
                    record.kind.as_str(),
                    record.generation as i64,
                    record.fingerprint,
                    record.target,
                    record.pre_sequence,
                    record.pre_user_count as i64,
                    record.submitted_at,
                ],
            )
        })?;
        Ok(inserted == 1)
    }

    /// 只推进还没有定论的操作。已确认或已失败的结果不会被迟到的回应改写。
    pub fn settle(
        &self,
        scope: &SessionScope,
        operation_id: &str,
        state: OperationState,
        error_code: Option<&str>,
        result_session_id: Option<&str>,
    ) -> Result<(), String> {
        self.with(|conn| {
            conn.execute(
                "UPDATE session_host_operations
                 SET state = ?5, error_code = ?6, updated_at = ?7,
                     result_session_id = COALESCE(?8, result_session_id)
                 WHERE agent = ?1 AND native_session_id = ?2 AND namespace = ?3
                   AND operation_id = ?4 AND state IN ('submitted', 'unknown')",
                params![
                    scope.agent,
                    scope.native_session_id,
                    scope.namespace,
                    operation_id,
                    state.as_str(),
                    error_code,
                    now(),
                    result_session_id,
                ],
            )
        })?;
        Ok(())
    }

    pub fn find(
        &self,
        scope: &SessionScope,
        operation_id: &str,
    ) -> Result<Option<OperationRecord>, String> {
        self.one(
            "agent = ?1 AND native_session_id = ?2 AND namespace = ?3 AND operation_id = ?4",
            params![
                scope.agent,
                scope.native_session_id,
                scope.namespace,
                operation_id
            ],
        )
    }

    /// 同一种操作最近的一条。`fingerprint` 为空时不限内容。
    pub fn latest(
        &self,
        scope: &SessionScope,
        kind: OperationKind,
        fingerprint: Option<&str>,
    ) -> Result<Option<OperationRecord>, String> {
        self.one(
            "agent = ?1 AND native_session_id = ?2 AND namespace = ?3 AND kind = ?4
             AND (?5 IS NULL OR fingerprint = ?5)",
            params![
                scope.agent,
                scope.native_session_id,
                scope.namespace,
                kind.as_str(),
                fingerprint
            ],
        )
    }

    fn one(
        &self,
        filter: &str,
        params: &[&dyn rusqlite::ToSql],
    ) -> Result<Option<OperationRecord>, String> {
        self.with(|conn| {
            conn.query_row(
                &format!(
                    "SELECT {COLUMNS} FROM session_host_operations WHERE {filter}
                     ORDER BY rowid DESC LIMIT 1"
                ),
                params,
                read_record,
            )
            .optional()
        })
    }

    pub fn list(&self, scope: &SessionScope, limit: u32) -> Result<Vec<OperationRecord>, String> {
        self.many(
            "WHERE agent = ?1 AND native_session_id = ?2 AND namespace = ?3
             ORDER BY rowid DESC LIMIT ?4",
            params![
                scope.agent,
                scope.native_session_id,
                scope.namespace,
                limit.clamp(1, 200)
            ],
        )
    }

    /// 结果未知且用户还没确认过的操作。
    pub fn unresolved(&self, scope: Option<&SessionScope>) -> Result<Vec<OperationRecord>, String> {
        self.many(
            "WHERE state = 'unknown' AND acknowledged_at IS NULL AND native_session_id != ''
               AND (?1 IS NULL OR (agent = ?1 AND native_session_id = ?2 AND namespace = ?3))
             ORDER BY rowid DESC LIMIT 500",
            params![
                scope.map(|item| item.agent.as_str()),
                scope.map(|item| item.native_session_id.as_str()),
                scope.map(|item| item.namespace.as_str()),
            ],
        )
    }

    fn many(
        &self,
        tail: &str,
        params: &[&dyn rusqlite::ToSql],
    ) -> Result<Vec<OperationRecord>, String> {
        self.with(|conn| {
            let mut stmt = conn.prepare(&format!(
                "SELECT {COLUMNS} FROM session_host_operations {tail}"
            ))?;
            let rows = stmt.query_map(params, read_record)?;
            rows.collect()
        })
    }

    /// 这条消息之后有没有再登记过别的消息。有的话，不能只凭「最后一条正文相同」对账。
    pub fn has_later_send(&self, record: &OperationRecord) -> Result<bool, String> {
        let latest = self.latest(&record.scope, OperationKind::Send, None)?;
        Ok(latest.is_some_and(|item| item.operation_id != record.operation_id))
    }

    pub fn max_generation(&self, scope: &SessionScope) -> Result<u64, String> {
        self.with(|conn| {
            conn.query_row(
                "SELECT COALESCE(MAX(generation), 0) FROM session_host_operations
                 WHERE agent = ?1 AND native_session_id = ?2 AND namespace = ?3",
                params![scope.agent, scope.native_session_id, scope.namespace],
                |row| row.get::<_, i64>(0),
            )
        })
        .map(|value| value.max(0) as u64)
    }

    /// 用户确认知道某条结果未知。不改变结果，也不重发。
    pub fn acknowledge(&self, scope: &SessionScope, operation_id: &str) -> Result<bool, String> {
        let changed = self.with(|conn| {
            conn.execute(
                "UPDATE session_host_operations SET acknowledged_at = ?5
                 WHERE agent = ?1 AND native_session_id = ?2 AND namespace = ?3
                   AND operation_id = ?4 AND state = 'unknown'",
                params![
                    scope.agent,
                    scope.native_session_id,
                    scope.namespace,
                    operation_id,
                    now()
                ],
            )
        })?;
        Ok(changed == 1)
    }
}

const COLUMNS: &str = "agent, native_session_id, namespace, operation_id, kind, generation,
    fingerprint, target, pre_sequence, pre_user_count, state, error_code, result_session_id,
    acknowledged_at, submitted_at, updated_at";

fn read_record(row: &Row<'_>) -> rusqlite::Result<OperationRecord> {
    let kind: String = row.get(4)?;
    let state: String = row.get(10)?;
    Ok(OperationRecord {
        scope: SessionScope {
            agent: row.get(0)?,
            native_session_id: row.get(1)?,
            namespace: row.get(2)?,
        },
        operation_id: row.get(3)?,
        kind: OperationKind::parse(&kind).ok_or_else(|| {
            rusqlite::Error::FromSqlConversionFailure(
                4,
                rusqlite::types::Type::Text,
                format!("unknown operation kind {kind}").into(),
            )
        })?,
        generation: row.get::<_, i64>(5)?.max(0) as u64,
        fingerprint: row.get(6)?,
        target: row.get(7)?,
        pre_sequence: row.get(8)?,
        pre_user_count: row.get::<_, i64>(9)?.max(0) as usize,
        state: OperationState::parse(&state),
        error_code: row.get(11)?,
        result_session_id: row.get(12)?,
        acknowledged: row.get::<_, Option<String>>(13)?.is_some(),
        submitted_at: row.get(14)?,
        updated_at: row.get(15)?,
    })
}

pub fn now() -> String {
    chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Millis, true)
}
