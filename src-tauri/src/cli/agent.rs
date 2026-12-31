//! `agentgate-serve agent ...` 统一 CLI：连接与 MCP/Desktop 相同的 Agent Service IPC。
//! 不直接读写数据库，不复制任何 Adapter 逻辑。
use agentgate_lib::agent_gateway::{ipc, AgentError, ErrorCode};
use clap::{Args, Subcommand};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const EXIT_OK: i32 = 0;
const EXIT_FAILED: i32 = 1;
const EXIT_USAGE: i32 = 2;
const EXIT_NOT_FOUND: i32 = 3;
const EXIT_UNSUPPORTED: i32 = 4;
const EXIT_PERMISSION: i32 = 5;
const EXIT_TIMEOUT: i32 = 6;
const EXIT_CANCELLED: i32 = 7;
const EXIT_BUSY: i32 = 8;
const EXIT_INTERNAL: i32 = 9;
const EXIT_INTERRUPTED: i32 = 130;

#[derive(Args, Clone)]
pub struct AgentArgs {
    #[command(subcommand)]
    pub command: AgentCommand,
}

#[derive(Subcommand, Clone)]
pub enum AgentCommand {
    /// List registered agents (dynamic registry)
    List {
        #[arg(long)]
        json: bool,
    },
    /// Inspect one agent
    Inspect {
        agent: String,
        #[arg(long)]
        json: bool,
    },
    /// Refresh manifests and automatic discovery
    Discover {
        #[arg(long)]
        json: bool,
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    /// Refresh registry (alias of discover)
    Refresh {
        #[arg(long)]
        json: bool,
        #[arg(long)]
        workspace: Option<PathBuf>,
    },
    /// Run a task (read_only by default; workspace_write must be requested explicitly)
    Run {
        agent: String,
        /// Working directory for the target agent (absolute path)
        #[arg(long)]
        cwd: Option<PathBuf>,
        /// Permission mode: read_only (default) or workspace_write
        #[arg(long, default_value = "read_only")]
        permission: String,
        /// Workspace mode: current (default) or isolated_worktree (requires workspace_write)
        #[arg(long, alias = "workspace")]
        workspace_mode: Option<String>,
        /// Native agent profile name (only when the capability is supported)
        #[arg(long)]
        profile: Option<String>,
        /// Explicit model (only when model_selection is supported)
        #[arg(long)]
        model: Option<String>,
        /// Explicit provider (only when provider_selection is supported)
        #[arg(long)]
        provider: Option<String>,
        /// Explicit reasoning effort (only when reasoning_effort is supported)
        #[arg(long)]
        reasoning_effort: Option<String>,
        /// Task timeout in seconds (default: manifest/provider default)
        #[arg(long)]
        timeout_secs: Option<u64>,
        /// Return immediately after submitting; task keeps running in the background
        #[arg(long)]
        background: bool,
        /// Idempotency key: resubmitting the same request returns the original task
        #[arg(long)]
        request_id: Option<String>,
        /// Read the prompt from a file (keeps it out of argv)
        #[arg(long)]
        prompt_file: Option<String>,
        /// Bounded wait slice in seconds after submission (not a total wait cap; 0 returns immediately)
        #[arg(long)]
        wait_secs: Option<u64>,
        /// On Ctrl-C, cancel the submitted task instead of detaching
        #[arg(long)]
        cancel_on_interrupt: bool,
        /// Machine-readable JSON output
        #[arg(long)]
        json: bool,
        /// Prompt text (prefer --prompt-file for long or sensitive prompts)
        prompt: Option<String>,
    },
    /// Continue an existing native session (never creates a replacement session)
    Continue {
        session_id: String,
        /// Read the follow-up prompt from a file (keeps it out of argv)
        #[arg(long)]
        prompt_file: Option<String>,
        /// Must equal the session's current permission; cannot change permission in place
        #[arg(long)]
        permission: Option<String>,
        /// Task timeout in seconds
        #[arg(long)]
        timeout_secs: Option<u64>,
        /// Return immediately after submitting
        #[arg(long)]
        background: bool,
        /// Idempotency key
        #[arg(long)]
        request_id: Option<String>,
        /// On Ctrl-C, cancel the submitted task instead of detaching
        #[arg(long)]
        cancel_on_interrupt: bool,
        /// Machine-readable JSON output
        #[arg(long)]
        json: bool,
        /// Follow-up prompt text
        prompt: Option<String>,
    },
    /// Query task status
    Status {
        task_id: String,
        #[arg(long)]
        json: bool,
        #[arg(long)]
        events: bool,
        #[arg(long)]
        after_seq: Option<u64>,
    },
    /// Bounded wait for a task (returns on timeout without cancelling the task)
    Wait {
        task_id: String,
        /// Maximum seconds to wait for this call (default: server slice)
        #[arg(long)]
        wait_secs: Option<u64>,
        /// Machine-readable JSON output
        #[arg(long)]
        json: bool,
    },
    /// Read persisted task events (cursor based)
    Events {
        task_id: String,
        #[arg(long)]
        after_seq: Option<u64>,
        #[arg(long)]
        follow: bool,
        #[arg(long)]
        jsonl: bool,
        #[arg(long)]
        limit: Option<u32>,
        #[arg(long)]
        wait_ms: Option<u64>,
    },
    /// Print the terminal result of a task
    Result {
        task_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Cancel a task
    Cancel {
        task_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Manage sessions
    Sessions {
        #[command(subcommand)]
        command: SessionsCommand,
    },
    /// Validate or import declarative manifests
    Manifest {
        #[command(subcommand)]
        command: ManifestCommand,
    },
    /// Manage the ACP Registry catalog cache
    Catalog {
        #[command(subcommand)]
        command: CatalogCommand,
    },
    /// Enable an agent (also trusts the current manifest content)
    Enable {
        agent: String,
        #[arg(long)]
        json: bool,
    },
    /// Disable an agent
    Disable {
        agent: String,
        #[arg(long)]
        json: bool,
    },
    /// List configured profiles
    Profiles {
        #[arg(long)]
        json: bool,
    },
    /// Send a runtime instruction to a running task (native steer or queued follow-up)
    Steer {
        task_id: String,
        #[arg(long)]
        prompt_file: Option<String>,
        #[arg(long, default_value = "auto")]
        mode: String,
        #[arg(long)]
        request_id: Option<String>,
        #[arg(long)]
        json: bool,
        prompt: Option<String>,
    },
    /// Inspect or answer permission approvals
    Approvals {
        #[command(subcommand)]
        command: ApprovalsCommand,
    },
    /// Show the task tree for a root task (lineage, budget usage)
    Tree {
        root_task_id: String,
        #[arg(long)]
        json: bool,
    },
    /// Show Gateway-captured workspace changes for a task
    Changes {
        task_id: String,
        #[arg(long)]
        include_diff: bool,
        #[arg(long)]
        json: bool,
    },
    /// List workspace leases and Gateway-managed worktrees
    Workspaces {
        #[arg(long)]
        json: bool,
    },
    /// Remove a Gateway-managed worktree (refuses unmerged/dirty unless --discard)
    WorktreeRemove {
        path: String,
        #[arg(long)]
        discard: bool,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Clone)]
pub enum ApprovalsCommand {
    List {
        #[arg(long)]
        task_id: Option<String>,
        #[arg(long)]
        status: Option<String>,
        #[arg(long)]
        json: bool,
    },
    Respond {
        approval_id: String,
        #[arg(long)]
        decision: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Clone)]
pub enum SessionsCommand {
    List {
        #[arg(long)]
        agent: Option<String>,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Clone)]
pub enum ManifestCommand {
    Validate {
        file: String,
        #[arg(long)]
        json: bool,
    },
    Import {
        file: String,
        #[arg(long)]
        json: bool,
    },
    Remove {
        agent: String,
        #[arg(long)]
        json: bool,
    },
}

#[derive(Subcommand, Clone)]
pub enum CatalogCommand {
    Import {
        file: String,
        #[arg(long)]
        json: bool,
    },
    Refresh {
        url: Option<String>,
        #[arg(long)]
        json: bool,
    },
    Rollback {
        #[arg(long)]
        json: bool,
    },
    Status {
        #[arg(long)]
        json: bool,
    },
}

struct Client {
    inner: ipc::IpcClient,
}

impl Client {
    async fn open(db_dir: &Path) -> Result<Self, AgentError> {
        let executable = std::env::current_exe().map_err(|e| {
            AgentError::new(
                ErrorCode::Adapter,
                format!("cannot resolve executable: {e}"),
            )
        })?;
        let (_, caller_token) = agentgate_lib::agent_gateway::workspace::current_caller_env();
        let inner = if let Some(token) = caller_token {
            // A CLI invoked inside a delegated agent uses the scoped caller
            // token for connection-level auth instead of reading the service
            // token file (which is not exposed to sandboxed agents).
            ipc::connect_caller(db_dir, &token).await?
        } else {
            ipc::ensure_service(db_dir, &executable).await?
        };
        Ok(Self { inner })
    }
    async fn call(&mut self, method: &str, mut params: Value) -> Result<Value, AgentError> {
        if let Value::Object(map) = &mut params {
            let (task_id, token) = agentgate_lib::agent_gateway::workspace::current_caller_env();
            if let (Some(task_id), Some(token)) = (task_id, token) {
                map.entry("caller_task_id".to_string())
                    .or_insert(json!(task_id));
                map.entry("caller_token".to_string())
                    .or_insert(json!(token));
            }
        }
        match self.inner.call(method, params).await {
            Ok(Ok(value)) => Ok(value),
            Ok(Err(error)) => Err(error),
            Err(error) => Err(error),
        }
    }
}

fn exit_code(error: &AgentError) -> i32 {
    match error.code {
        ErrorCode::TaskNotFound
        | ErrorCode::SessionNotFound
        | ErrorCode::UnknownAgent
        | ErrorCode::NotFound => EXIT_NOT_FOUND,
        ErrorCode::UnsupportedCapability
        | ErrorCode::UnsupportedPermission
        | ErrorCode::UnsupportedProtocol
        | ErrorCode::Unauthorized => EXIT_UNSUPPORTED,
        ErrorCode::PermissionDenied | ErrorCode::WorkspaceDenied | ErrorCode::TrustRequired => {
            EXIT_PERMISSION
        }
        ErrorCode::TaskTimeout => EXIT_TIMEOUT,
        ErrorCode::TaskCancelled => EXIT_CANCELLED,
        ErrorCode::Busy
        | ErrorCode::SessionBusy
        | ErrorCode::WorkspaceBusy
        | ErrorCode::IdempotencyConflict
        | ErrorCode::BudgetExceeded
        | ErrorCode::RecursionDetected => EXIT_BUSY,
        ErrorCode::ApprovalExpired => EXIT_TIMEOUT,
        ErrorCode::AgentNotInstalled
        | ErrorCode::AgentDisabled
        | ErrorCode::AgentUnavailable
        | ErrorCode::AdapterUnavailable
        | ErrorCode::VersionMismatch
        | ErrorCode::UnsupportedPlatform
        | ErrorCode::AuthRequired
        | ErrorCode::ManifestInvalid
        | ErrorCode::InvalidRequest => EXIT_FAILED,
        _ => EXIT_INTERNAL,
    }
}

fn fail(error: AgentError) -> i32 {
    eprintln!("Error [{}]: {}", error.code.as_str(), error.message);
    exit_code(&error)
}

fn state_exit_code(task: &Value) -> i32 {
    let state = task["state"].as_str().unwrap_or("");
    match state {
        "completed" => EXIT_OK,
        "failed" => {
            if task["error"]["timed_out"] == json!(true)
                || task["error"]["code"] == json!("task_timeout")
            {
                EXIT_TIMEOUT
            } else if task["error"]["code"] == json!("task_cancelled") {
                EXIT_CANCELLED
            } else {
                EXIT_FAILED
            }
        }
        "cancelled" | "interrupted" => EXIT_CANCELLED,
        "waiting_approval" => EXIT_TIMEOUT,
        _ => EXIT_FAILED,
    }
}

fn print_json(value: &Value) -> i32 {
    match serde_json::to_string_pretty(value) {
        Ok(text) => {
            println!("{text}");
            EXIT_OK
        }
        Err(error) => {
            eprintln!("Error: cannot encode JSON: {error}");
            EXIT_INTERNAL
        }
    }
}

async fn read_prompt(prompt: Option<String>, prompt_file: Option<String>) -> Result<String, i32> {
    match (prompt, prompt_file) {
        (Some(prompt), None) if !prompt.trim().is_empty() => Ok(prompt),
        (None, Some(file)) if file == "-" => {
            let mut buf = String::new();
            std::io::Read::read_to_string(&mut std::io::stdin(), &mut buf).map_err(|e| {
                eprintln!("Error: cannot read prompt from stdin: {e}");
                EXIT_USAGE
            })?;
            if buf.trim().is_empty() {
                eprintln!("Error: prompt from stdin is empty");
                return Err(EXIT_USAGE);
            }
            Ok(buf)
        }
        (None, Some(file)) => {
            let buf = std::fs::read_to_string(&file).map_err(|e| {
                eprintln!("Error: cannot read prompt file {file}: {e}");
                EXIT_USAGE
            })?;
            if buf.trim().is_empty() {
                eprintln!("Error: prompt file {file} is empty");
                return Err(EXIT_USAGE);
            }
            Ok(buf)
        }
        (Some(_), Some(_)) => {
            eprintln!("Error: provide either a prompt argument or --prompt-file, not both");
            Err(EXIT_USAGE)
        }
        (Some(_), None) => {
            eprintln!("Error: prompt argument is empty");
            Err(EXIT_USAGE)
        }
        (None, None) => {
            eprintln!("Error: prompt is required (positional, --prompt-file FILE, or --prompt-file - for stdin)");
            Err(EXIT_USAGE)
        }
    }
}

fn state_str(value: &Value) -> &str {
    value["state"].as_str().unwrap_or("unknown")
}

pub async fn run(db_dir: &Path, args: AgentArgs) -> i32 {
    match args.command {
        AgentCommand::List { json } => cmd_list(db_dir, json).await,
        AgentCommand::Inspect { agent, json } => cmd_inspect(db_dir, &agent, json).await,
        AgentCommand::Discover { json, workspace } => cmd_refresh(db_dir, json, workspace).await,
        AgentCommand::Refresh { json, workspace } => cmd_refresh(db_dir, json, workspace).await,
        AgentCommand::Run {
            agent,
            cwd,
            permission,
            workspace_mode,
            profile,
            model,
            provider,
            reasoning_effort,
            timeout_secs,
            background,
            request_id,
            prompt_file,
            wait_secs,
            cancel_on_interrupt,
            json,
            prompt,
        } => {
            let prompt = match read_prompt(prompt, prompt_file).await {
                Ok(prompt) => prompt,
                Err(code) => return code,
            };
            let cwd = cwd
                .unwrap_or_else(|| std::env::current_dir().unwrap_or_else(|_| PathBuf::from(".")));
            let cwd = match std::fs::canonicalize(&cwd) {
                Ok(path) => path.to_string_lossy().to_string(),
                Err(error) => {
                    eprintln!("Error: invalid --cwd {}: {error}", cwd.display());
                    return EXIT_USAGE;
                }
            };
            let permission = permission.replace('-', "_");
            if !matches!(permission.as_str(), "read_only" | "workspace_write") {
                eprintln!("Error: unsupported --permission `{permission}` (expected read_only or workspace_write)");
                return EXIT_USAGE;
            }
            let workspace_mode = workspace_mode
                .unwrap_or_else(|| "current".into())
                .replace('-', "_");
            if !matches!(workspace_mode.as_str(), "current" | "isolated_worktree") {
                eprintln!("Error: unsupported --workspace-mode `{workspace_mode}` (expected current or isolated_worktree)");
                return EXIT_USAGE;
            }
            let mut params = json!({
                "agent": agent,
                "cwd": cwd,
                "prompt": prompt,
                "permission": permission,
                "workspace_mode": workspace_mode,
                "caller": "cli",
                "caller_depth": std::env::var("MUXLAYER_AGENT_DEPTH").ok().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0),
            });
            for (key, value) in [
                ("profile", profile),
                ("model", model),
                ("provider", provider),
                ("reasoning_effort", reasoning_effort),
                ("request_id", request_id),
            ] {
                if let Some(value) = value {
                    params[key] = json!(value);
                }
            }
            if let Some(secs) = timeout_secs {
                params["timeout_secs"] = json!(secs);
            }
            cmd_submit(
                db_dir,
                "agent_run",
                params,
                background,
                wait_secs,
                cancel_on_interrupt,
                json,
            )
            .await
        }
        AgentCommand::Continue {
            session_id,
            prompt_file,
            permission,
            timeout_secs,
            background,
            request_id,
            cancel_on_interrupt,
            json,
            prompt,
        } => {
            let prompt = match read_prompt(prompt, prompt_file).await {
                Ok(prompt) => prompt,
                Err(code) => return code,
            };
            let mut params = json!({
                "session_id": session_id,
                "prompt": prompt,
                "caller": "cli",
                "caller_depth": std::env::var("MUXLAYER_AGENT_DEPTH").ok().and_then(|v| v.parse::<u32>().ok()).unwrap_or(0),
            });
            if let Some(secs) = timeout_secs {
                params["timeout_secs"] = json!(secs);
            }
            if let Some(permission) = permission {
                let normalized = permission.replace('-', "_");
                if !matches!(normalized.as_str(), "read_only" | "workspace_write") {
                    eprintln!("Error: unsupported --permission `{permission}`");
                    return EXIT_USAGE;
                }
                params["permission"] = json!(normalized);
            }
            if let Some(request_id) = request_id {
                params["request_id"] = json!(request_id);
            }
            cmd_submit(
                db_dir,
                "agent_continue",
                params,
                background,
                None,
                cancel_on_interrupt,
                json,
            )
            .await
        }
        AgentCommand::Status {
            task_id,
            json,
            events,
            after_seq,
        } => cmd_status(db_dir, &task_id, json, events, after_seq).await,
        AgentCommand::Wait {
            task_id,
            wait_secs,
            json,
        } => cmd_wait(db_dir, &task_id, wait_secs, json).await,
        AgentCommand::Events {
            task_id,
            after_seq,
            follow,
            jsonl,
            limit,
            wait_ms,
        } => cmd_events(db_dir, &task_id, after_seq, follow, jsonl, limit, wait_ms).await,
        AgentCommand::Result { task_id, json } => cmd_result(db_dir, &task_id, json).await,
        AgentCommand::Cancel { task_id, json } => cmd_cancel(db_dir, &task_id, json).await,
        AgentCommand::Sessions { command } => match command {
            SessionsCommand::List { agent, json } => {
                cmd_sessions(db_dir, agent.as_deref(), json).await
            }
        },
        AgentCommand::Manifest { command } => match command {
            ManifestCommand::Validate { file, json } => {
                cmd_manifest_validate(db_dir, &file, json).await
            }
            ManifestCommand::Import { file, json } => {
                cmd_manifest_import(db_dir, &file, json).await
            }
            ManifestCommand::Remove { agent, json } => {
                cmd_manifest_remove(db_dir, &agent, json).await
            }
        },
        AgentCommand::Catalog { command } => match command {
            CatalogCommand::Import { file, json } => cmd_catalog_import(db_dir, &file, json).await,
            CatalogCommand::Refresh { url, json } => {
                cmd_catalog_refresh(db_dir, url.as_deref(), json).await
            }
            CatalogCommand::Rollback { json } => cmd_catalog_rollback(db_dir, json).await,
            CatalogCommand::Status { json } => cmd_catalog_status(db_dir, json).await,
        },
        AgentCommand::Enable { agent, json } => cmd_enable(db_dir, &agent, true, json).await,
        AgentCommand::Disable { agent, json } => cmd_enable(db_dir, &agent, false, json).await,
        AgentCommand::Profiles { json } => cmd_profiles(db_dir, json).await,
        AgentCommand::Steer {
            task_id,
            prompt_file,
            mode,
            request_id,
            json,
            prompt,
        } => {
            let prompt = match read_prompt(prompt, prompt_file).await {
                Ok(prompt) => prompt,
                Err(code) => return code,
            };
            let mode = mode.replace('-', "_");
            if !matches!(mode.as_str(), "auto" | "steer" | "follow_up") {
                eprintln!("Error: unsupported --mode `{mode}` (expected auto, steer or follow_up)");
                return EXIT_USAGE;
            }
            let mut params = json!({"task_id": task_id, "prompt": prompt, "mode": mode});
            if let Some(request_id) = request_id {
                params["request_id"] = json!(request_id);
            }
            cmd_simple(db_dir, "agent_steer", params, json).await
        }
        AgentCommand::Approvals { command } => match command {
            ApprovalsCommand::List {
                task_id,
                status,
                json,
            } => {
                let mut params = json!({});
                if let Some(task_id) = task_id {
                    params["task_id"] = json!(task_id);
                }
                if let Some(status) = status {
                    params["status"] = json!(status.replace('-', "_"));
                }
                cmd_simple(db_dir, "agent_approvals", params, json).await
            }
            ApprovalsCommand::Respond {
                approval_id,
                decision,
                json,
            } => {
                let normalized = decision.replace('-', "_");
                if !matches!(
                    normalized.as_str(),
                    "allow_once" | "allow_within_task" | "allow_task" | "deny" | "cancel_task"
                ) {
                    eprintln!("Error: unsupported --decision `{decision}` (allow_once, allow_within_task, deny, cancel_task)");
                    return EXIT_USAGE;
                }
                cmd_simple(
                    db_dir,
                    "agent_approval_respond",
                    json!({
                        "approval_id": approval_id,
                        "decision": normalized,
                        "responder": "cli",
                    }),
                    json,
                )
                .await
            }
        },
        AgentCommand::Tree { root_task_id, json } => {
            cmd_simple(
                db_dir,
                "agent_task_tree",
                json!({"root_task_id": root_task_id}),
                json,
            )
            .await
        }
        AgentCommand::Changes {
            task_id,
            include_diff,
            json,
        } => {
            cmd_simple(
                db_dir,
                "agent_changes",
                json!({"task_id": task_id, "include_diff": include_diff}),
                json,
            )
            .await
        }
        AgentCommand::Workspaces { json } => {
            cmd_simple(db_dir, "agent_workspaces", json!({}), json).await
        }
        AgentCommand::WorktreeRemove {
            path,
            discard,
            json,
        } => {
            cmd_simple(
                db_dir,
                "agent_worktree_remove",
                json!({"path": path, "discard": discard}),
                json,
            )
            .await
        }
    }
}

async fn cmd_simple(db_dir: &Path, method: &str, params: Value, json: bool) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(client) => client,
        Err(error) => return fail(error),
    };
    let value = match client.call(method, params).await {
        Ok(value) => value,
        Err(error) => return fail(error),
    };
    if json {
        print_json(&value)
    } else {
        match serde_json::to_string_pretty(&value) {
            Ok(text) => {
                println!("{text}");
                EXIT_OK
            }
            Err(error) => {
                eprintln!("Error: cannot encode JSON: {error}");
                EXIT_INTERNAL
            }
        }
    }
}

