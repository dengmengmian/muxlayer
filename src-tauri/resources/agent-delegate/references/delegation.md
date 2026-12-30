# Delegation

## Brief template

Write the child a self-contained brief (the child cannot see your chat history):

```
Goal: <one concrete question/task>
Workspace: <absolute path>
Mode: read-only. Do not modify, create, delete or move files; do not run commands that write.
Read: <specific files/directories or git diff range>
Acceptance evidence: <what must be cited: line numbers, file paths, tests, commands>
Known constraints: <language, time budget, output length>
Output: <answer structure: findings + evidence + uncertainty>
```

## MCP parameters (`agent_run`)

| Field | Notes |
|---|---|
| `agent` | canonical id or alias from `agent_list` (no static enum) |
| `cwd` | absolute path; the Gateway canonicalizes it |
| `prompt` | the brief; empty prompts are rejected |
| `permission` | `read_only` only in R0 |
| `profile` / `model` / `provider` / `reasoning_effort` | only with matching capability; for `codeleveler` the model is its native `provider/model` reference (e.g. `bigmodel/glm-5.3`) |
| `timeout_secs` | 1..86400; omitted = no limit |
| `request_id` | 1..128 chars; retries with the same id return the original task |
| `wait_secs` | optional 0..45 bounded wait after submit (0 = return immediately) |

`agent_continue` uses `session_id` + `prompt` (+ optional `timeout_secs`,
`request_id`). It never creates a replacement session.

## Idempotency

- Always pass a stable `request_id` for `agent_run`/`agent_continue` when the
  caller might retry.
- Same `request_id` + same request → same task (no new model usage).
- Same `request_id` + different request → `idempotency_conflict`; do not retry
  with a new id silently — inspect the original task first.
- If a transport error says the outcome is unknown, query `agent_status` by the
  original `task_id` before doing anything else.

## Choosing between MCP and CLI

Prefer MCP when the host exposes the Gateway tools. In CodeLeveler the MCP tools
appear after `capability(enable external_tools)` — enable that first instead of
switching to the CLI while MCP is merely not yet enabled. Use the CLI only when
MCP is not configured for the host. Both hit the same service and database;
never run both paths for the same request.
