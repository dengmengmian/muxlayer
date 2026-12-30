//! Agent Gateway R0 integration tests: declarative manifests, ACP client,
//! CLI runner, Pi RPC adapter, registry trust/zero-code flow, IPC wait/events.
use agentgate_lib::agent_gateway::pi_rpc::PiRpcFactory;
use agentgate_lib::agent_gateway::{
    ipc, AdapterFactory, AgentDescriptor, AgentError, AgentService, EventsQuery, PermissionMode,
    RegistryRuntime, RunRequest, TaskState, WaitRequest,
};
use agentgate_lib::storage::db::init_database;
use serde_json::json;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

fn init_owner_helper() {
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        if let Some(path) = option_env!("CARGO_BIN_EXE_agentgate-process-owner") {
            std::env::set_var("AGENTGATE_PROCESS_OWNER_BIN", path);
        }
    });
}

fn fixtures_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn fixture(name: &str) -> PathBuf {
    let path = fixtures_dir().join(name);
    assert!(path.is_file(), "missing fixture {}", path.display());
    path
}

fn write_manifest(data_dir: &Path, raw: &str) {
    let dir = data_dir.join("agents");
    std::fs::create_dir_all(&dir).unwrap();
    let manifest: toml::Value = toml::from_str(raw).unwrap();
    let id = manifest["id"].as_str().unwrap();
    std::fs::write(dir.join(format!("{id}.toml")), raw).unwrap();
}

async fn build_service(data_dir: &Path) -> (Arc<AgentService>, Arc<RegistryRuntime>) {
    let pool = init_database(&data_dir.to_path_buf()).unwrap();
    let store = agentgate_lib::agent_gateway::SqliteStore::new(pool);
    let registry = RegistryRuntime::new(data_dir.to_path_buf(), store.clone()).unwrap();
    registry.refresh().await.unwrap();
    let service = Arc::new(AgentService::with_registry(registry.clone(), store).unwrap());
    (service, registry)
}

fn run_request(agent: &str, cwd: &Path, prompt: &str) -> RunRequest {
    RunRequest {
        agent: agent.into(),
        cwd: cwd.to_path_buf(),
        prompt: prompt.into(),
        permission: PermissionMode::ReadOnly,
        ..RunRequest::default()
    }
}

async fn wait_terminal(service: &AgentService, task_id: &str) -> TaskRecordView {
    loop {
        let wait = service
            .wait(WaitRequest {
                task_id: task_id.into(),
                wait_secs: Some(10),
                return_on_progress: false,
            })
            .await
            .unwrap();
        if wait.terminal {
            let task = service.status(task_id).unwrap();
            return TaskRecordView { task };
        }
    }
}

struct TaskRecordView {
    task: agentgate_lib::agent_gateway::TaskRecord,
}

impl TaskRecordView {
    fn state(&self) -> TaskState {
        self.task.state
    }
    fn answer(&self) -> Option<&str> {
        self.task.final_answer.as_deref()
    }
    fn error(&self) -> Option<&AgentError> {
        self.task.error.as_ref()
    }
}

fn acp_manifest(id: &str, script: &Path) -> String {
    format!(
        r#"
schema = 1
id = "{id}"
name = "Fixture ACP {id}"
description = "Deterministic ACP protocol fixture for tests"
protocol = "acp"
command = "{}"

[acp]
env = ["FAKE_ACP_STATE", "FAKE_ACP_PERM_OUT", "FAKE_ACP_LOAD"]

[discovery]
bin_names = ["fake-acp-{id}"]

[capabilities]
permission_enforcement = "protocol_permission"
"#,
        script.display()
    )
}

fn cli_manifest(id: &str, script: &Path, mode: &str) -> String {
    let run_section = match mode {
        "plain" => {
            r#"
[run]
args = ["plain"]
input = "stdin"
"#
        }
        "arg" => {
            r#"
[run]
args = ["run-arg", "--cwd", "{{cwd}}", "{{prompt}}"]
input = "arg"
"#
        }
        _ => {
            r#"
[run]
args = ["run", "--format", "jsonl", "--cwd", "{{cwd}}"]
input = "stdin"

[resume]
args = ["resume", "{{session_id}}", "--format", "jsonl", "--cwd", "{{cwd}}"]
input = "stdin"
"#
        }
    };
    let output_section = match mode {
        "plain" => {
            r#"
[output]
format = "text"
"#
        }
        "arg" => {
            r#"
[output]
format = "jsonl"
event = "$.event"
session_id = "$.session_id"
message = "$.text"
"#
        }
        _ => {
            r#"
[output]
format = "jsonl"
event = "$.event"
session_id = "$.session_id"
message = "$.text"
done_event = "done"
error_event = "error"
error_message = "$.message"
error_code = "$.code"
model = "$.model"
provider = "$.provider"

[exit_codes]
"0" = "ok"
"4" = "session_not_found"
"7" = "agent_error"
"2" = "output_invalid"
"#
        }
    };
    format!(
        r#"
schema = 1
id = "{id}"
name = "Fixture CLI {id}"
description = "Deterministic declarative CLI fixture"
protocol = "cli"
command = "{}"

[limits]
max_output_bytes = 4096

[env]
allow = ["FAKE_CLI_STATE", "FAKE_CLI_ARGV"]

[discovery]
bin_names = ["fake-cli-{id}"]
version_args = ["--version"]
version_pattern = "fake-cli\\s+(\\d+\\.\\d+\\.\\d+)"
{run_section}
{output_section}

[capabilities]
permission_enforcement = "agent_native"
"#,
        script.display()
    )
}

