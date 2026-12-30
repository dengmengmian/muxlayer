//! 统一权限与预算策略（Gateway 侧强制，不依赖提示词）。
//!
//! 有效权限 = 用户显式请求 ∩ 调用方任务有效权限 ∩ Gateway 策略 ∩ 目标 Agent 真实能力。
//! Workspace/Profile 边界在 Service 中继续收紧；这里只做纯计算，便于测试。
use super::protocol::*;
use chrono::{DateTime, Duration as ChronoDuration, Utc};

pub const DEFAULT_MAX_DEPTH: u32 = 3;
pub const DEFAULT_MAX_TOTAL_TASKS: u32 = 32;
pub const DEFAULT_MAX_CHILDREN: u32 = 8;
pub const DEFAULT_MAX_CONCURRENT_RUNS: u32 = 8;
pub const DEFAULT_ROOT_TIMEOUT_SECS: u64 = 4 * 60 * 60;
pub const APPROVAL_TTL_SECS: u64 = 300;

/// 已认证调用方的血缘上下文（由 scoped caller token 推导，不接受请求参数伪造）。
#[derive(Debug, Clone)]
pub struct CallerContext {
    pub task_id: String,
    pub root_task_id: Option<String>,
    pub session_id: String,
    pub agent_id: String,
    pub permission: PermissionMode,
    pub depth: u32,
    pub budget: Option<BudgetState>,
}

/// 计算有效权限。只读默认；workspace_write 必须目标与调用方都允许。
pub fn effective_permission(
    requested: PermissionMode,
    caller: Option<&CallerContext>,
    target_read_only: bool,
    target_workspace_write: bool,
) -> Result<PermissionMode, AgentError> {
    match requested {
        PermissionMode::Execute => Err(AgentError::new(
            ErrorCode::UnsupportedPermission,
            "execute/full-access is not an unrestricted Gateway mode; request workspace_write for authorized workspace development",
        )),
        PermissionMode::ReadOnly => {
            if !target_read_only {
                return Err(AgentError::new(
                    ErrorCode::UnsupportedPermission,
                    "target agent does not guarantee read_only execution",
                ));
            }
            Ok(PermissionMode::ReadOnly)
        }
        PermissionMode::WorkspaceWrite => {
            if let Some(caller) = caller {
                if !caller.permission.can_write() {
                    return Err(AgentError::new(
                        ErrorCode::PermissionDenied,
                        format!(
                            "caller task {} has {:?} permission and cannot delegate workspace_write to another agent",
                            caller.task_id, caller.permission
                        ),
                    ));
                }
            }
            if !target_workspace_write {
                return Err(AgentError::new(
                    ErrorCode::UnsupportedPermission,
                    "target agent cannot enforce workspace_write in the current state",
                ));
            }
            Ok(PermissionMode::WorkspaceWrite)
        }
    }
}

/// 续跑权限：请求权限不能超过已持久化 Session 权限，也不能超过调用方权限。
pub fn continuation_permission(
    requested: Option<PermissionMode>,
    session: PermissionMode,
    caller: Option<&CallerContext>,
) -> Result<PermissionMode, AgentError> {
    let effective = match requested {
        None => session,
        Some(requested) => {
            if requested == PermissionMode::Execute {
                return Err(AgentError::new(
                    ErrorCode::UnsupportedPermission,
                    "execute/full-access is not an unrestricted Gateway mode",
                ));
            }
            if requested != session {
                let reason = if requested.can_write() && !session.can_write() {
                    "continue cannot raise the session permission; start a new task with an explicitly authorized permission instead"
                } else {
                    "continue uses the session's persisted permission; changing permission in place is not allowed"
                };
                return Err(AgentError::new(ErrorCode::PermissionDenied, reason));
            }
            requested
        }
    };
    if let Some(caller) = caller {
        if effective.can_write() && !caller.permission.can_write() {
            return Err(AgentError::new(
                ErrorCode::PermissionDenied,
                format!(
                    "caller task {} has {:?} permission and cannot continue a write-capable session",
                    caller.task_id, caller.permission
                ),
            ));
        }
    }
    Ok(effective)
}

