# Failures, Approvals and Recovery

- Wait timeout: not an error and does not cancel; call `agent_wait` again.
- `waiting_approval`: an ApprovalRequest is pending. Tell the user what is
  requested; they decide in Desktop or CLI. Do not claim the task is running.
- Denied approval: the operation was not executed (verified by Gateway); do not
  retry it via another agent. Report the denial.
- Transport/MCP disconnect: a mutating call (`agent_run`/`continue`/`steer`/
  `cancel`) with unknown outcome must not be resubmitted blindly — query
  `agent_status` / list tasks first (use `request_id` for dedupe).
- Agent failure/cancel/interrupt: state is persisted with honest error codes
  (`auth_required`, `rate_limited`, `model_unavailable`, `process_exited`,
  `task_timeout`, `permission_denied`, `workspace_busy`, `budget_exceeded`,
  `recursion_detected`, `approval_expired`, ...). Report the real code/message.
- Gateway restart: running tasks become `interrupted`; pending approvals expire;
  queued follow-ups expire; old leases are marked orphaned; worktrees/files are
  preserved. Do not assume side effects were or were not applied — inspect the
  workspace and evidence before continuing. A new `agent_continue` resumes the
  same native session where supported.
- Cancellation: `agent_cancel` propagates to descendants, stops the real
  process, keeps partial file changes and records evidence; it never marks a
  cancelled task as completed.
