# Recovery

| Situation | What to do |
|---|---|
| Wait timeout (`wait_timed_out: true`) | Not an error and does not cancel the task. Call `agent_wait` again or read `agent_status`. |
| Transport disconnect / unknown outcome | Query the original `task_id` with `agent_status`/`agent_wait` before resubmitting. Use `request_id` if a retry is still needed. |
| `task_not_found` | Re-check `task_id`; do not invent a new task as if it were the old one. |
| `session_not_found` | Native session is missing. Report it; only start a fresh session if the user agrees. |
| `session_busy` / `busy` | Another task is running on that session. Wait for it or choose another session; do not cancel unless the user asks. |
| `agent_not_installed` / `trust_required` / `agent_disabled` | The target is missing, untrusted or disabled. Tell the user to install/enable it in Desktop or via `agentgate-serve agent enable <id>`. |
| `unsupported_capability` / `unsupported_permission` | Do not fake it. Explain the limit and offer a supported alternative. |
| `model_unavailable` / `provider_unavailable` / `rate_limited` / `auth_required` | Report the real provider problem (e.g. HTTP 429/quota, missing login, unavailable model). Do not silently switch model/provider or account. |
| `task_cancelled` / `task_interrupted` | Report the real state; do not claim success. |
| Child emitted denied permission request | Read-only mode denied a tool call. Report it and cite the read-only limit. |
| Gateway service not running | Start it with `agentgate-serve agent-service` or from Desktop; do not execute the target agent directly to bypass the Gateway. |

Never retry in a tight loop. After one bounded retry, stop and report the
failure with the real error code and message.