async fn cmd_list(db_dir: &Path, json: bool) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let value = match client.call("agent_list", json!({})).await {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    if json {
        return print_json(&value);
    }
    let agents = value["agents"].as_array().cloned().unwrap_or_default();
    println!(
        "{:<16} {:<12} {:<16} {:<12} {:<10} {:<10} ENABLED",
        "ID", "NAME", "STATUS", "VERSION", "ADAPTER", "SOURCE"
    );
    for agent in agents {
        println!(
            "{:<16} {:<12} {:<16} {:<12} {:<10} {:<10} {}",
            agent["id"].as_str().unwrap_or("-"),
            agent["name"]
                .as_str()
                .unwrap_or("-")
                .chars()
                .take(12)
                .collect::<String>(),
            agent["discovery_status"].as_str().unwrap_or("-"),
            agent["version"].as_str().unwrap_or("-"),
            agent["adapter"].as_str().unwrap_or("-"),
            agent["source"].as_str().unwrap_or("-"),
            if agent["enabled"] == json!(true) {
                "yes"
            } else {
                "no"
            },
        );
    }
    EXIT_OK
}

async fn cmd_inspect(db_dir: &Path, agent: &str, json: bool) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let value = match client.call("agent_inspect", json!({"agent": agent})).await {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    if json {
        return print_json(&value);
    }
    let descriptor = &value["descriptor"];
    println!("Agent:        {}", descriptor["id"].as_str().unwrap_or("-"));
    println!(
        "Name:         {}",
        descriptor["name"].as_str().unwrap_or("-")
    );
    println!(
        "Protocol:     {} ({})",
        descriptor["protocol"].as_str().unwrap_or("-"),
        descriptor["adapter"].as_str().unwrap_or("-")
    );
    println!(
        "Source:       {}",
        descriptor["source"].as_str().unwrap_or("-")
    );
    println!(
        "Status:       {} (installed={}, enabled={}, trusted={})",
        descriptor["discovery_status"].as_str().unwrap_or("-"),
        descriptor["installed"],
        descriptor["enabled"],
        descriptor["trusted"]
    );
    println!(
        "Version:      {}",
        descriptor["version"].as_str().unwrap_or("-")
    );
    println!(
        "Executable:   {}",
        descriptor["executable"].as_str().unwrap_or("-")
    );
    println!(
        "Aliases:      {}",
        descriptor["aliases"]
            .as_array()
            .map(|a| a
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(", "))
            .unwrap_or_default()
    );
    println!(
        "Capabilities: {}",
        descriptor["capabilities"]
            .as_object()
            .map(|m| m
                .iter()
                .filter(|(_, v)| v == &&json!(true))
                .map(|(k, _)| k.as_str())
                .collect::<Vec<_>>()
                .join(", "))
            .unwrap_or_default()
    );
    if let Some(path) = value["source_path"].as_str() {
        println!("Manifest:     {path}");
    }
    if let Some(sha) = value["sha256"].as_str() {
        println!("SHA-256:      {sha}");
    }
    if let Some(error) = descriptor["error"].as_str() {
        println!("Note:         {error}");
    }
    EXIT_OK
}