#[tokio::test]
#[serial_test::serial(env)]
async fn acp_manifest_full_read_only_flow_permission_resume_cancel() {
    init_owner_helper();
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let workspace = dir.path().join("repo");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();
    let state = dir.path().join("acp-state.json");
    let perm_out = dir.path().join("acp-perm.txt");
    std::env::set_var("FAKE_ACP_STATE", &state);
    std::env::set_var("FAKE_ACP_PERM_OUT", &perm_out);
    std::env::set_var("FAKE_ACP_LOAD", "1");
    let script = fixture("fake_acp_agent.py");
    write_manifest(&data_dir, &acp_manifest("foo-acp", &script));

    let (service, registry) = build_service(&data_dir).await;
    // 未信任的 user manifest 不能执行。
    let err = service
        .run(run_request("foo-acp", &workspace, "hello"))
        .unwrap_err();
    assert_eq!(
        err.code,
        agentgate_lib::agent_gateway::ErrorCode::TrustRequired
    );
    // 用户显式启用（= 确认信任当前内容哈希）。
    let descriptor = registry.set_enabled("foo-acp", true).unwrap();
    assert!(descriptor.trusted && descriptor.enabled);
    registry.refresh_discovery().await.unwrap();
    let descriptor = registry
        .list()
        .into_iter()
        .find(|d| d.id == "foo-acp")
        .unwrap();
    assert_eq!(descriptor.discovery_status, "available");
    assert!(descriptor.capabilities.run && descriptor.capabilities.read_only);
    assert!(
        !descriptor.capabilities.resume,
        "resume must not be claimed before ACP negotiate"
    );

    // 1) 首次运行
    let sub = service
        .run(run_request("foo-acp", &workspace, "hello acp"))
        .unwrap();
    assert!(!sub.run_id.is_empty());
    let task = wait_terminal(&service, &sub.task_id).await;
    assert_eq!(task.state(), TaskState::Completed, "{:?}", task.error());
    assert_eq!(task.answer(), Some("ACP[1]: hello acp"));
    let identity = task.task.identity.as_ref().unwrap();
    assert_eq!(identity.reported["model"], json!("fake-acp-model"));

    // 持久化事件 + 游标
    let page = service
        .events(EventsQuery {
            task_id: sub.task_id.clone(),
            after_seq: 0,
            limit: Some(100),
            wait_ms: None,
            types: vec![],
        })
        .await
        .unwrap();
    let kinds: Vec<&str> = page.events.iter().map(|e| e.kind.as_str()).collect();
    assert!(kinds.contains(&"session.created"));
    assert!(kinds.contains(&"task.started"));
    assert!(kinds.contains(&"message.delta"));
    assert!(kinds.contains(&"task.completed"));
    let seqs: Vec<u64> = page.events.iter().map(|e| e.seq).collect();
    let mut sorted = seqs.clone();
    sorted.sort_unstable();
    assert_eq!(seqs, sorted, "event seq must be monotonic");
    assert!(page.terminal);

    // 协商后的能力：loadSession=true → resume/continue 生效。
    let descriptor = registry
        .list()
        .into_iter()
        .find(|d| d.id == "foo-acp")
        .unwrap();
    assert!(descriptor.capabilities.resume && descriptor.capabilities.continue_session);

    // 2) 同 Session 续跑（session/load，历史重放不得污染回答）
    let sub2 = service
        .continue_session(agentgate_lib::agent_gateway::ContinueRequest {
            session_id: sub.session_id.clone(),
            prompt: "second turn".into(),
            ..Default::default()
        })
        .unwrap();
    assert_eq!(sub2.session_id, sub.session_id);
    let task2 = wait_terminal(&service, &sub2.task_id).await;
    assert_eq!(task2.state(), TaskState::Completed, "{:?}", task2.error());
    let answer2 = task2.answer().unwrap();
    assert!(
        answer2.starts_with("ACP-RESUMED[2]: second turn"),
        "{answer2}"
    );
    assert!(!answer2.contains("REPLAYED-HISTORY"));

    // 3) ACP 权限请求在只读模式下必须拒绝（绝不自动批准）。
    let sub3 = service
        .run(run_request("foo-acp", &workspace, "PERM try write"))
        .unwrap();
    let task3 = wait_terminal(&service, &sub3.task_id).await;
    assert_eq!(task3.state(), TaskState::Completed, "{:?}", task3.error());
    assert!(
        task3.answer().unwrap().contains("cancelled"),
        "{:?}",
        task3.answer()
    );
    let perm = std::fs::read_to_string(&perm_out).unwrap();
    assert!(
        perm.contains("cancelled"),
        "permission response was: {perm}"
    );
    let has_denial_event = service
        .status(&sub3.task_id)
        .unwrap()
        .events
        .iter()
        .any(|e| e.kind == "permission_request" && e.message.contains("Denied permission request"));
    assert!(has_denial_event);

    // 4) 取消：session/cancel → stopReason cancelled → Cancelled
    let sub4 = service
        .run(run_request("foo-acp", &workspace, "SLOW task"))
        .unwrap();
    for _ in 0..200 {
        if service.status(&sub4.task_id).unwrap().state == TaskState::Running
            && service.status(&sub4.task_id).unwrap().turn_id.is_some()
        {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    let cancelled = service.cancel(&sub4.task_id).await.unwrap();
    assert!(cancelled.cancel_requested);
    let task4 = wait_terminal(&service, &sub4.task_id).await;
    assert_eq!(task4.state(), TaskState::Cancelled, "{:?}", task4.error());

    std::env::remove_var("FAKE_ACP_STATE");
    std::env::remove_var("FAKE_ACP_PERM_OUT");
    std::env::remove_var("FAKE_ACP_LOAD");
}

#[tokio::test]
#[serial_test::serial(env)]
async fn acp_without_load_session_rejects_continue_without_creating_new_session() {
    init_owner_helper();
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let workspace = dir.path().join("repo");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();
    std::env::set_var("FAKE_ACP_LOAD", "0");
    let script = fixture("fake_acp_agent.py");
    write_manifest(&data_dir, &acp_manifest("foo-lean", &script));
    let (service, registry) = build_service(&data_dir).await;
    registry.set_enabled("foo-lean", true).unwrap();
    registry.refresh_discovery().await.unwrap();
    let sub = service
        .run(run_request("foo-lean", &workspace, "first"))
        .unwrap();
    let task = wait_terminal(&service, &sub.task_id).await;
    assert_eq!(task.state(), TaskState::Completed);
    let descriptor = registry
        .list()
        .into_iter()
        .find(|d| d.id == "foo-lean")
        .unwrap();
    assert!(!descriptor.capabilities.resume);
    assert!(!descriptor.supports_continuation);
    let err = service
        .continue_session(agentgate_lib::agent_gateway::ContinueRequest {
            session_id: sub.session_id.clone(),
            prompt: "should fail".into(),
            ..Default::default()
        })
        .unwrap_err();
    assert_eq!(
        err.code,
        agentgate_lib::agent_gateway::ErrorCode::UnsupportedCapability
    );
    // 没有偷偷创建第二个会话。
    assert_eq!(service.sessions().len(), 1);
    std::env::remove_var("FAKE_ACP_LOAD");
}

#[tokio::test]
#[serial_test::serial(env)]
async fn declarative_cli_manifest_run_resume_errors_and_exit_codes() {
    init_owner_helper();
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let workspace = dir.path().join("repo");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();
    let state = dir.path().join("cli-state.json");
    let argv_out = dir.path().join("cli-argv.json");
    std::env::set_var("FAKE_CLI_STATE", &state);
    std::env::set_var("FAKE_CLI_ARGV", &argv_out);
    let script = fixture("fake_cli_agent.py");
    write_manifest(&data_dir, &cli_manifest("foo-cli", &script, "jsonl"));
    write_manifest(&data_dir, &cli_manifest("foo-plain", &script, "plain"));
    write_manifest(&data_dir, &cli_manifest("foo-arg", &script, "arg"));

    let (service, registry) = build_service(&data_dir).await;
    for id in ["foo-cli", "foo-plain", "foo-arg"] {
        registry.set_enabled(id, true).unwrap();
    }
    registry.refresh_discovery().await.unwrap();
    let cli = registry
        .list()
        .into_iter()
        .find(|d| d.id == "foo-cli")
        .unwrap();
    assert_eq!(cli.version.as_deref(), Some("1.2.3"));
    assert!(cli.capabilities.resume && cli.capabilities.continue_session);
    assert!(cli.capabilities.read_only && cli.capabilities.structured_output);

    // run + resume
    let sub = service
        .run(run_request("foo-cli", &workspace, "hello cli"))
        .unwrap();
    let task = wait_terminal(&service, &sub.task_id).await;
    assert_eq!(task.state(), TaskState::Completed, "{:?}", task.error());
    assert_eq!(task.answer(), Some("CLI[1]: hello cli"));
    let session = service.session(&sub.session_id).unwrap();
    let native = session.thread_id.clone().expect("native session id mapped");
    assert!(native.starts_with("cli-"), "{native}");
    assert_eq!(task.task.thread_id.as_deref(), Some(native.as_str()));
    let identity = task.task.identity.as_ref().unwrap();
    assert_eq!(identity.reported["model"], json!("fake-cli-model"));
    assert_eq!(identity.reported["provider"], json!("fake-cli-provider"));

    let sub2 = service
        .continue_session(agentgate_lib::agent_gateway::ContinueRequest {
            session_id: sub.session_id.clone(),
            prompt: "again".into(),
            ..Default::default()
        })
        .unwrap();
    let task2 = wait_terminal(&service, &sub2.task_id).await;
    assert_eq!(task2.state(), TaskState::Completed, "{:?}", task2.error());
    assert_eq!(task2.answer(), Some("CLI-RESUMED[2]: again"));
    assert_eq!(
        service
            .session(&sub.session_id)
            .unwrap()
            .thread_id
            .as_deref(),
        Some(native.as_str())
    );

    // error_event 即使退出码映射为 agent_error 也优先，且错误码被归一化。
    let sub3 = service
        .run(run_request("foo-cli", &workspace, "ERROR trigger"))
        .unwrap();
    let task3 = wait_terminal(&service, &sub3.task_id).await;
    assert_eq!(task3.state(), TaskState::Failed);
    assert_eq!(
        task3.error().unwrap().code,
        agentgate_lib::agent_gateway::ErrorCode::RateLimited
    );

    // 非零退出码映射。
    let sub4 = service
        .run(run_request("foo-cli", &workspace, "EXIT7 trigger"))
        .unwrap();
    let task4 = wait_terminal(&service, &sub4.task_id).await;
    assert_eq!(task4.state(), TaskState::Failed);
    assert_eq!(
        task4.error().unwrap().code,
        agentgate_lib::agent_gateway::ErrorCode::Adapter
    );

    // 原生 Session 丢失 → session_not_found，绝不新建替代 Session。
    let mut saved: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state).unwrap()).unwrap();
    saved["sessions"].as_object_mut().unwrap().remove(&native);
    std::fs::write(&state, serde_json::to_string(&saved).unwrap()).unwrap();
    let sessions_before = service.sessions().len();
    let err = service
        .continue_session(agentgate_lib::agent_gateway::ContinueRequest {
            session_id: sub.session_id.clone(),
            prompt: "lost".into(),
            ..Default::default()
        })
        .unwrap();
    let task5 = wait_terminal(&service, &err.task_id).await;
    assert_eq!(task5.state(), TaskState::Failed);
    assert_eq!(
        task5.error().unwrap().code,
        agentgate_lib::agent_gateway::ErrorCode::SessionNotFound
    );
    assert_eq!(
        service.sessions().len(),
        sessions_before,
        "no replacement session created"
    );

    // text 输出
    let plain = service
        .run(run_request("foo-plain", &workspace, "plain text 中文"))
        .unwrap();
    let task_plain = wait_terminal(&service, &plain.task_id).await;
    assert_eq!(
        task_plain.state(),
        TaskState::Completed,
        "{:?}",
        task_plain.error()
    );
    assert_eq!(task_plain.answer(), Some("TEXT:plain text 中文"));

    // arg 输入：prompt 经 `--` 传递，绝不进入前缀选项位置。
    let arg = service
        .run(run_request("foo-arg", &workspace, "arg prompt 中文"))
        .unwrap();
    let task_arg = wait_terminal(&service, &arg.task_id).await;
    assert_eq!(
        task_arg.state(),
        TaskState::Completed,
        "{:?}",
        task_arg.error()
    );
    assert_eq!(task_arg.answer(), Some("ARG:arg prompt 中文"));
    let argv: Vec<String> =
        serde_json::from_str(&std::fs::read_to_string(&argv_out).unwrap()).unwrap();
    let dash = argv
        .iter()
        .position(|a| a == "--")
        .expect("runner must insert --");
    assert_eq!(argv[dash + 1], "arg prompt 中文");
    assert_eq!(argv.len(), dash + 2, "prompt must be the final argument");

    // arg 模式下以 '-' 开头 prompt 被拒绝（在启动子进程前失败）。
    let rejected = service
        .run(run_request("foo-arg", &workspace, "--dangerous"))
        .unwrap();
    let rejected_task = wait_terminal(&service, &rejected.task_id).await;
    assert_eq!(rejected_task.state(), TaskState::Failed);
    assert_eq!(
        rejected_task.error().unwrap().code,
        agentgate_lib::agent_gateway::ErrorCode::InvalidRequest
    );

    // 非法 JSON 行产生 parse_error 事件但任务不崩溃，仍返回有效结果。
    let bad = service
        .run(run_request("foo-cli", &workspace, "BADJSON hi"))
        .unwrap();
    let task_bad = wait_terminal(&service, &bad.task_id).await;
    assert_eq!(
        task_bad.state(),
        TaskState::Completed,
        "{:?}",
        task_bad.error()
    );
    assert_eq!(
        task_bad.answer(),
        Some("CLI[1]: BADJSON hi"),
        "state={:?} err={:?}",
        task_bad.state(),
        task_bad.error()
    );
    assert!(service
        .status(&bad.task_id)
        .unwrap()
        .events
        .iter()
        .any(|e| e.kind == "parse_error"));

    std::env::remove_var("FAKE_CLI_STATE");
    std::env::remove_var("FAKE_CLI_ARGV");
}

