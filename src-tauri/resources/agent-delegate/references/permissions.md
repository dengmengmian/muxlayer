# Permissions and Approvals (R1)

Modes: `read_only` (default, backward compatible) and `workspace_write`.
`execute`/full access is not a Gateway mode. Effective permission is the
intersection of the caller's request, the caller task's permission (inherited
through the scoped caller token), Gateway policy, workspace policy and the
target's real capability. A read-only caller cannot delegate `workspace_write`
through any agent.

What `workspace_write` allows: create/edit/rename/delete files inside the
authorized workspace, create directories, run build/typecheck/test/format/
static-analysis commands and git read commands (diff/status), within the
workspace boundary. It does not allow writing outside the workspace, changing
the Gateway config/other agents' config, or silent network/privileged actions.

Enforcement is reported by `write_enforcement`:
- Claude Code (`cli_flags+os_sandbox`, macOS): `Edit/Write/Bash` allowlist,
  acceptEdits, init validation, sandbox-exec. Every turn receives an isolated
  per-session `CLAUDE_CONFIG_DIR`; user `settings.json`/auth/skills are copied
  in read-only and all mutable runtime state (`projects`, `sessions`,
  `shell-snapshots`, `rm-guard`, `.claude.json`, etc.) stays under that session
  directory, so the user's `~/.claude` and `~/.claude.json` are not writable by
  the sandboxed agent. workspace_write allows writes in workspace + session
  (including that config dir) + TMPDIR; read_only only session/isolated config
  dirs (plus caches/TMPDIR roots); the Gateway service token file and common
  credential dirs are denied to reads; built-in web/agent tools removed for
  read_only. Non-macOS has no OS sandbox (workspace_write refused on that path
  where applicable).
- Codex (`native_sandbox`): native `workspace-write` sandbox; `on-request`
  approval policy for sandbox escapes/network; `networkAccess: false`. Codex
  does not provide read denial for the Gateway token file; Gateway IPC rejects
  user-role connections from processes inside a running task.
- Pi (`cli_flags+os_sandbox`, macOS): write tools + sandbox-exec for both
  modes; each connect rebuilds a fresh isolated session-scoped agent config
  dir (symlink replacement is rejected) with read-only links to the user's
  auth/models/settings; user `~/.pi/agent` is not writable and its
  sessions/other config are denied to reads; read_only does not allow workspace
  writes at the OS level. On non-macOS only the tool allowlist applies
  (workspace_write is refused; read_only has no OS sandbox or config-dir
  isolation guarantee).
- CodeLeveler (`agent_permission`): Chat collaboration + `request-approval`
  workspace write fence; external writes are denied or require approval via the
  JSONL approval bridge; `--deny-network`; headless `steer` uses the structured
  stdin control channel on the running turn.
- ACP (`protocol_permission`): read-only only today.

Read-only boundary: write tools/commands are disabled structurally (CLI flags /
sandbox / protocol denial), not by prompt. Read isolation is not uniform: on
macOS Claude Code and Pi deny the Gateway token file and a short credential
blacklist (`.ssh`, `.aws`, `.gnupg`, `.kube`, `.netrc`) but can read other user
files outside cwd (macOS Keychain, `~/.git-credentials`, `~/.config/gcloud`,
`~/.docker`, etc. are not denied); Codex/CLI read policy follows its own
sandbox; CodeLeveler's `request-approval` fence governs writes, not reads—its
read tools and broad shell can access files outside the workspace within the
user's OS permissions.
Network: Claude Code and Pi do not isolate the network of their command tools
(model API and commands share one process); do not claim network denial for
them. Use Codex or CodeLeveler when network denial is required.

Caller-bound IPC: MCP/CLI processes launched inside a task authenticate with the
scoped caller token; the connection is bound to that task subtree and cannot
call user-level methods (manifest import/enable, registry refresh, worktree
remove, service shutdown, approval respond, service status/inspect/profiles).
User-role IPC using the on-disk service token is rejected when the peer process
is a descendant of the running Gateway service (so an executing task's shells
cannot bypass caller scoping by unsetting the caller env). Sandboxed Claude/Pi
on macOS cannot read the token file at all; Codex/CodeLeveler can read it, and
a detached same-user process that escapes the service process tree remains a
documented residual risk. Approval responses reject every caller-scoped
connection.

Rules for the delegating agent:

1. Default to `read_only`. Only request `workspace_write` when the user
   explicitly asked for code changes/development and the target capability is
   true. Never escalate silently; never retry a denied permission through
   another agent.
2. Approvals belong to the user. Executing task subtrees cannot approve their
   own requests. If an approval is pending, tell the user what is requested and
   to approve/deny in MuxLayer Desktop or `agentgate-serve agent approvals`.
   If denied, report it; do not retry the same operation.
3. Host-side approval prompts (e.g. the host asking whether MCP tools may run)
   belong to the user.
4. `workspace_write` does not include automatic commit/merge/push/cleanup; do
   those only when the user explicitly authorized them, and never auto-reset,
   auto-stash or force-delete unmerged work.
5. Git worktrees isolate the working directory, not the OS/process/network.
