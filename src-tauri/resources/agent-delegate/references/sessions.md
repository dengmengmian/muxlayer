# Sessions, Tasks, Runs and Follow-ups

- Task: one submitted prompt/run attempt (`task_id`), with lineage
  (`parent_task_id`, `root_task_id`, `delegation_depth`), permission and
  workspace.
- Session: conversation identity (`session_id`) bound to one agent, workspace
  and permission; it maps to one provider-native thread (`thread_id` /
  `native_session_id`).
- Run: one execution (`run_id`) of a task; continuing a session creates a new
  task/run in the same session, never a replacement session.
- `agent_continue` reuses the same native session (after explicit re-verification
  of current permission/capability). `session_not_found` means the native
  session is gone — report it, do not open a new one and call it a resume.
- Rework: on verification failure, call `agent_continue` with the concrete
  failure evidence and re-verify; prior changes/history stay in the workspace
  and session. Do not loop forever — bounded rework.
- Runtime instruction: `agent_steer` with `mode=auto|steer|follow_up`. Native
  steer queues in the current turn; when unsupported, follow-up runs as the
  next task in the same session after the current turn finishes. Statuses are
  honest (`queued` is not proof of application); verify via files/tests.
- `agent_wait` timeout never cancels a task; `agent_cancel` cancels the task and
  its descendants and invalidates pending approvals/follow-ups.