async fn cmd_refresh(db_dir: &Path, json: bool, workspace: Option<PathBuf>) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let params = match workspace {
        Some(workspace) => json!({"workspace": workspace.to_string_lossy()}),
        None => json!({}),
    };
    let value = match client.call("agent_registry_refresh", params).await {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    if json {
        return print_json(&value);
    }
    println!(
        "Registry revision {}, {} agents usable, {} registry errors",
        value["revision"],
        value["discovered"],
        value["errors"].as_array().map(Vec::len).unwrap_or(0)
    );
    for error in value["errors"].as_array().cloned().unwrap_or_default() {
        println!(
            "  [{}/{}] {}: {}",
            error["source"].as_str().unwrap_or("-"),
            error["file"].as_str().unwrap_or("-"),
            error["code"].as_str().unwrap_or("-"),
            error["message"].as_str().unwrap_or("-")
        );
    }
    EXIT_OK
}

async fn cmd_submit(
    db_dir: &Path,
    method: &str,
    params: Value,
    background: bool,
    wait_secs: Option<u64>,
    cancel_on_interrupt: bool,
    json: bool,
) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let submission = match client.call(method, params).await {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    if background {
        if json {
            return print_json(&submission);
        }
        println!("task_id: {}", submission["task_id"].as_str().unwrap_or("-"));
        println!(
            "session_id: {}",
            submission["session_id"].as_str().unwrap_or("-")
        );
        println!("state: {}", state_str(&submission));
        return EXIT_OK;
    }
    let task_id = submission["task_id"]
        .as_str()
        .unwrap_or_default()
        .to_string();
    if json {
        // 前台模式：等待结束后输出任务完整记录。
    } else {
        println!(
            "Submitted task {task_id} (session {})",
            submission["session_id"].as_str().unwrap_or("-")
        );
    }
    let mut interrupted = false;
    loop {
        let wait = if let Some(secs) = wait_secs {
            secs.min(45)
        } else {
            30
        };
        let result = tokio::select! {
            result = client.call("agent_wait", json!({"task_id": task_id, "wait_secs": wait})) => Some(result),
            _ = tokio::signal::ctrl_c() => { interrupted = true; None }
        };
        let Some(result) = result else {
            break;
        };
        let response = match result {
            Ok(v) => v,
            Err(e) => return fail(e),
        };
        if !json && response["state_changed"] == json!(true) {
            println!("state: {}", state_str(&response));
        }
        if response["terminal"] == json!(true) {
            break;
        }
    }
    if interrupted {
        if cancel_on_interrupt {
            let mut cancel_client = match Client::open(db_dir).await {
                Ok(c) => c,
                Err(e) => return fail(e),
            };
            match cancel_client
                .call("agent_cancel", json!({"task_id": task_id}))
                .await
            {
                Ok(_) => eprintln!("Cancellation requested for task {task_id}."),
                Err(e) => {
                    eprintln!("Cancellation failed: {}", e.message);
                    return exit_code(&e);
                }
            }
        } else {
            eprintln!("Stopped waiting; task {task_id} continues in the background. Use `agentgate-serve agent status {task_id}` to check it.");
        }
        return EXIT_INTERRUPTED;
    }
    cmd_result(db_dir, &task_id, json).await
}

