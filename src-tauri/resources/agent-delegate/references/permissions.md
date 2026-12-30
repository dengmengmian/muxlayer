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
- Claude Code (`cli_flags+os_sandbox`): `Edit/Write/Bash` allowlist, acceptEdits,
  init validation, macOS sandbox-exec confines writes to workspace + session
  state + agent state dirs; built-in web/agent tools removed.
- Codex (`native_sandbox`): native `workspace-write` sandbox; `on-request`
  approval policy for sandbox escapes/network.
- Pi (`cli_flags+os_sandbox`): write tools + macOS sandbox-exec write confinement.
- CodeLeveler (`agent_permission`): Chat collaboration + `request-approval`
  workspace write fence; external writes are denied or require approval via the
  JSONL approval bridge; `--deny-network`.
- ACP (`protocol_permission`): read-only only today.

Read-only boundary: write tools/commands are disabled structurally (CLI flags /
sandbox / protocol denial), not by prompt. Read isolation still depends on the
target (a read-only agent may be able to read outside cwd unless the adapter
reports OS read isolation); do not treat read-only as OS confinement for reads.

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