/// 根任务预算：请求值被约束在合理范围内（防止无界）。
pub fn root_budget(spec: Option<&BudgetSpec>) -> BudgetState {
    let max_depth = spec
        .and_then(|b| b.max_depth)
        .unwrap_or(DEFAULT_MAX_DEPTH)
        .clamp(1, 8);
    let max_total_tasks = spec
        .and_then(|b| b.max_total_tasks)
        .unwrap_or(DEFAULT_MAX_TOTAL_TASKS)
        .clamp(1, 256);
    let max_children = spec
        .and_then(|b| b.max_children)
        .unwrap_or(DEFAULT_MAX_CHILDREN)
        .clamp(1, 64);
    let root_timeout_secs = spec
        .and_then(|b| b.root_timeout_secs)
        .unwrap_or(DEFAULT_ROOT_TIMEOUT_SECS)
        .clamp(1, 24 * 60 * 60);
    let deadline = Utc::now() + ChronoDuration::seconds(root_timeout_secs as i64);
    BudgetState {
        max_depth,
        max_total_tasks,
        max_children,
        root_timeout_secs: Some(root_timeout_secs),
        deadline_at: Some(deadline.to_rfc3339()),
    }
}

/// 检查根任务剩余时间（返回剩余秒数）。过期返回 BudgetExceeded。
pub fn remaining_root_seconds(budget: &BudgetState) -> Result<Option<u64>, AgentError> {
    let Some(deadline) = budget.deadline_at.as_deref() else {
        return Ok(None);
    };
    let deadline = DateTime::parse_from_rfc3339(deadline)
        .map_err(|e| AgentError::new(ErrorCode::Storage, format!("invalid budget deadline: {e}")))?
        .with_timezone(&Utc);
    let remaining = deadline - Utc::now();
    if remaining.num_seconds() <= 0 {
        return Err(AgentError::new(
            ErrorCode::BudgetExceeded,
            "root task time budget is exhausted",
        ));
    }
    Ok(Some(remaining.num_seconds() as u64))
}

pub fn max_concurrent_runs() -> u32 {
    std::env::var("AGENTGATE_MAX_CONCURRENT_RUNS")
        .ok()
        .and_then(|v| v.parse::<u32>().ok())
        .filter(|v| *v >= 1)
        .unwrap_or(DEFAULT_MAX_CONCURRENT_RUNS)
        .min(64)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn caller(permission: PermissionMode) -> CallerContext {
        CallerContext {
            task_id: "t".into(),
            root_task_id: Some("r".into()),
            session_id: "s".into(),
            agent_id: "codex".into(),
            permission,
            depth: 1,
            budget: None,
        }
    }

    #[test]
    fn default_read_only_is_preserved_and_execute_is_rejected() {
        assert_eq!(
            effective_permission(PermissionMode::ReadOnly, None, true, false).unwrap(),
            PermissionMode::ReadOnly
        );
        assert_eq!(
            effective_permission(PermissionMode::Execute, None, true, true)
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedPermission
        );
        assert_eq!(
            effective_permission(PermissionMode::WorkspaceWrite, None, true, false)
                .unwrap_err()
                .code,
            ErrorCode::UnsupportedPermission
        );
    }

    #[test]
    fn read_only_caller_cannot_escalate_through_another_agent() {
        let error = effective_permission(
            PermissionMode::WorkspaceWrite,
            Some(&caller(PermissionMode::ReadOnly)),
            true,
            true,
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        assert_eq!(
            effective_permission(
                PermissionMode::WorkspaceWrite,
                Some(&caller(PermissionMode::WorkspaceWrite)),
                true,
                true,
            )
            .unwrap(),
            PermissionMode::WorkspaceWrite
        );
    }

    #[test]
    fn continuation_cannot_raise_session_permission() {
        let error = continuation_permission(
            Some(PermissionMode::WorkspaceWrite),
            PermissionMode::ReadOnly,
            None,
        )
        .unwrap_err();
        assert_eq!(error.code, ErrorCode::PermissionDenied);
        assert_eq!(
            continuation_permission(None, PermissionMode::WorkspaceWrite, None).unwrap(),
            PermissionMode::WorkspaceWrite
        );
        assert_eq!(
            continuation_permission(
                None,
                PermissionMode::WorkspaceWrite,
                Some(&caller(PermissionMode::ReadOnly))
            )
            .unwrap_err()
            .code,
            ErrorCode::PermissionDenied
        );
    }

    #[test]
    fn root_budget_is_bounded_and_deadline_is_enforced() {
        let budget = root_budget(Some(&BudgetSpec {
            max_depth: Some(99),
            max_total_tasks: Some(0),
            max_children: None,
            root_timeout_secs: Some(60),
        }));
        assert_eq!(budget.max_depth, 8);
        assert_eq!(budget.max_total_tasks, 1);
        assert!(remaining_root_seconds(&budget).unwrap().is_some());
        let mut expired = budget.clone();
        expired.deadline_at = Some((Utc::now() - ChronoDuration::seconds(5)).to_rfc3339());
        assert_eq!(
            remaining_root_seconds(&expired).unwrap_err().code,
            ErrorCode::BudgetExceeded
        );
    }
}