async fn cmd_status(
    db_dir: &Path,
    task_id: &str,
    json: bool,
    events: bool,
    after_seq: Option<u64>,
) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let mut params = json!({"task_id": task_id});
    if events {
        params["events_offset"] = json!(after_seq.unwrap_or(0));
        params["events_limit"] = json!(100);
    }
    let value = match client.call("agent_status", params).await {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    if json {
        print_json(&value);
        return state_exit_code(&value);
    }
    println!("Task:     {}", value["task_id"].as_str().unwrap_or("-"));
    println!("Session:  {}", value["session_id"].as_str().unwrap_or("-"));
    println!("State:    {}", state_str(&value));
    if let Some(answer) = value["final_answer"].as_str() {
        println!("Answer:\n{answer}");
    }
    if let Some(error) = value.get("error").filter(|e| !e.is_null()) {
        println!(
            "Error:    [{}] {}",
            error["code"].as_str().unwrap_or("-"),
            error["message"].as_str().unwrap_or("-")
        );
    }
    if take_identity(&value).is_some() {
        println!("Identity: {}", value["identity"]);
    }
    state_exit_code(&value)
}

fn take_identity(_value: &Value) -> Option<()> {
    None
}

async fn cmd_wait(db_dir: &Path, task_id: &str, wait_secs: Option<u64>, json: bool) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let params = json!({
        "task_id": task_id,
        "wait_secs": wait_secs.unwrap_or(30).min(45),
    });
    let value = match client.call("agent_wait", params).await {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    if json {
        return print_json(&value);
    }
    println!(
        "task {} state={} terminal={} changed={} last_seq={}{}",
        task_id,
        state_str(&value),
        value["terminal"],
        value["changed"],
        value["last_seq"],
        if value["wait_timed_out"] == json!(true) {
            " (wait timed out; task not cancelled)"
        } else {
            ""
        }
    );
    EXIT_OK
}

