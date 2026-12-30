# Capabilities

`agent_list` returns each agent's **effective** capabilities, not marketing claims.
Always check the capability you need before calling it.

| Capability | Meaning in R0 |
|---|---|
| `run` | Can accept a new read-only task |
| `read_only` | Gateway + Adapter actually enforce/verify a read-only boundary |
| `resume` / `continue` | Native session can be loaded and continued |
| `cancel` / `interrupt` | A running turn can be stopped |
| `stream_events` | Progress/event cursor is available |
| `structured_output` | Adapter extracts structured results, not just plain text |
| `native_session` | A real provider session id is persisted and reusable |
| `model_selection` / `provider_selection` / `reasoning_effort` | Explicit execution identity can be honored |
| `background_execution` | Task survives the caller disconnecting |
| `steer` / `permission_request` / `workspace_write` | Not exposed in R0 unless true |

Capability sources are reported separately (`declared`, `negotiated`, `verified`,
`effective`, `unsupported`, `unknown`). A manifest declaration alone is not
permission to run or to claim a capability.

When targeting an agent:

1. Filter by `run` and `read_only`.
2. For follow-up work, require `continue` (or `resume`).
3. Only pass `profile`/`model`/`provider`/`reasoning_effort` when the
   corresponding capability is true; otherwise the Gateway returns
   `unsupported_capability` and you must report that instead of retrying with a
   different agent without telling the user.
4. If `installed` is false, `discovery_status` is `not_installed` /
   `untrusted` / `disabled`, or `error` explains a problem, do not try to work
   around it. Explain what is missing (install, enable/trust, auth, version).