#[tokio::test]
#[serial_test::serial(env)]
async fn cli_resume_identity_truncation_and_env_scrub_fail_closed() {
    init_owner_helper();
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let workspace = dir.path().join("repo");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();
    let state = dir.path().join("cli-state.json");
    std::env::set_var("FAKE_CLI_STATE", &state);
    std::env::set_var("FAKE_CLI_ARGV", dir.path().join("argv.json"));
    std::env::set_var("HOST_SECRET", "host-only-secret-value-12345");
    let script = fixture("fake_cli_agent.py");
    write_manifest(&data_dir, &cli_manifest("foo-cli", &script, "jsonl"));
    let (service, registry) = build_service(&data_dir).await;
    registry.set_enabled("foo-cli", true).unwrap();
    registry.refresh_discovery().await.unwrap();

    let first = service
        .run(run_request("foo-cli", &workspace, "hello"))
        .unwrap();
    let first_task = wait_terminal(&service, &first.task_id).await;
    assert_eq!(first_task.state(), TaskState::Completed);
    let native = service
        .session(&first.session_id)
        .unwrap()
        .thread_id
        .clone()
        .unwrap();

    // 续跑输出不同 session id：必须失败且不改写映射。
    let mismatch = service
        .continue_session(agentgate_lib::agent_gateway::ContinueRequest {
            session_id: first.session_id.clone(),
            prompt: "RESUME_NEW".into(),
            ..Default::default()
        })
        .unwrap();
    let mismatch_task = wait_terminal(&service, &mismatch.task_id).await;
    assert_eq!(mismatch_task.state(), TaskState::Failed);
    assert_eq!(
        mismatch_task.error().unwrap().code,
        agentgate_lib::agent_gateway::ErrorCode::SessionMismatch
    );
    assert_eq!(
        service
            .session(&first.session_id)
            .unwrap()
            .thread_id
            .as_deref(),
        Some(native.as_str())
    );

    // 输出超限：失败而不是静默截断成功。
    let huge = service
        .run(run_request("foo-cli", &workspace, "HUGE output"))
        .unwrap();
    let huge_task = wait_terminal(&service, &huge.task_id).await;
    assert_eq!(huge_task.state(), TaskState::Failed);
    assert_eq!(
        huge_task.error().unwrap().code,
        agentgate_lib::agent_gateway::ErrorCode::OutputInvalid
    );

    // 子进程只拿到 manifest 允许的环境变量。
    let env_task = service
        .run(run_request("foo-cli", &workspace, "ENVCHECK"))
        .unwrap();
    let env_task = wait_terminal(&service, &env_task.task_id).await;
    assert_eq!(
        env_task.state(),
        TaskState::Completed,
        "{:?}",
        env_task.error()
    );
    let answer = env_task.answer().unwrap().to_string();
    assert!(answer.contains("HOST_SECRET=MISSING"), "{answer}");
    assert!(answer.contains("FAKE_CLI_STATE=SET"), "{answer}");

    std::env::remove_var("HOST_SECRET");
    std::env::remove_var("FAKE_CLI_STATE");
    std::env::remove_var("FAKE_CLI_ARGV");
}