async fn cmd_events(
    db_dir: &Path,
    task_id: &str,
    after_seq: Option<u64>,
    follow: bool,
    jsonl: bool,
    limit: Option<u32>,
    wait_ms: Option<u64>,
) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let mut cursor = after_seq.unwrap_or(0);
    loop {
        let mut params = json!({
            "task_id": task_id,
            "after_seq": cursor,
            "limit": limit.unwrap_or(100),
        });
        if follow {
            params["wait_ms"] = json!(wait_ms.unwrap_or(10_000));
        }
        let page = match client.call("agent_events", params).await {
            Ok(v) => v,
            Err(e) => return fail(e),
        };
        let events = page["events"].as_array().cloned().unwrap_or_default();
        for event in &events {
            if jsonl {
                println!("{}", serde_json::to_string(event).unwrap_or_default());
            } else {
                println!(
                    "[{}] {} {} {}",
                    event["seq"],
                    event["ts"].as_str().unwrap_or("-"),
                    event["kind"].as_str().unwrap_or("-"),
                    event["payload"]
                );
            }
        }
        cursor = page["next_seq"].as_u64().unwrap_or(cursor);
        let terminal = page["terminal"] == json!(true);
        if !follow {
            break;
        }
        if terminal && events.is_empty() && page["has_more"] != json!(true) {
            break;
        }
        let interrupted = tokio::select! {
            _ = tokio::time::sleep(std::time::Duration::from_millis(10)) => false,
            _ = tokio::signal::ctrl_c() => true
        };
        if interrupted {
            break;
        }
    }
    EXIT_OK
}

