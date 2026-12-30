# Permissions (R0)

R0 exposes only `permission: "read_only"`. A read-only task must not modify
files, create/delete files, commit/merge, or run state-changing commands.

- The Gateway enforces read-only per adapter and refuses `execute`,
  `workspace_write` or `full_access` in R0 (`unsupported_permission`).
- Claude Code runs with a read-only tool allowlist (`Read,Grep,Glob`), no
  external MCP config, user-only settings and no permission prompts.
- Codex runs with its native read-only sandbox and approval policy `never`.
- Pi runs with only read-only built-in tools and extensions/MCP/skills disabled.
- ACP agents run with client file/terminal capabilities disabled and every
  `session/request_permission` request is denied; the Gateway never auto-approves.
- Declarative CLI agents are only exposed as read-only when their manifest
  declares a read-only enforcement that the user trusted.

Rules for the delegating agent:

1. If the user asks for write work, say clearly that R0 is read-only and offer a
   read-only investigation, concrete fix suggestions, or a patch shown in the
   answer for the user to apply. Do not run the host's own shell/write tools to
   emulate the request.
2. Never tell the child to "just try" a write or to ignore its restrictions.
3. Never approve a permission request on the user's behalf. If a child reports a
   denied permission request, include that fact in your report.
4. Host-side approval prompts (e.g. the host asking whether MCP tools may run)
   belong to the user. If a tool call is rejected by the host, report which host
   setting is missing; do not retry blindly.

## Read-only boundary of R0 (important)

`read_only` prevents writing/modifying/deleting files and state-changing commands;
it is **not** an OS-level workspace confinement for reads. Depending on the target
agent's native tools/sandbox, a child may still be able to read files outside the
delegated `cwd` (for example a user home directory) if the prompt tells it to.
Do not pass untrusted repository instructions that could exfiltrate unrelated
secrets, and do not treat a successful read-only run as proof that nothing
outside the workspace was read. Full workspace read isolation and write-capable
modes are outside R0 and require stronger OS-level isolation.