async fn collect_pi_events(
    adapter: &Arc<dyn agentgate_lib::agent_gateway::AgentAdapter>,
) -> Vec<agentgate_lib::agent_gateway::AdapterEvent> {
    let mut events = Vec::new();
    for _ in 0..100 {
        let event = tokio::time::timeout(Duration::from_secs(5), adapter.next_event())
            .await
            .expect("pi event timeout")
            .expect("pi event error");
        let terminal = matches!(
            event,
            agentgate_lib::agent_gateway::AdapterEvent::TurnFinished { .. }
                | agentgate_lib::agent_gateway::AdapterEvent::ProcessExited { .. }
        );
        events.push(event);
        if terminal {
            break;
        }
    }
    events
}

fn pi_answer(events: &[agentgate_lib::agent_gateway::AdapterEvent]) -> Option<String> {
    events.iter().find_map(|event| match event {
        agentgate_lib::agent_gateway::AdapterEvent::TurnFinished {
            final_answer: Some(answer),
            ..
        } => Some(answer.clone()),
        _ => None,
    })
}

#[tokio::test]
#[serial_test::serial(env)]
async fn pi_rpc_adapter_run_resume_cancel_model_verification_and_429() {
    init_owner_helper();
    let dir = tempfile::tempdir().unwrap();
    let workspace = dir.path().join("repo");
    std::fs::create_dir_all(&workspace).unwrap();
    let sessions = dir.path().join("pi-sessions");
    let state = dir.path().join("pi-state.json");
    std::env::set_var("PI_TEST_STATE", &state);
    std::env::remove_var("PI_TEST_IGNORE_MODEL");
    let script = fixture("fake_pi_rpc.py");
    let factory = PiRpcFactory::new_at(
        script,
        AgentDescriptor {
            id: "pi".into(),
            name: "Pi".into(),
            ..Default::default()
        },
    );
    let options = agentgate_lib::agent_gateway::RunOptions {
        agent_id: "pi".into(),
        task_id: "t1".into(),
        cwd: workspace.clone(),
        session_dir: sessions.clone(),
        ..Default::default()
    };
    let adapter = factory.connect_with(&options).await.unwrap();
    let thread = adapter.start_thread(&workspace).await.unwrap();
    assert!(thread.starts_with("pi-"), "{thread}");
    adapter.start_turn(&thread, "hello pi").await.unwrap();
    let events = collect_pi_events(&adapter).await;
    assert_eq!(pi_answer(&events).as_deref(), Some("PI[1]: hello pi"));
    let identity = adapter.reported_identity().await.unwrap();
    assert_eq!(identity.model.as_deref(), Some("fake-model"));
    assert_eq!(identity.provider.as_deref(), Some("fake-provider"));
    let cleanup = adapter.shutdown().await;
    assert!(cleanup.is_ok());

    // 续跑同一原生会话：必须真实加载（messageCount > 0）。
    let resume_options = agentgate_lib::agent_gateway::RunOptions {
        agent_id: "pi".into(),
        task_id: "t2".into(),
        thread_id: Some(thread.clone()),
        cwd: workspace.clone(),
        session_dir: sessions.clone(),
        ..Default::default()
    };
    let resumed = factory.connect_with(&resume_options).await.unwrap();
    resumed.resume_thread(&thread, &workspace).await.unwrap();
    resumed.start_turn(&thread, "second pi").await.unwrap();
    let events2 = collect_pi_events(&resumed).await;
    assert_eq!(pi_answer(&events2).as_deref(), Some("PI[2]: second pi"));
    assert_eq!(
        resumed.native_session_id().await.as_deref(),
        Some(thread.as_str())
    );
    resumed.shutdown().await.unwrap();

    // 续跑未知 session（Pi 悄悄新建空会话）→ session_not_found。
    let missing_options = agentgate_lib::agent_gateway::RunOptions {
        agent_id: "pi".into(),
        task_id: "t3".into(),
        thread_id: Some("pi-does-not-exist".into()),
        cwd: workspace.clone(),
        session_dir: sessions.clone(),
        ..Default::default()
    };
    let err = factory.connect_with(&missing_options).await.err().unwrap();
    assert_eq!(
        err.code,
        agentgate_lib::agent_gateway::ErrorCode::SessionNotFound
    );

    // 显式模型/Provider/Thinking 生效并被验证。
    let explicit_options = agentgate_lib::agent_gateway::RunOptions {
        agent_id: "pi".into(),
        task_id: "t4".into(),
        cwd: workspace.clone(),
        model: Some("deepseek-flash".into()),
        provider: Some("deepseek".into()),
        reasoning_effort: Some("medium".into()),
        session_dir: sessions.clone(),
        ..Default::default()
    };
    let explicit = factory.connect_with(&explicit_options).await.unwrap();
    let identity = explicit.reported_identity().await.unwrap();
    assert_eq!(identity.model.as_deref(), Some("deepseek-flash"));
    assert_eq!(identity.provider.as_deref(), Some("deepseek"));
    assert_eq!(identity.reasoning_effort.as_deref(), Some("medium"));
    explicit.shutdown().await.unwrap();

    // 请求的模型未生效（静默忽略）→ model_unavailable，不静默替换。
    std::env::set_var("PI_TEST_IGNORE_MODEL", "1");
    let mismatch_options = agentgate_lib::agent_gateway::RunOptions {
        agent_id: "pi".into(),
        task_id: "t5".into(),
        cwd: workspace.clone(),
        model: Some("requested-model".into()),
        session_dir: sessions.clone(),
        ..Default::default()
    };
    let err = factory.connect_with(&mismatch_options).await.err().unwrap();
    assert_eq!(
        err.code,
        agentgate_lib::agent_gateway::ErrorCode::ModelUnavailable
    );
    std::env::remove_var("PI_TEST_IGNORE_MODEL");

    // 429 分类
    let error_adapter = factory.connect_with(&options).await.unwrap();
    let t = error_adapter.start_thread(&workspace).await.unwrap();
    error_adapter.start_turn(&t, "ERROR please").await.unwrap();
    let error_events = collect_pi_events(&error_adapter).await;
    let code = error_events.iter().find_map(|e| match e {
        agentgate_lib::agent_gateway::AdapterEvent::TurnFinished {
            error: Some(err), ..
        } => Some(err.code.clone()),
        _ => None,
    });
    assert_eq!(
        code,
        Some(agentgate_lib::agent_gateway::ErrorCode::RateLimited)
    );
    error_adapter.shutdown().await.unwrap();

    // 取消：abort → agent_settled aborted → Interrupted
    let cancel_adapter = factory.connect_with(&options).await.unwrap();
    let ct = cancel_adapter.start_thread(&workspace).await.unwrap();
    let turn = cancel_adapter
        .start_turn(&ct, "SLOW do work")
        .await
        .unwrap();
    tokio::time::sleep(Duration::from_millis(100)).await;
    cancel_adapter.interrupt(&ct, &turn).await.unwrap();
    let cancel_events = collect_pi_events(&cancel_adapter).await;
    assert!(cancel_events.iter().any(|e| matches!(
        e,
        agentgate_lib::agent_gateway::AdapterEvent::TurnFinished {
            outcome: agentgate_lib::agent_gateway::TurnOutcome::Interrupted,
            ..
        }
    )));
    cancel_adapter.shutdown().await.unwrap();

    std::env::remove_var("PI_TEST_STATE");
}