async fn cmd_result(db_dir: &Path, task_id: &str, json: bool) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let task = match client
        .call("agent_status", json!({"task_id": task_id}))
        .await
    {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    if json {
        let summary = json!({
            "task_id": task["task_id"],
            "session_id": task["session_id"],
            "run_id": task["run_id"],
            "state": task["state"],
            "final_answer": task["final_answer"],
            "error": task["error"],
            "identity": task["identity"],
            "native_session_id": task["thread_id"],
        });
        print_json(&summary);
        return state_exit_code(&task);
    }
    let state = state_str(&task);
    if let Some(answer) = task["final_answer"].as_str() {
        println!("{answer}");
    }
    if let Some(error) = task.get("error").filter(|e| !e.is_null()) {
        eprintln!(
            "Error [{}]: {}",
            error["code"].as_str().unwrap_or("-"),
            error["message"].as_str().unwrap_or("-")
        );
    }
    if state != "completed" {
        eprintln!("state: {state}");
    }
    state_exit_code(&task)
}

async fn cmd_cancel(db_dir: &Path, task_id: &str, json: bool) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let task = match client
        .call("agent_cancel", json!({"task_id": task_id}))
        .await
    {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    if json {
        return print_json(&task);
    }
    println!(
        "task {} state={} cancel_requested={}",
        task_id,
        state_str(&task),
        task["cancel_requested"]
    );
    EXIT_OK
}

