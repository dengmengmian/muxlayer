# Sessions

Three identities exist and must not be mixed up:

| Identity | Meaning |
|---|---|
| `session_id` | Gateway session; durable context across tasks |
| `native_session_id` / `thread_id` | Provider's own session/thread id (Claude session UUID, Codex thread id, Pi session id, ACP session id) |
| `task_id` | One submitted prompt; a session has many tasks |
| `run_id` | One execution of a task |

## Continuing

- `agent_continue(session_id, prompt)` creates a new task on the same session
  and reconnects the native session. The Gateway persists the native session
  mapping; you never need to copy a native id.
- If the native session was lost, the Gateway returns `session_not_found` (for
  example Codex/Pi cannot load it). It must NOT silently create a new session
  with the same id or pretend the old context is present.
- If the agent does not support resume (`continue` capability false), the
  Gateway returns `unsupported_capability`. Report it; offer a fresh read-only
  session only if the user agrees.
- One session runs at most one task at a time (`busy`). Wait or use a different
  session; do not kill a running task to steal the session.

## Same-agent delegation

An agent may delegate to another session of the same agent (e.g. Claude Code →
another Claude Code session). This is allowed and uses a distinct Gateway
session; it is not re-entering the caller's own session. Recursion is bounded by
the Gateway's delegation depth limit; respect it and do not try to extend it.