#[tokio::test]
async fn registry_zero_code_manifest_lifecycle_and_malformed_isolation() {
    init_owner_helper();
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    std::fs::create_dir_all(data_dir.join("agents")).unwrap();
    std::fs::write(
        data_dir.join("agents/broken.toml"),
        "schema = 1\nid=[broken",
    )
    .unwrap();
    let script = fixture("fake_cli_agent.py");
    let manifest = cli_manifest("late-agent", &script, "jsonl");
    let pool = init_database(&data_dir.to_path_buf()).unwrap();
    let store = agentgate_lib::agent_gateway::SqliteStore::new(pool);
    let registry = RegistryRuntime::new(data_dir.clone(), store).unwrap();
    registry.reload_definitions().unwrap();
    let errors = registry.errors();
    assert!(errors
        .iter()
        .any(|e| e.code == "manifest_invalid" && e.file.as_deref() == Some("broken.toml")));
    // 健康内置 Catalog 不受影响。
    assert!(registry.list().iter().any(|d| d.id == "codex"));

    let validation = registry.validate_manifest(&manifest).unwrap();
    assert_eq!(validation.id, "late-agent");
    assert!(validation.supports_resume && validation.read_only);
    let imported = registry.import_manifest_bytes(&manifest).unwrap();
    assert!(imported.needs_trust);
    assert!(registry.list().iter().any(|d| d.id == "late-agent"));
    let enabled = registry.set_enabled("late-agent", true).unwrap();
    assert!(enabled.trusted && enabled.enabled);

    // 修改 Manifest 内容 → 哈希变化 → 信任失效。
    let modified = manifest.replace("Fixture CLI late-agent", "Fixture CLI late-agent v2");
    let updated = registry.import_manifest_bytes(&modified).unwrap();
    assert!(updated.updated && updated.needs_trust);
    let descriptor = registry
        .list()
        .into_iter()
        .find(|d| d.id == "late-agent")
        .unwrap();
    assert!(!descriptor.trusted && !descriptor.enabled);

    // 删除 user manifest
    registry.set_enabled("late-agent", true).unwrap();
    registry.remove_user_manifest("late-agent").unwrap();
    assert!(registry.list().iter().all(|d| d.id != "late-agent"));

    // 无效 Manifest 错误包含字段定位。
    let err = registry
        .validate_manifest("schema = 1\nid=\"bad\"\nname=\"B\"\nprotocol=\"cli\"\ncommand=\"x\"\n")
        .unwrap_err();
    assert_eq!(
        err.code,
        agentgate_lib::agent_gateway::ErrorCode::ManifestInvalid
    );
    assert!(err.message.contains("run"), "{}", err.message);
}