async fn cmd_sessions(db_dir: &Path, agent: Option<&str>, json: bool) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let params = match agent {
        Some(agent) => json!({"agent": agent}),
        None => json!({}),
    };
    let value = match client.call("agent_sessions_list", params).await {
        Ok(v) => v,
        Err(e) => return fail(e),
    };
    if json {
        return print_json(&value);
    }
    for session in value["sessions"].as_array().cloned().unwrap_or_default() {
        println!(
            "{}  agent={}  active_task={}  thread={}  cwd={}",
            session["session_id"].as_str().unwrap_or("-"),
            session["agent"].as_str().unwrap_or("-"),
            session["active_task_id"].as_str().unwrap_or("-"),
            session["thread_id"].as_str().unwrap_or("-"),
            session["cwd"].as_str().unwrap_or("-"),
        );
    }
    EXIT_OK
}

async fn read_text_file_or_stdin(file: &str) -> Result<String, i32> {
    if file == "-" {
        let mut buf = String::new();
        std::io::Read::read_to_string(&mut std::io::stdin(), &mut buf).map_err(|e| {
            eprintln!("Error: cannot read stdin: {e}");
            EXIT_USAGE
        })?;
        Ok(buf)
    } else {
        std::fs::read_to_string(file).map_err(|e| {
            eprintln!("Error: cannot read {file}: {e}");
            EXIT_USAGE
        })
    }
}

async fn cmd_manifest_validate(db_dir: &Path, file: &str, json: bool) -> i32 {
    let raw = match read_text_file_or_stdin(file).await {
        Ok(raw) => raw,
        Err(code) => return code,
    };
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    match client
        .call("agent_manifest_validate", json!({"raw": raw}))
        .await
    {
        Ok(value) => {
            if json {
                print_json(&value);
                return EXIT_OK;
            }
            println!(
                "Manifest OK: id={} name={} protocol={} adapter={} resume={} read_only={}",
                value["id"].as_str().unwrap_or("-"),
                value["name"].as_str().unwrap_or("-"),
                value["protocol"].as_str().unwrap_or("-"),
                value["adapter"].as_str().unwrap_or("-"),
                value["supports_resume"],
                value["read_only"],
            );
            EXIT_OK
        }
        Err(e) => fail(e),
    }
}

async fn cmd_manifest_import(db_dir: &Path, file: &str, json: bool) -> i32 {
    let raw = match read_text_file_or_stdin(file).await {
        Ok(raw) => raw,
        Err(code) => return code,
    };
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    match client
        .call("agent_manifest_import", json!({"raw": raw}))
        .await
    {
        Ok(value) => {
            if json {
                print_json(&value);
                return EXIT_OK;
            }
            println!(
                "Imported {} -> {} (sha256 {}, updated={}). It is NOT trusted yet; review and run `agentgate-serve agent enable {}`.",
                value["id"].as_str().unwrap_or("-"),
                value["path"].as_str().unwrap_or("-"),
                value["sha256"].as_str().unwrap_or("-"),
                value["updated"],
                value["id"].as_str().unwrap_or("-"),
            );
            EXIT_OK
        }
        Err(e) => fail(e),
    }
}

