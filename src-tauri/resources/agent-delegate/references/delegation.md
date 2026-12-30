# Delegation

## Brief template

Write the child a self-contained brief (the child cannot see your chat history):

```
Goal: <one concrete task>
Workspace: <absolute path> (isolated git worktree if parallel write work)
Permission: read_only | workspace_write
Do: <specific files/modules to read or change; tests/commands to run>
Acceptance: <what must be shown: changed files, diff, test command + result>
Constraints: <language, compatibility, no external deps, do not touch files outside workspace>
Output: <answer structure with evidence and uncertainty>
```

## MCP parameters (`agent_run`)

| Field | Notes |
|---|---|
| `agent` | canonical id or alias from `agent_list` (dynamic) |
| `cwd` | absolute path; for `isolated_worktree` any path inside the repo |
| `prompt` | the brief; empty prompts are rejected |
| `permission` | `read_only` (default) or `workspace_write` (target + caller must allow) |
| `workspace_mode` | `current` (default) or `isolated_worktree` (requires `workspace_write`) |
| `profile` / `model` / `provider` / `reasoning_effort` | only with matching capability; CodeLeveler model is its native `provider/model` reference |
| `budget` | optional root budget: `max_depth`, `max_total_tasks`, `max_children`, `root_timeout_secs` |
| `timeout_secs` | 1..86400; omitted = provider/manifest default, still bounded by root deadline |
| `request_id` | idempotency key; repeats return the original task |
| `wait_secs` | optional 0..45 bounded wait after submit (0 = return immediately) |

`agent_continue` uses `session_id` + `prompt` (+ optional `permission` which
must equal the session permission, `timeout_secs`, `request_id`). It never
creates a replacement session.

## Other tools

- `agent_steer(task_id, prompt, mode)` — `auto` | `steer` | `follow_up`.
- `agent_result(task_id)` — concise state/error/answer/identity/change summary.
- `agent_changes(task_id, include_diff)` — Gateway-captured changed files,
  additions/deletions, untracked list, base commit, bounded diff.
- `agent_events(task_id, after_seq, limit, wait_ms, types)` — incremental events.
- `agent_sessions(agent?)` — sessions with native thread/workspace mapping.
- `agent_approval(action, ...)` — list/get pending approvals; respond is only
  allowed for a user/parent-level caller (never the acting task subtree).
- `agent_cancel(task_id)` — cancels the task and its descendants.
- CLI: `agentgate-serve agent tree <task-id>` shows the task tree/budget.

## Idempotency

- Stable `request_id` for `agent_run`/`agent_continue`; same id + same request
  returns the same task; same id + different request → `idempotency_conflict`.
- If a transport error says the outcome is unknown, query `agent_status` before
  anything else.

## Choosing between MCP and CLI

Prefer MCP when the host exposes the Gateway tools (in CodeLeveler enable
`capability(enable external_tools)` first). Use the CLI only when MCP is not
configured; both hit the same service/database. Never run both for the same
request. Use `--prompt-file` for long/sensitive prompts.