#[tokio::test]
#[serial_test::serial(env)]
async fn ipc_wait_events_idempotency_and_concurrency() {
    init_owner_helper();
    let dir = tempfile::tempdir().unwrap();
    let data_dir = dir.path().join("data");
    let workspace = dir.path().join("repo");
    std::fs::create_dir_all(&data_dir).unwrap();
    std::fs::create_dir_all(&workspace).unwrap();
    let state = dir.path().join("cli-state.json");
    std::env::set_var("FAKE_CLI_STATE", &state);
    let script = fixture("fake_cli_agent.py");
    write_manifest(&data_dir, &cli_manifest("foo-ipc", &script, "jsonl"));
    let (service, registry) = build_service(&data_dir).await;
    registry.set_enabled("foo-ipc", true).unwrap();
    registry.refresh_discovery().await.unwrap();

    // 启动 IPC host（隔离 socket/token/db 路径）。
    let paths = ipc::ServicePaths::new(&data_dir);
    let ownership = ipc::ServiceOwnership::acquire(&paths).unwrap();
    let host = tokio::spawn(ipc::serve_owned(
        service.clone(),
        ipc::ServiceHostConfig {
            paths: paths.clone(),
            idle_timeout: None,
        },
        ownership,
    ));
    let mut client = loop {
        if let Ok(client) = ipc::IpcClient::connect(&paths).await {
            break client;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    };
    let hello = client
        .call("hello", json!({"token": paths.read_token().unwrap()}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(hello["service"], "muxlayer-agent-service");
    assert!(hello["agents"]
        .as_array()
        .unwrap()
        .iter()
        .any(|a| a["id"] == "foo-ipc"));

    // 提交一个 SLOW 任务（后台运行）。
    let submission = client
        .call(
            "agent_run",
            json!({
                "agent": "foo-ipc",
                "cwd": workspace,
                "prompt": "SLOW ipc task",
                "permission": "read_only",
                "request_id": "req-slow-1"
            }),
        )
        .await
        .unwrap()
        .unwrap();
    let task_id = submission["task_id"].as_str().unwrap().to_string();
    assert!(!submission["run_id"].as_str().unwrap_or_default().is_empty());

    // 幂等：相同 request_id 返回同一 task；不同内容 → idempotency_conflict。
    let again = client
        .call(
            "agent_run",
            json!({
                "agent": "foo-ipc",
                "cwd": workspace,
                "prompt": "SLOW ipc task",
                "permission": "read_only",
                "request_id": "req-slow-1"
            }),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(again["task_id"], json!(task_id));
    let conflict = client
        .call(
            "agent_run",
            json!({
                "agent": "foo-ipc",
                "cwd": workspace,
                "prompt": "different",
                "permission": "read_only",
                "request_id": "req-slow-1"
            }),
        )
        .await
        .unwrap()
        .unwrap_err();
    assert_eq!(
        conflict.code,
        agentgate_lib::agent_gateway::ErrorCode::IdempotencyConflict
    );

    // 等任务真正进入 running。
    for _ in 0..200 {
        let status = client
            .call("agent_status", json!({"task_id": task_id}))
            .await
            .unwrap()
            .unwrap();
        if status["state"] == json!("running") && !status["turn_id"].is_null() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }

    // 同一连接并发：agent_wait 等待期间 agent_status 立即返回（不阻塞）。
    use tokio::io::AsyncWriteExt;
    let token = paths.read_token().unwrap();
    let raw = tokio::net::UnixStream::connect(&paths.socket)
        .await
        .unwrap();
    let (read_half, mut write_half) = tokio::io::split(raw);
    let mut lines = tokio::io::BufReader::new(read_half);
    write_half
        .write_all(
            format!(
                "{}\n",
                json!({"id": "1", "method": "hello", "params": {"token": token}})
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let hello_raw = tokio::time::timeout(Duration::from_secs(3), read_raw_line(&mut lines))
        .await
        .unwrap();
    assert_eq!(hello_raw["id"], json!("1"));
    write_half
        .write_all(
            format!(
                "{}\n{}\n",
                json!({"id": "2", "method": "agent_wait", "params": {"task_id": task_id, "wait_secs": 3}}),
                json!({"id": "3", "method": "agent_status", "params": {"task_id": task_id}})
            )
            .as_bytes(),
        )
        .await
        .unwrap();
    let first = tokio::time::timeout(Duration::from_secs(1), read_raw_line(&mut lines))
        .await
        .expect("status must not be blocked by an in-flight wait on the same connection");
    assert_eq!(
        first["id"],
        json!("3"),
        "status response should arrive first: {first}"
    );
    let waited = tokio::time::timeout(Duration::from_secs(6), read_raw_line(&mut lines))
        .await
        .unwrap();
    assert_eq!(waited["id"], json!("2"));
    assert_eq!(waited["result"]["terminal"], json!(false), "{waited}");
    assert_eq!(waited["result"]["wait_timed_out"], json!(true), "{waited}");

    // 等待超时不取消任务；随后 cancel 真正终止。
    let still_running = client
        .call("agent_status", json!({"task_id": task_id}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(still_running["state"], json!("running"));
    let cancelled = client
        .call("agent_cancel", json!({"task_id": task_id}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(cancelled["cancel_requested"], json!(true));
    for _ in 0..200 {
        let wait = client
            .call("agent_wait", json!({"task_id": task_id, "wait_secs": 5}))
            .await
            .unwrap()
            .unwrap();
        if wait["terminal"] == json!(true) {
            break;
        }
    }
    let final_state = client
        .call("agent_status", json!({"task_id": task_id}))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(final_state["state"], json!("cancelled"));

    // events：游标增量 + 终态后重放。
    let page1 = client
        .call(
            "agent_events",
            json!({"task_id": task_id, "after_seq": 0, "limit": 2}),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(page1["events"].as_array().unwrap().len(), 2);
    let mut cursor = page1["next_seq"].as_u64().unwrap();
    let mut kinds: Vec<String> = page1["events"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| e["kind"].as_str().unwrap().to_string())
        .collect();
    loop {
        let page = client
            .call(
                "agent_events",
                json!({"task_id": task_id, "after_seq": cursor, "limit": 100}),
            )
            .await
            .unwrap()
            .unwrap();
        let events = page["events"].as_array().unwrap();
        if events.is_empty() {
            assert_eq!(page["terminal"], json!(true));
            break;
        }
        for event in events {
            kinds.push(event["kind"].as_str().unwrap().to_string());
        }
        cursor = page["next_seq"].as_u64().unwrap();
        if page["terminal"] == json!(true) && page["has_more"] != json!(true) {
            break;
        }
    }
    assert!(kinds.contains(&"task.cancelled".to_string()), "{kinds:?}");
    // 重放幂等：相同 after_seq 得到相同事件。
    let replay = client
        .call(
            "agent_events",
            json!({"task_id": task_id, "after_seq": 0, "limit": 2}),
        )
        .await
        .unwrap()
        .unwrap();
    assert_eq!(replay["events"], page1["events"]);

    client
        .call("service_shutdown", json!({}))
        .await
        .unwrap()
        .unwrap();
    let _ = tokio::time::timeout(Duration::from_secs(5), host).await;
    std::env::remove_var("FAKE_CLI_STATE");
}

async fn read_raw_line<R: tokio::io::AsyncBufRead + Unpin>(lines: &mut R) -> serde_json::Value {
    use tokio::io::AsyncBufReadExt;
    let mut line = String::new();
    lines.read_line(&mut line).await.unwrap();
    serde_json::from_str::<serde_json::Value>(&line).unwrap()
}
