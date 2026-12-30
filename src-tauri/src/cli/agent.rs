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
    /// Run a read-only task
    Run {
        agent: String,
        #[arg(long)]
        cwd: Option<PathBuf>,
        #[arg(long, default_value = "read_only")]
        permission: String,
        #[arg(long)]
        profile: Option<String>,
        #[arg(long)]
        model: Option<String>,
        #[arg(long)]
        provider: Option<String>,
        #[arg(long)]
        reasoning_effort: Option<String>,
        #[arg(long)]
        timeout_secs: Option<u64>,
        #[arg(long)]
        background: bool,
        #[arg(long)]
        request_id: Option<String>,
        #[arg(long)]
        prompt_file: Option<String>,
        #[arg(long)]
        wait_secs: Option<u64>,
        #[arg(long)]
        cancel_on_interrupt: bool,
        #[arg(long)]
        json: bool,
        prompt: Option<String>,
    },
    /// Continue an existing session
    Continue {
        session_id: String,
        #[arg(long)]
        prompt_file: Option<String>,
        #[arg(long)]
        timeout_secs: Option<u64>,
        #[arg(long)]
        background: bool,
        #[arg(long)]
        request_id: Option<String>,
        #[arg(long)]
        cancel_on_interrupt: bool,
        #[arg(long)]
        json: bool,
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
    /// Bounded wait for a task
    Wait {
        task_id: String,
        #[arg(long)]
        wait_secs: Option<u64>,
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
        let inner = ipc::ensure_service(db_dir, &executable).await?;
        Ok(Self { inner })
    }
    async fn call(&mut self, method: &str, params: Value) -> Result<Value, AgentError> {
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
        | ErrorCode::IdempotencyConflict
        | ErrorCode::RecursionDetected => EXIT_BUSY,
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
            let mut params = json!({
                "agent": agent,
                "cwd": cwd,
                "prompt": prompt,
                "permission": permission,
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
        "{:<16} {:<12} {:<16} {:<12} {:<10} {:<10} {}",
        "ID", "NAME", "STATUS", "VERSION", "ADAPTER", "SOURCE", "ENABLED"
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
            result = tokio::time::sleep(std::time::Duration::from_millis(10)) => { let _ = result; false }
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