async fn cmd_manifest_remove(db_dir: &Path, agent: &str, json: bool) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    match client
        .call("agent_manifest_remove", json!({"agent": agent}))
        .await
    {
        Ok(value) => {
            if json {
                print_json(&value);
                return EXIT_OK;
            }
            println!("Removed user manifest for {agent}.");
            EXIT_OK
        }
        Err(e) => fail(e),
    }
}

async fn cmd_catalog_import(db_dir: &Path, file: &str, json: bool) -> i32 {
    let raw = match read_text_file_or_stdin(file).await {
        Ok(raw) => raw,
        Err(code) => return code,
    };
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    match client
        .call(
            "agent_catalog_import",
            json!({"raw": raw, "source": format!("local-file:{file}")}),
        )
        .await
    {
        Ok(value) => {
            if json {
                print_json(&value);
                return EXIT_OK;
            }
            println!(
                "Imported ACP registry {}: {} entries, {} converted, {} skipped (cache sha256 {})",
                value["version"].as_str().unwrap_or("-"),
                value["entries"],
                value["converted"],
                value["skipped"],
                value["sha256"].as_str().unwrap_or("-"),
            );
            println!(
                "Catalog entries require explicit trust (`agent enable <id>`) before running."
            );
            EXIT_OK
        }
        Err(e) => fail(e),
    }
}

async fn cmd_catalog_refresh(db_dir: &Path, url: Option<&str>, json: bool) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let params = match url {
        Some(url) => json!({"url": url}),
        None => json!({}),
    };
    match client.call("agent_catalog_refresh", params).await {
        Ok(value) => {
            if json {
                print_json(&value);
                return EXIT_OK;
            }
            println!(
                "Catalog refreshed: version {} ({} entries, {} converted, source {})",
                value["version"].as_str().unwrap_or("-"),
                value["entries"],
                value["converted"],
                value["source"].as_str().unwrap_or("-"),
            );
            EXIT_OK
        }
        Err(e) => fail(e),
    }
}

async fn cmd_catalog_rollback(db_dir: &Path, json: bool) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    match client.call("agent_catalog_rollback", json!({})).await {
        Ok(value) => {
            if json {
                print_json(&value);
                return if value["rolled_back"] == json!(true) {
                    EXIT_OK
                } else {
                    EXIT_FAILED
                };
            }
            println!("{}", value["message"].as_str().unwrap_or("-"));
            if value["rolled_back"] == json!(true) {
                EXIT_OK
            } else {
                EXIT_FAILED
            }
        }
        Err(e) => fail(e),
    }
}

async fn cmd_catalog_status(db_dir: &Path, json: bool) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    match client.call("agent_catalog_status", json!({})).await {
        Ok(value) => {
            if json {
                return print_json(&value);
            }
            match value.get("meta").filter(|m| !m.is_null()) {
                Some(meta) => println!(
                    "ACP catalog cache: version {} source {} fetched_at {} sha256 {}",
                    meta["version"].as_str().unwrap_or("-"),
                    meta["source"].as_str().unwrap_or("-"),
                    meta["fetched_at"].as_str().unwrap_or("-"),
                    meta["sha256"].as_str().unwrap_or("-"),
                ),
                None => println!("No ACP catalog cache is installed."),
            }
            EXIT_OK
        }
        Err(e) => fail(e),
    }
}

async fn cmd_enable(db_dir: &Path, agent: &str, enable: bool, json: bool) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let method = if enable {
        "agent_enable"
    } else {
        "agent_disable"
    };
    match client.call(method, json!({"agent": agent})).await {
        Ok(value) => {
            if json {
                print_json(&value);
                return EXIT_OK;
            }
            println!(
                "{} {} (enabled={}, trusted={}, status={})",
                if enable { "Enabled" } else { "Disabled" },
                agent,
                value["descriptor"]["enabled"],
                value["descriptor"]["trusted"],
                value["descriptor"]["discovery_status"]
                    .as_str()
                    .unwrap_or("-"),
            );
            EXIT_OK
        }
        Err(e) => fail(e),
    }
}

async fn cmd_profiles(db_dir: &Path, json: bool) -> i32 {
    let mut client = match Client::open(db_dir).await {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    match client.call("agent_profiles", json!({})).await {
        Ok(value) => {
            if json {
                return print_json(&value);
            }
            let profiles = value["profiles"].as_array().cloned().unwrap_or_default();
            if profiles.is_empty() {
                println!("(no profiles configured; place profiles.toml under <db-dir>/agents/)");
            }
            for profile in profiles {
                println!(
                    "{}  agent={}  provider={}  model={}  reasoning_effort={}",
                    profile["id"].as_str().unwrap_or("-"),
                    profile["agent"].as_str().unwrap_or("-"),
                    profile["provider"].as_str().unwrap_or("-"),
                    profile["model"].as_str().unwrap_or("-"),
                    profile["reasoning_effort"].as_str().unwrap_or("-"),
                );
            }
            EXIT_OK
        }
        Err(e) => fail(e),
    }
}
