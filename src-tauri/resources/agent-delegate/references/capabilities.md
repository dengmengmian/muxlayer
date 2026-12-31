# Capabilities (R1)

`agent_list` returns each agent's **effective** capabilities, `permission`
modes and `write_enforcement`. Always check the capability you need before
calling it.

| Capability | Meaning in R1 |
|---|---|
| `run` | Can accept a new task |
| `read_only` | Target enforces/verifies a read-only boundary |
| `workspace_write` | Target can enforce authorized workspace edits + build/test commands (see `write_enforcement`) |
| `resume` / `continue` | Native session can be loaded and continued (same session, no replacement) |
| `cancel` / `interrupt` | A running turn can be stopped |
| `steer` | Native in-turn steer is really supported (Codex, Pi, CodeLeveler via its structured headless control channel) |
| `follow_up` | Gateway queues a follow-up for the next turn in the same native session |
| `stream_events` / `structured_output` | Progress/result can be read incrementally / parsed |
| `native_session` | A real provider session id is persisted and reusable |
| `model_selection` / `provider_selection` / `reasoning_effort` | Explicit execution identity can be honored |
| `background_execution` | Task survives the caller disconnecting |
| `permission_request` | Target can raise real approval requests to the Gateway |

Capability sources are reported separately (`declared`, `negotiated`, `verified`,
`effective`, `unsupported`, `unknown`). A manifest declaration alone is not
permission to run or to claim a capability.

`write_enforcement` states how workspace_write is really enforced:
`cli_flags+os_sandbox` (Claude Code/Pi on macOS; Pi additionally isolates config per session), `native_sandbox` (Codex),
`agent_permission` (CodeLeveler), `protocol_permission` (ACP). Never claim a
stronger boundary than reported.

When targeting an agent:

1. Filter by `run` + `read_only` (or `workspace_write` only when the user asked
   for code changes and the capability is true).
2. For follow-up work, require `continue` (or `resume`).
3. Only pass `profile`/`model`/`provider`/`reasoning_effort` when the matching
   capability is true; otherwise the Gateway returns `unsupported_capability`.
4. For runtime instructions, `steer` means native steer; otherwise `auto` /
   `follow_up` queue the instruction for the next turn in the same session.
5. If `installed` is false or `discovery_status` is not available, do not work
   around it — explain what is missing (install, enable/trust, auth, version).
