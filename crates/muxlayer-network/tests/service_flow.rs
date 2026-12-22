//! End-to-end service tests with real local servers as independent oracles.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meshvia_desktop::{
    AutoProxySetting, NetworkSetup, ProxySetting, SystemProxyManager, SystemProxySnapshot,
    SystemProxyState,
};
use meshvia_types::MeshError;
use muxlayer_network::config::{
    AppPolicy, AppPolicyMode, DnsConfig, DnsLeakPolicy, DnsRoute, DnsServer, DnsServerProtocol,
    Profile, ProxyNode, ProxyProtocol, QuotaPeriod, Rule, RuleKind, RuntimeConfig, Target,
};
use muxlayer_network::processes::TerminateRequest;
use muxlayer_network::secret::{MemorySecretStore, SecretStore};
use muxlayer_network::service::NetworkService;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio_util::sync::CancellationToken;

// ── helpers ─────────────────────────────────────────────────────

fn temp_dir(tag: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(1);
    let dir = std::env::temp_dir().join(format!(
        "muxlayer-service-{tag}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn clean_snapshot() -> SystemProxySnapshot {
    SystemProxySnapshot {
        service: "Test LAN".to_owned(),
        web: ProxySetting::default(),
        secure_web: ProxySetting::default(),
        socks: ProxySetting::default(),
        auto_proxy: AutoProxySetting::default(),
        auto_discovery: false,
        bypass: vec!["127.0.0.1".to_owned()],
    }
}

fn proxy_output(setting: &ProxySetting) -> String {
    format!(
        "Enabled: {}\nServer: {}\nPort: {}\nAuthenticated Proxy Enabled: {}\n",
        if setting.enabled { "Yes" } else { "No" },
        setting.host,
        setting.port,
        if setting.authenticated { "1" } else { "0" }
    )
}

fn setting(enabled: bool, host: &str, port: u16) -> ProxySetting {
    ProxySetting {
        enabled,
        host: host.to_owned(),
        port,
        authenticated: false,
    }
}

struct FakeSetup {
    service: String,
    settings: Mutex<SystemProxySnapshot>,
    calls: AtomicUsize,
}

impl FakeSetup {
    fn new(snapshot: SystemProxySnapshot) -> Arc<Self> {
        Arc::new(Self {
            service: snapshot.service.clone(),
            settings: Mutex::new(snapshot),
            calls: AtomicUsize::new(0),
        })
    }

    fn snapshot(&self) -> SystemProxySnapshot {
        self.settings.lock().unwrap().clone()
    }
}

impl NetworkSetup for FakeSetup {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, MeshError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        if program == "route" {
            return Ok("interface: en5\n".to_owned());
        }
        match args {
            ["-listnetworkserviceorder"] => Ok(format!(
                "(1) {}\n(Hardware Port: Test, Device: en5)\n",
                self.service
            )),
            ["-getwebproxy", _] => Ok(proxy_output(&self.snapshot().web)),
            ["-getsecurewebproxy", _] => Ok(proxy_output(&self.snapshot().secure_web)),
            ["-getsocksfirewallproxy", _] => Ok(proxy_output(&self.snapshot().socks)),
            ["-getautoproxyurl", _] => {
                let snapshot = self.snapshot();
                Ok(format!(
                    "URL: {}\nEnabled: {}\n",
                    snapshot.auto_proxy.url,
                    if snapshot.auto_proxy.enabled {
                        "Yes"
                    } else {
                        "No"
                    }
                ))
            }
            ["-getproxyautodiscovery", _] => Ok(format!(
                "Auto Proxy Discovery: {}\n",
                if self.snapshot().auto_discovery {
                    "On"
                } else {
                    "Off"
                }
            )),
            ["-getproxybypassdomains", _] => {
                let snapshot = self.snapshot();
                Ok(if snapshot.bypass.is_empty() {
                    "There aren't any bypass domains set on this network service.\n".to_owned()
                } else {
                    format!("{}\n", snapshot.bypass.join("\n"))
                })
            }
            [command, _, host, port] if command.starts_with("-set") => {
                let port = port.parse::<u16>().unwrap_or(0);
                let mut snapshot = self.settings.lock().unwrap();
                match *command {
                    "-setwebproxy" => snapshot.web = setting(false, host, port),
                    "-setsecurewebproxy" => snapshot.secure_web = setting(false, host, port),
                    "-setsocksfirewallproxy" => snapshot.socks = setting(false, host, port),
                    _ => {}
                }
                Ok(String::new())
            }
            [command, _, "on" | "off"] if command.starts_with("-set") => {
                let enabled = args[2] == "on";
                let mut snapshot = self.settings.lock().unwrap();
                match *command {
                    "-setwebproxystate" => snapshot.web.enabled = enabled,
                    "-setsecurewebproxystate" => snapshot.secure_web.enabled = enabled,
                    "-setsocksfirewallproxystate" => snapshot.socks.enabled = enabled,
                    "-setautoproxystate" => snapshot.auto_proxy.enabled = enabled,
                    "-setproxyautodiscovery" => snapshot.auto_discovery = enabled,
                    _ => {}
                }
                Ok(String::new())
            }
            ["-setautoproxyurl", _, url] => {
                self.settings.lock().unwrap().auto_proxy.url = (*url).to_owned();
                Ok(String::new())
            }
            _ => Ok(String::new()),
        }
    }
}

fn open_service(
    dir: &PathBuf,
    secrets: Arc<MemorySecretStore>,
    fake: Arc<FakeSetup>,
) -> Arc<NetworkService> {
    let manager = SystemProxyManager::with_runner(dir, fake);
    NetworkService::open_with(dir, secrets, manager).unwrap()
}

struct TestServer {
    addr: SocketAddr,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

async fn spawn_echo() -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break };
                    tokio::spawn(async move {
                        let mut buffer = [0u8; 16 * 1024];
                        while let Ok(read) = stream.read(&mut buffer).await {
                            if read == 0 { break; }
                            if stream.write_all(&buffer[..read]).await.is_err() { break; }
                        }
                    });
                }
            }
        }
    });
    TestServer { addr, cancel, task }
}

/// Minimal HTTP origin responding 200 with a fixed body.
async fn spawn_http_origin(body: &'static str) -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break };
                    tokio::spawn(async move {
                        let mut buffer = [0u8; 4096];
                        let _ = stream.read(&mut buffer).await;
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(response.as_bytes()).await;
                    });
                }
            }
        }
    });
    TestServer { addr, cancel, task }
}

struct CountingProxy {
    addr: SocketAddr,
    hits: Arc<AtomicUsize>,
    hosts: Arc<Mutex<Vec<String>>>,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for CountingProxy {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

async fn spawn_http_proxy_with_mapping(map_host: bool) -> CountingProxy {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hosts = Arc::new(Mutex::new(Vec::new()));
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let hits_task = hits.clone();
    let hosts_task = hosts.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break };
                    let hits = hits_task.clone();
                    let hosts = hosts_task.clone();
                    tokio::spawn(async move {
                        let mut head = Vec::new();
                        let mut byte = [0u8; 1];
                        while !head.ends_with(b"\r\n\r\n") && head.len() < 16 * 1024 {
                            if stream.read_exact(&mut byte).await.is_err() { return; }
                            head.push(byte[0]);
                        }
                        let text = String::from_utf8_lossy(&head);
                        let first = text.lines().next().unwrap_or("");
                        let Some(authority) = first.split_whitespace().nth(1) else { return };
                        hits.fetch_add(1, Ordering::SeqCst);
                        hosts.lock().unwrap().push(authority.to_owned());
                        let connect_target = if map_host {
                            match authority.rsplit_once(':') {
                                Some((_host, port)) => format!("127.0.0.1:{port}"),
                                None => authority.to_owned(),
                            }
                        } else {
                            authority.to_owned()
                        };
                        let Ok(mut upstream) = TcpStream::connect(&connect_target).await else {
                            let _ = stream.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
                            return;
                        };
                        if stream.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await.is_err() {
                            return;
                        }
                        let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
                    });
                }
            }
        }
    });
    CountingProxy {
        addr,
        hits,
        hosts,
        cancel,
        task,
    }
}

async fn echo_via(
    ingress: SocketAddr,
    host: &str,
    port: u16,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    let mut stream = TcpStream::connect(ingress)
        .await
        .map_err(|e| e.to_string())?;
    let authority = format!("{host}:{port}");
    stream
        .write_all(format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n").as_bytes())
        .await
        .map_err(|e| e.to_string())?;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && head.len() < 4096 {
        match stream.read_exact(&mut byte).await {
            Ok(_) => head.push(byte[0]),
            Err(_) => return Err("connection closed before response".to_owned()),
        }
    }
    let head_text = String::from_utf8_lossy(&head).into_owned();
    if !head_text.starts_with("HTTP/1.1 200") {
        return Err(head_text.lines().next().unwrap_or("non-200").to_owned());
    }
    stream.write_all(payload).await.map_err(|e| e.to_string())?;
    let mut echoed = vec![0u8; payload.len()];
    stream
        .read_exact(&mut echoed)
        .await
        .map_err(|e| e.to_string())?;
    Ok(echoed)
}

fn http_node(id: &str, label: &str, addr: SocketAddr) -> ProxyNode {
    ProxyNode {
        id: id.to_owned(),
        label: label.to_owned(),
        protocol: ProxyProtocol::HttpConnect,
        host: addr.ip().to_string(),
        port: addr.port(),
        method: None,
        secret_ref: None,
        tls_sni: None,
        tls_insecure: false,
        credential_fingerprint: None,
        enabled: true,
        favorite: false,
        tags: Vec::new(),
        subscription_id: None,
        source: "manual".to_owned(),
        created_at_ms: 0,
        updated_at_ms: 0,
    }
}

fn app_policy(id: &str, label: &str, mode: AppPolicyMode, target: Option<Target>) -> AppPolicy {
    AppPolicy {
        id: id.to_owned(),
        identity_key: format!("bundle:com.example.{id}"),
        label: label.to_owned(),
        mode,
        target,
        rules: Vec::new(),
        route_after_rules: None,
        upload_limit_kbps: None,
        download_limit_kbps: None,
        max_connections: None,
        quota_bytes: None,
        quota_period: None,
        enabled: true,
        created_at_ms: 0,
        updated_at_ms: 0,
    }
}

fn rule(id: &str, kind: RuleKind, value: &str, target: Target) -> Rule {
    Rule {
        id: id.to_owned(),
        kind,
        value: value.to_owned(),
        target,
        enabled: true,
    }
}

// ── tests ───────────────────────────────────────────────────────

#[tokio::test]
async fn service_connects_routes_per_app_and_controls_a_real_curl_process() {
    let dir = temp_dir("flow");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets.clone(), fake.clone());
    let echo = spawn_echo().await;
    let origin = spawn_http_origin("hello-from-origin").await;
    let proxy_a = spawn_http_proxy_with_mapping(false).await;
    let proxy_b = spawn_http_proxy_with_mapping(false).await;

    let profile = Profile {
        nodes: vec![
            http_node("node_a", "出口 A", proxy_a.addr),
            http_node("node_b", "出口 B", proxy_b.addr),
        ],
        rules: vec![rule(
            "rule_port",
            RuleKind::Port,
            &echo.addr.port().to_string(),
            Target::Outbound {
                id: "node_a".to_owned(),
            },
        )],
        app_policies: vec![
            app_policy(
                "app_a",
                "应用 A",
                AppPolicyMode::Fixed,
                Some(Target::Outbound {
                    id: "node_a".to_owned(),
                }),
            ),
            app_policy(
                "app_b",
                "应用 B",
                AppPolicyMode::Fixed,
                Some(Target::Outbound {
                    id: "node_b".to_owned(),
                }),
            ),
            app_policy("app_c", "应用 C", AppPolicyMode::Direct, None),
            app_policy("app_d", "应用 D", AppPolicyMode::Block, None),
            app_policy(
                "app_curl",
                "Curl 应用",
                AppPolicyMode::Fixed,
                Some(Target::Outbound {
                    id: "node_a".to_owned(),
                }),
            ),
        ],
        ..Profile::default()
    };
    let saved = service.save_profile(profile).await.unwrap();
    assert_eq!(saved.profiles.len(), 1);
    let overview = service.overview().await.unwrap();
    assert_eq!(
        overview.gateway.state,
        meshvia_gateway::runtime::GatewayState::Disabled
    );

    let outcome = service.set_connected(true, false).await.unwrap();
    assert_eq!(
        outcome.status.state,
        meshvia_gateway::runtime::GatewayState::Running
    );
    assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    let listen = outcome.status.listen.unwrap();

    // Main mixed ingress uses the global rule (port → outbound A).
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"main")
            .await
            .unwrap(),
        b"main"
    );
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 1);
    assert_eq!(proxy_b.hits.load(Ordering::SeqCst), 0);

    // Application-scoped ingresses
    let apps = service.apps_view().await.unwrap();
    let listen_of = |id: &str| -> SocketAddr {
        apps.policies
            .iter()
            .find(|policy| policy.id == id)
            .and_then(|policy| policy.listen.clone())
            .and_then(|value| value.parse::<SocketAddr>().ok())
            .unwrap_or_else(|| panic!("missing listen for {id}"))
    };
    assert_eq!(
        echo_via(listen_of("app_a"), "127.0.0.1", echo.addr.port(), b"a")
            .await
            .unwrap(),
        b"a"
    );
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 2);
    assert_eq!(
        echo_via(listen_of("app_b"), "127.0.0.1", echo.addr.port(), b"b")
            .await
            .unwrap(),
        b"b"
    );
    assert_eq!(proxy_b.hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        echo_via(listen_of("app_c"), "127.0.0.1", echo.addr.port(), b"c")
            .await
            .unwrap(),
        b"c"
    );
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 2);
    assert_eq!(proxy_b.hits.load(Ordering::SeqCst), 1);
    let blocked = echo_via(listen_of("app_d"), "127.0.0.1", echo.addr.port(), b"d")
        .await
        .unwrap_err();
    assert!(blocked.contains("403"), "{blocked}");

    // Real curl process through the dedicated ingress using only env vars
    // (TUN off, system proxy off, main system proxy untouched).
    let curl_policy = apps
        .policies
        .iter()
        .find(|policy| policy.id == "app_curl")
        .unwrap();
    let launch_env = curl_policy
        .launch_env
        .clone()
        .expect("launch env available");
    assert!(launch_env.contains("HTTP_PROXY=http://127.0.0.1:"));
    let curl_listen = listen_of("app_curl");
    let before_hits = proxy_a.hits.load(Ordering::SeqCst);
    let curl_bin = std::path::Path::new("/usr/bin/curl");
    assert!(
        curl_bin.exists(),
        "/usr/bin/curl must exist for the real app test"
    );
    let output = tokio::process::Command::new(curl_bin)
        .args([
            "-sS",
            "--max-time",
            "8",
            &format!("http://127.0.0.1:{}/probe", origin.addr.port()),
        ])
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("HTTP_PROXY", format!("http://{}", curl_listen))
        .env("http_proxy", format!("http://{}", curl_listen))
        .env("NO_PROXY", "")
        .env("no_proxy", "")
        .output()
        .await
        .expect("spawn curl");
    assert!(
        output.status.success(),
        "curl failed: stderr={}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&output.stdout), "hello-from-origin");
    assert_eq!(
        proxy_a.hits.load(Ordering::SeqCst),
        before_hits + 1,
        "curl traffic must go through the app's fixed outbound A"
    );

    // Unified connections view contains gateway-controlled rows with app tags
    // and system-observed rows from the real machine observation.
    let connections = service.connections_view().await;
    assert!(connections
        .gateway
        .connections
        .iter()
        .any(|conn| conn.app_policy_id.as_deref() == Some("app_a")
            && conn.app_policy_label.as_deref() == Some("应用 A")));
    assert!(connections
        .gateway
        .connections
        .iter()
        .any(|conn| conn.app_policy_id.as_deref() == Some("app_curl")));
    assert!(connections.system.coverage.process_count > 0);
    assert!(!connections.system.coverage.limitations.is_empty());

    // Apps view exposes the latest real connection per policy so the UI can
    // verify the exit against the current policy saved time instead of
    // presenting the planned target as an observed fact.
    let live_apps = service.apps_view().await.unwrap();
    let policy_a = live_apps
        .policies
        .iter()
        .find(|policy| policy.id == "app_a")
        .unwrap();
    let evidence_a = policy_a
        .last_connection
        .as_ref()
        .expect("app_a must carry its real connection evidence");
    assert_eq!(evidence_a.outbound_label.as_deref(), Some("出口 A"));
    assert_eq!(evidence_a.target_host, "127.0.0.1");
    assert_eq!(evidence_a.target_port, echo.addr.port());
    assert!(
        matches!(
            evidence_a.status.as_str(),
            "active" | "closed" | "connecting"
        ),
        "unexpected status {}",
        evidence_a.status
    );
    assert!(evidence_a.started_at_ms >= policy_a.updated_at_ms);
    assert!(policy_a.updated_at_ms > 0);
    let success_a = policy_a
        .last_success
        .as_ref()
        .expect("app_a must keep its latest successful connection separately");
    assert_eq!(success_a.outbound_label.as_deref(), Some("出口 A"));
    assert!(matches!(success_a.status.as_str(), "active" | "closed"));

    // Direct policy also gets evidence of its own real connection.
    let policy_c = live_apps
        .policies
        .iter()
        .find(|policy| policy.id == "app_c")
        .unwrap();
    let evidence_c = policy_c.last_connection.as_ref().unwrap();
    assert_eq!(evidence_c.outbound_kind.as_deref(), Some("direct"));
    // Blocked policy records the rejection attempt.
    let policy_d = live_apps
        .policies
        .iter()
        .find(|policy| policy.id == "app_d")
        .unwrap();
    let evidence_d = policy_d.last_connection.as_ref().unwrap();
    assert_eq!(evidence_d.status, "rejected");

    // System proxy was never enabled in this test (profile intent false).
    assert!(!fake.snapshot().web.enabled);

    let outcome = service.set_connected(false, false).await.unwrap();
    assert_eq!(
        outcome.status.state,
        meshvia_gateway::runtime::GatewayState::Disabled
    );
    assert!(service.runtime().app_ingress_status().is_empty());
}

#[tokio::test]
async fn service_save_profile_is_transactional_and_rolls_back_runtime() {
    let dir = temp_dir("rollback");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets, fake);
    let echo = spawn_echo().await;
    let proxy_a = spawn_http_proxy_with_mapping(false).await;

    let profile = Profile {
        nodes: vec![http_node("node_a", "出口 A", proxy_a.addr)],
        runtime: RuntimeConfig {
            default_target: Target::Outbound {
                id: "node_a".to_owned(),
            },
            ..RuntimeConfig::default()
        },
        ..Profile::default()
    };
    service.save_profile(profile.clone()).await.unwrap();
    service.set_connected(true, false).await.unwrap();
    let before = service.proxy_center().await.unwrap();
    let initial_revision = before.revision;
    let initial_running = service.runtime().status().await.listen.unwrap();

    // 1. Validation failure: reference to a missing node is rejected and the
    //    running runtime and saved file are untouched.
    let mut invalid = service.get_active_profile().unwrap();
    invalid.rules.push(rule(
        "bad",
        RuleKind::DomainSuffix,
        "example.com",
        Target::Outbound {
            id: "missing".to_owned(),
        },
    ));
    let error = service.save_profile(invalid).await.unwrap_err();
    assert_eq!(error.code, "network_config_invalid");
    let after = service.proxy_center().await.unwrap();
    assert_eq!(after.revision, initial_revision);
    assert_eq!(
        after.gateway.state,
        meshvia_gateway::runtime::GatewayState::Running
    );
    assert_eq!(after.gateway.listen, Some(initial_running));

    // 2. Runtime apply failure (occupied listen port) rolls back to the old
    //    profile so the gateway keeps serving.
    let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let occupied_port = occupied.local_addr().unwrap().port();
    let mut port_conflict = service.get_active_profile().unwrap();
    port_conflict.inbound.mixed_port = occupied_port;
    port_conflict.name = "冲突配置".to_owned();
    let error = service.save_profile(port_conflict).await.unwrap_err();
    assert!(!error.message.is_empty());
    let after = service.proxy_center().await.unwrap();
    assert_eq!(
        after.revision, initial_revision,
        "failed save must not bump the stored revision"
    );
    assert_eq!(
        after.gateway.state,
        meshvia_gateway::runtime::GatewayState::Running
    );
    let listen = after.gateway.listen.unwrap();
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"still-alive")
            .await
            .unwrap(),
        b"still-alive"
    );
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 1);
    drop(occupied);

    // 3. Successful hot update bumps the revision and switches routing.
    let proxy_b = spawn_http_proxy_with_mapping(false).await;
    let mut updated = service.get_active_profile().unwrap();
    updated
        .nodes
        .push(http_node("node_b", "出口 B", proxy_b.addr));
    updated.runtime.default_target = Target::Outbound {
        id: "node_b".to_owned(),
    };
    let saved = service.save_profile(updated).await.unwrap();
    assert_eq!(saved.profiles[0].revision, initial_revision + 1);
    let listen = service.runtime().status().await.listen.unwrap();
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"switched")
            .await
            .unwrap(),
        b"switched"
    );
    assert_eq!(proxy_b.hits.load(Ordering::SeqCst), 1);
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 1);
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn service_import_and_export_keep_secrets_out_of_profiles_and_views() {
    let dir = temp_dir("import");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets.clone(), fake);
    let yaml = r#"
mixed-port: 7890
mode: rule
allow-lan: true
proxies:
  - name: "香港 01"
    type: ss
    server: hk.example.com
    port: 443
    cipher: aes-256-gcm
    password: "super-secret-password"
  - name: "本地 HTTP"
    type: http
    server: 127.0.0.1
    port: 8080
    username: user
    password: "proxy-pass"
proxy-groups:
  - name: "日常"
    type: select
    proxies:
      - "香港 01"
      - "本地 HTTP"
rules:
  - DOMAIN-SUFFIX,example.org,日常
  - MATCH,日常
"#;
    let preview = service
        .import_clash_preview(yaml, Some("导入测试".to_owned()), None)
        .unwrap();
    assert!(preview.can_confirm, "{:?}", preview.blocking_issues);
    assert_eq!(preview.secret_count, 2);
    let preview_id = preview.preview_id.clone().unwrap();
    let preview_json = serde_json::to_string(&preview).unwrap();
    assert!(!preview_json.contains("super-secret-password"));
    assert!(!preview_json.contains("proxy-pass"));
    assert!(preview
        .report
        .issues
        .iter()
        .any(|issue| issue.code == "allow_lan_ignored"));

    let saved = service.import_clash_confirm(&preview_id).await.unwrap();
    assert_eq!(saved.profiles.len(), 2);
    let active = saved.active().unwrap();
    assert_eq!(active.name, "导入测试");
    assert_eq!(active.nodes.len(), 2);
    assert!(!active.inbound.allow_lan);
    assert!(!active.capture.mitm_enabled);
    // Secrets live in the secret store, referenced but never in the JSON.
    let ss_node = active.nodes.iter().find(|n| n.label == "香港 01").unwrap();
    let reference = ss_node.secret_ref.clone().unwrap();
    assert_eq!(secrets.get(&reference).unwrap(), "super-secret-password");
    let exported = service.export_native_config().unwrap();
    assert!(!exported.json.contains("super-secret-password"));
    assert!(!exported.json.contains("proxy-pass"));
    assert!(exported.json.contains(&reference));
    // Export/import round trip through import_native_config.
    let reimported = service.import_native_config(&exported.json).await.unwrap();
    assert_eq!(reimported.active().unwrap().nodes.len(), 2);

    // A blocking import is refused at preview time.
    let blocked_yaml = "proxies: []\nrules:\n  - GEOIP,US,DIRECT\n  - MATCH,DIRECT\n";
    let blocked = service
        .import_clash_preview(blocked_yaml, None, None)
        .unwrap();
    assert!(!blocked.can_confirm);
    assert!(blocked.preview_id.is_none());
    assert!(blocked
        .blocking_issues
        .iter()
        .any(|issue| issue.code == "geoip_data_missing"));
}

struct SubscriptionServer {
    addr: SocketAddr,
    payload: Arc<Mutex<String>>,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for SubscriptionServer {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

async fn spawn_subscription_server(initial: &str) -> SubscriptionServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let payload = Arc::new(Mutex::new(initial.to_owned()));
    let payload_task = payload.clone();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break };
                    let payload = payload_task.lock().unwrap().clone();
                    tokio::spawn(async move {
                        let mut buffer = [0u8; 4096];
                        let _ = stream.read(&mut buffer).await;
                        let response = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nSubscription-Userinfo: upload=10; download=20; total=1000; expire=2000000000\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                            payload.len(),
                            payload
                        );
                        let _ = stream.write_all(response.as_bytes()).await;
                    });
                }
            }
        }
    });
    SubscriptionServer {
        addr,
        payload,
        cancel,
        task,
    }
}

#[tokio::test]
async fn subscription_preview_confirm_refresh_preserves_bindings_and_usage() {
    let dir = temp_dir("subscription");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets.clone(), fake);
    let payload1 = "proxies:\n  - name: \"旧节点\"\n    type: socks5\n    server: 127.0.0.1\n    port: 18081\nrules:\n  - MATCH,DIRECT\n";
    let server = spawn_subscription_server(payload1).await;
    let url = format!("http://{}/sub?token=topsecret", server.addr);

    let preview = service
        .subscription_preview_new(&url, Some("测试订阅".to_owned()))
        .await
        .unwrap();
    assert!(preview.can_confirm, "{:?}", preview.blocking_issues);
    assert_eq!(preview.summary.added, 1);
    let usage = preview.summary.usage.clone().unwrap();
    assert_eq!(usage.total_bytes, 1000);
    assert_eq!(usage.expire_at, Some(2_000_000_000));
    // Trigger creation of default profile is not needed; the default profile exists.
    let saved = service
        .subscription_confirm(&preview.plan_id)
        .await
        .unwrap();
    let profile = saved.active().unwrap().clone();
    assert_eq!(profile.nodes.len(), 1);
    let node_id = profile.nodes[0].id.clone();
    let subscription_id = profile.subscriptions[0].id.clone();
    // URL token is stored only as a secret, never in the profile.
    let url_ref = profile.subscriptions[0].url_ref.clone();
    assert_eq!(secrets.get(&url_ref).unwrap(), url);
    let profile_json = serde_json::to_string(&profile).unwrap();
    assert!(!profile_json.contains("topsecret"));
    // Mark the node favourite and pin it in an app policy.
    let mut edited = profile.clone();
    edited.nodes[0].favorite = true;
    edited.app_policies.push(app_policy(
        "app_pin",
        "固定应用",
        AppPolicyMode::Fixed,
        Some(Target::Outbound {
            id: node_id.clone(),
        }),
    ));
    service.save_profile(edited).await.unwrap();

    // Refresh removes the pinned node → preview refused, previous config intact.
    *server.payload.lock().unwrap() =
        "proxies:\n  - name: \"新节点\"\n    type: socks5\n    server: 127.0.0.1\n    port: 18082\nrules:\n  - MATCH,DIRECT\n"
            .to_owned();
    let refused = service
        .subscription_preview_refresh(&subscription_id)
        .await
        .unwrap();
    assert!(!refused.can_confirm);
    assert!(refused
        .blocking_issues
        .iter()
        .any(|issue| issue.code == "removed_node_referenced"));
    let current = service.get_active_profile().unwrap();
    assert_eq!(current.nodes.len(), 1);
    assert_eq!(current.nodes[0].id, node_id);

    // Refresh that renames the node (same natural key) and adds one keeps the id,
    // favourite, app binding and subscription settings.
    *server.payload.lock().unwrap() =
        "proxies:\n  - name: \"旧节点改名\"\n    type: socks5\n    server: 127.0.0.1\n    port: 18081\n  - name: \"新增节点\"\n    type: socks5\n    server: 127.0.0.1\n    port: 18083\nrules:\n  - MATCH,DIRECT\n"
            .to_owned();
    let ok = service
        .subscription_preview_refresh(&subscription_id)
        .await
        .unwrap();
    assert!(ok.can_confirm, "{:?}", ok.blocking_issues);
    assert_eq!(ok.summary.added, 1);
    assert_eq!(ok.summary.updated, 1);
    let after = service.subscription_confirm(&ok.plan_id).await.unwrap();
    let active = after.active().unwrap();
    assert_eq!(active.nodes.len(), 2);
    let kept = active
        .nodes
        .iter()
        .find(|n| n.label == "旧节点改名")
        .unwrap();
    assert_eq!(kept.id, node_id);
    assert!(kept.favorite);
    assert_eq!(
        active.app_policies[0].target,
        Some(Target::Outbound {
            id: node_id.clone()
        })
    );
    assert_eq!(
        active
            .subscription(&subscription_id)
            .unwrap()
            .usage
            .as_ref()
            .unwrap()
            .total_bytes,
        1000
    );

    // Deleting the subscription is refused while pinned.
    let error = service
        .delete_subscription(&subscription_id)
        .await
        .unwrap_err();
    assert_eq!(error.code, "network_config_invalid");
    // Remove the app policy and delete: nodes gone, URL secret removed.
    let mut cleaned = active.clone();
    cleaned.app_policies.clear();
    service.save_profile(cleaned).await.unwrap();
    let deleted = service.delete_subscription(&subscription_id).await.unwrap();
    assert!(deleted.active().unwrap().nodes.is_empty());
    assert!(secrets.get(&url_ref).is_err());
}

#[tokio::test]
async fn quota_blocks_after_exhaustion_and_manual_reset_restores_traffic() {
    let dir = temp_dir("quota");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets, fake);
    let echo = spawn_echo().await;
    let mut profile = Profile::default();
    let mut policy = app_policy("app_q", "配额应用", AppPolicyMode::Direct, None);
    policy.quota_bytes = Some(24 * 1024);
    policy.quota_period = Some(QuotaPeriod::Daily);
    profile.app_policies = vec![policy];
    service.save_profile(profile).await.unwrap();
    service.set_connected(true, false).await.unwrap();
    let apps = service.apps_view().await.unwrap();
    let listen: SocketAddr = apps.policies[0].listen.clone().unwrap().parse().unwrap();
    let payload = vec![7u8; 16 * 1024];
    // 16 KiB up + 16 KiB down = 32 KiB > 24 KiB quota.
    echo_via(listen, "127.0.0.1", echo.addr.port(), &payload)
        .await
        .unwrap();
    service.enforce_quotas().await.unwrap();
    let apps = service.apps_view().await.unwrap();
    let policy_view = &apps.policies[0];
    assert!(policy_view.quota.exceeded, "{policy_view:?}");
    assert_eq!(policy_view.status, "quota_exceeded");
    assert!(policy_view.quota.used_bytes >= 24 * 1024);
    let blocked = echo_via(listen, "127.0.0.1", echo.addr.port(), b"blocked")
        .await
        .unwrap_err();
    assert!(blocked.contains("403"), "{blocked}");

    service.reset_policy_quota("app_q").await.unwrap();
    let apps = service.apps_view().await.unwrap();
    assert!(!apps.policies[0].quota.exceeded);
    assert_eq!(apps.policies[0].quota.used_bytes, 0);
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"again")
            .await
            .unwrap(),
        b"again"
    );
    service.set_connected(false, false).await.unwrap();
}

async fn spawn_dns_server(address: &'static str) -> TestServer {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let ip: std::net::IpAddr = address.parse().unwrap();
    let task = tokio::spawn(async move {
        let mut buffer = vec![0u8; 2048];
        loop {
            let received = tokio::select! {
                _ = token.cancelled() => break,
                result = socket.recv_from(&mut buffer) => result,
            };
            let Ok((read, peer)) = received else { break };
            let query = &buffer[..read];
            if query.len() < 12 {
                continue;
            }
            let mut pos = 12;
            while pos < query.len() && query[pos] != 0 {
                pos += 1 + usize::from(query[pos]);
            }
            pos += 5;
            if pos > query.len() {
                continue;
            }
            let qtype = u16::from_be_bytes([query[pos - 4], query[pos - 3]]);
            let is_v4 = matches!(ip, std::net::IpAddr::V4(_));
            let mut response = Vec::new();
            response.extend_from_slice(&query[0..2]);
            response.extend_from_slice(&0x8180u16.to_be_bytes());
            response.extend_from_slice(&1u16.to_be_bytes());
            let answer_count: u16 = if (qtype == 1 && is_v4) || (qtype == 28 && !is_v4) {
                1
            } else {
                0
            };
            response.extend_from_slice(&answer_count.to_be_bytes());
            response.extend_from_slice(&0u16.to_be_bytes());
            response.extend_from_slice(&0u16.to_be_bytes());
            response.extend_from_slice(&query[12..pos]);
            if answer_count == 1 {
                response.extend_from_slice(&[0xC0, 0x0C]);
                match ip {
                    std::net::IpAddr::V4(v4) => {
                        response.extend_from_slice(&1u16.to_be_bytes());
                        response.extend_from_slice(&1u16.to_be_bytes());
                        response.extend_from_slice(&60u32.to_be_bytes());
                        response.extend_from_slice(&4u16.to_be_bytes());
                        response.extend_from_slice(&v4.octets());
                    }
                    std::net::IpAddr::V6(v6) => {
                        response.extend_from_slice(&28u16.to_be_bytes());
                        response.extend_from_slice(&1u16.to_be_bytes());
                        response.extend_from_slice(&60u32.to_be_bytes());
                        response.extend_from_slice(&16u16.to_be_bytes());
                        response.extend_from_slice(&v6.octets());
                    }
                }
            }
            let _ = socket.send_to(&response, peer).await;
        }
    });
    TestServer { addr, cancel, task }
}

/// Local DNS server returning 127.0.0.1 for `*.baidu.com` and a public IP for
/// everything else, so CN domain vs foreign domain routing can be separated.
async fn spawn_split_dns_server() -> TestServer {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let task = tokio::spawn(async move {
        let mut buffer = vec![0u8; 2048];
        loop {
            let received = tokio::select! {
                _ = token.cancelled() => break,
                result = socket.recv_from(&mut buffer) => result,
            };
            let Ok((read, peer)) = received else { break };
            let query = &buffer[..read];
            if query.len() < 12 {
                continue;
            }
            let mut pos = 12;
            let mut labels = Vec::new();
            while pos < query.len() && query[pos] != 0 {
                let len = usize::from(query[pos]);
                if pos + 1 + len > query.len() {
                    break;
                }
                labels.push(String::from_utf8_lossy(&query[pos + 1..pos + 1 + len]).into_owned());
                pos += 1 + len;
            }
            pos += 5;
            if pos > query.len() {
                continue;
            }
            let qname = labels.join(".").to_ascii_lowercase();
            let qtype = u16::from_be_bytes([query[pos - 4], query[pos - 3]]);
            let ip: std::net::Ipv4Addr = if qname.ends_with("baidu.com") {
                std::net::Ipv4Addr::new(127, 0, 0, 1)
            } else {
                std::net::Ipv4Addr::new(93, 184, 216, 34)
            };
            let answer_count: u16 = if qtype == 1 { 1 } else { 0 };
            let mut response = Vec::new();
            response.extend_from_slice(&query[0..2]);
            response.extend_from_slice(&0x8180u16.to_be_bytes());
            response.extend_from_slice(&1u16.to_be_bytes());
            response.extend_from_slice(&answer_count.to_be_bytes());
            response.extend_from_slice(&0u16.to_be_bytes());
            response.extend_from_slice(&0u16.to_be_bytes());
            response.extend_from_slice(&query[12..pos]);
            if answer_count == 1 {
                response.extend_from_slice(&[0xC0, 0x0C]);
                response.extend_from_slice(&1u16.to_be_bytes());
                response.extend_from_slice(&1u16.to_be_bytes());
                response.extend_from_slice(&60u32.to_be_bytes());
                response.extend_from_slice(&4u16.to_be_bytes());
                response.extend_from_slice(&ip.octets());
            }
            let _ = socket.send_to(&response, peer).await;
        }
    });
    TestServer { addr, cancel, task }
}

#[tokio::test]
async fn dns_runtime_is_used_for_cidr_matching_and_direct_routing() {
    let dir = temp_dir("dns");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets, fake);
    let echo = spawn_echo().await;
    // Proxy maps any requested hostname to the local echo server, mimicking a
    // remote proxy resolving the hostname itself.
    let proxy = spawn_http_proxy_with_mapping(true).await;
    let dns = spawn_dns_server("127.0.0.1").await;
    let mut profile = Profile {
        nodes: vec![http_node("node_a", "出口 A", proxy.addr)],
        ..Profile::default()
    };
    profile.rules = vec![rule(
        "cidr_rule",
        RuleKind::IpCidr,
        "127.0.0.0/8",
        Target::Outbound {
            id: "node_a".to_owned(),
        },
    )];
    profile.runtime.default_target = Target::Reject;
    profile.dns = DnsConfig {
        default_route: DnsRoute::Direct,
        servers: vec![DnsServer {
            id: "dns_1".to_owned(),
            name: "本地 DNS".to_owned(),
            protocol: DnsServerProtocol::Udp,
            address: dns.addr.to_string(),
            via: None,
        }],
        cache: true,
        cache_ttl_seconds: 60,
        ipv4: true,
        ipv6: false,
        leak_policy: DnsLeakPolicy::FailClosed,
        ..DnsConfig::default()
    };
    // Use a domain name that only the local DNS server knows (not in /etc/hosts).
    profile.runtime.probe_target = "www.gstatic.com:80".to_owned();
    let saved = service.save_profile(profile).await.unwrap();
    assert_eq!(saved.active().unwrap().rules.len(), 1);
    let lookup = service.dns_lookup("muxlayer-only.test").await.unwrap();
    assert_eq!(lookup.addresses, vec!["127.0.0.1".to_owned()]);
    assert_eq!(lookup.source, "dns:本地 DNS");

    let outcome = service.set_connected(true, false).await.unwrap();
    let listen = outcome.status.listen.unwrap();
    // Domain target requires DNS for the CIDR rule; the injected DNS runtime
    // resolves it to 127.0.0.1, which matches the rule and routes to node A.
    let echoed = echo_via(listen, "muxlayer-only.test", echo.addr.port(), b"dns-route")
        .await
        .unwrap();
    assert_eq!(echoed, b"dns-route");
    assert_eq!(proxy.hits.load(Ordering::SeqCst), 1);
    assert!(proxy
        .hosts
        .lock()
        .unwrap()
        .iter()
        .any(|host| host == &format!("muxlayer-only.test:{}", echo.addr.port())));
    let state = service.dns_state();
    assert!(state.cache_hits + state.cache_entries as u64 >= 1);
    assert!(state.queries > 0 || state.cache_hits > 0);
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn system_proxy_takeover_restore_and_crash_recovery_use_the_transaction() {
    let dir = temp_dir("sysproxy");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets.clone(), fake.clone());
    let mut profile = Profile::default();
    profile.inbound.system_proxy = true;
    service.save_profile(profile).await.unwrap();
    let outcome = service.set_connected(true, false).await.unwrap();
    assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    assert_eq!(outcome.system_proxy.state, SystemProxyState::Active);
    assert!(outcome.system_proxy.owned);
    let target_port = outcome.system_proxy.target.as_ref().unwrap().port;
    let current = fake.snapshot();
    assert!(current.web.enabled && current.web.port == target_port);
    assert!(current.secure_web.enabled && current.socks.enabled);
    let journal = dir.join("system-proxy-journal.json");
    assert!(journal.exists());

    // Explicit disconnect restores the original snapshot and removes the
    // journal before the listener disappears.
    let outcome = service.set_connected(false, false).await.unwrap();
    assert_eq!(outcome.system_proxy.state, SystemProxyState::Disabled);
    assert!(!fake.snapshot().web.enabled);
    assert!(!fake.snapshot().secure_web.enabled);
    assert!(!fake.snapshot().socks.enabled);
    assert!(!journal.exists());

    // Simulate an abnormal exit: proxy journal left on disk while the process
    // goes away. A new service instance recovers it on open.
    let outcome = service.set_connected(true, false).await.unwrap();
    assert!(outcome.system_proxy.owned);
    let second_port = outcome.system_proxy.target.as_ref().unwrap().port;
    assert!(journal.exists());
    // Stop the listener without restoring the proxy (like a crash).
    service.runtime().stop().await.unwrap();
    drop(service);
    let crashed = fake.snapshot();
    assert!(
        crashed.web.enabled && crashed.web.host == "127.0.0.1" && crashed.web.port == second_port
    );
    let recovered = open_service(&dir, secrets, fake.clone());
    let restored = fake.snapshot();
    assert!(
        !restored.web.enabled,
        "startup recovery must restore the snapshot"
    );
    assert!(!journal.exists(), "startup recovery clears the journal");
    let status = recovered.system_proxy_status().await.unwrap();
    assert_eq!(status.state, SystemProxyState::Disabled);
}

#[tokio::test]
async fn real_system_observation_runs_without_proxy_and_process_kill_is_guarded() {
    let dir = temp_dir("observe");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets, fake);
    let snapshot = service.observe_now().await;
    assert!(
        snapshot.coverage.process_count > 0,
        "process inventory must be observable without proxy"
    );
    assert!(snapshot.coverage.source.contains("netstat"));
    assert!(snapshot
        .coverage
        .limitations
        .iter()
        .any(|item| item.contains("不虚构")));
    let page = service.processes_view();
    assert!(page.inventory.total > 0);
    assert!(page
        .inventory
        .processes
        .iter()
        .any(|process| process.is_self));

    // Real child process: wrong identity start time must be rejected, correct
    // identity terminates the process and confirms it exited.
    let mut child = std::process::Command::new("/bin/sleep")
        .arg("30")
        .spawn()
        .expect("spawn sleep");
    let pid = child.id();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let page = service.processes_view();
    let process = page
        .inventory
        .processes
        .iter()
        .find(|process| process.pid == pid)
        .cloned()
        .expect("sleep process visible");
    let wrong = service
        .terminate_process(TerminateRequest {
            pid,
            expected_started_at: format!("{} (stale)", process.started_at_text),
            expected_executable: process.executable.clone(),
            signal: muxlayer_network::processes::TerminateSignal::Term,
        })
        .await
        .unwrap_err();
    assert_eq!(wrong.code, "process_terminate_failed");
    assert!(
        child.try_wait().unwrap().is_none(),
        "process must survive stale identity"
    );
    let result = service
        .terminate_process(TerminateRequest {
            pid,
            expected_started_at: process.started_at_text.clone(),
            expected_executable: process.executable.clone(),
            signal: muxlayer_network::processes::TerminateSignal::Term,
        })
        .await
        .unwrap();
    assert!(result.signal_sent);
    assert!(result.exited, "{result:?}");
    let status = child.wait().unwrap();
    assert!(
        !status.success(),
        "terminated sleep should not exit successfully"
    );
}
#[tokio::test]
async fn module_transactions_roll_back_on_persist_failure_and_restore_on_restart() {
    use std::os::unix::fs::PermissionsExt;
    let dir = temp_dir("modules");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets.clone(), fake.clone());
    let module = r#"
#!name=事务验证模块
#!desc=用于验证模块启停事务
[MITM]
hostname = app.test.local
[Script]
http-request = var h = Object.assign({}, $request.headers); h["X-Module"] = "1"; $done({ headers: h }); , req.js
"#;
    let preview = service.preview_module(module).unwrap();
    assert!(preview.can_enable, "{:?}", preview.blockers);
    assert_eq!(preview.requested_hosts, vec!["app.test.local".to_owned()]);

    let view = service.import_module(module).await.unwrap();
    assert_eq!(view.modules.len(), 1);
    assert!(!view.modules[0].enabled);
    assert_eq!(view.active, 0);

    let view = service
        .set_module_enabled(&view.modules[0].id, true)
        .await
        .unwrap();
    assert!(view.modules[0].enabled);
    assert!(view.modules[0].active);
    assert_eq!(view.active, 1);
    assert!(dir.join("modules.json").exists());

    // Persistence failure must roll the runtime registry back to disabled.
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o500)).unwrap();
    let error = service
        .set_module_enabled(&view.modules[0].id, false)
        .await
        .unwrap_err();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(error.code, "module_persist_failed");
    let view = service.module_view();
    assert!(
        view.modules[0].enabled,
        "runtime state must roll back to enabled"
    );
    assert!(view.modules[0].active);
    assert_eq!(view.active, 1);

    // Restart restores the enabled module from disk.
    drop(service);
    let restarted = open_service(&dir, secrets, fake);
    let view = restarted.module_view();
    assert_eq!(view.modules.len(), 1);
    assert!(view.modules[0].enabled);
    assert!(view.modules[0].active);

    // Disable then remove works transactionally.
    let view = restarted
        .set_module_enabled(&view.modules[0].id, false)
        .await
        .unwrap();
    assert_eq!(view.active, 0);
    let view = restarted.remove_module(&view.modules[0].id).await.unwrap();
    assert!(view.modules.is_empty());
    assert_eq!(view.active, 0);

    // A corrupt module registry is reported as a startup warning, never
    // enabled silently.
    std::fs::write(dir.join("modules.json"), b"{broken").unwrap();
    let broken = open_service(
        &dir,
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    assert!(broken
        .startup_warnings()
        .iter()
        .any(|warning| warning.contains("模块注册表损坏")));
    assert!(broken.module_view().modules.is_empty());
}

#[tokio::test]
async fn ai_routing_uses_ai_ingress_and_correlates_real_connections() {
    use muxlayer_network::ai::AiHooks;
    use muxlayer_network::config::{AiProviderRoute, AiRoutingConfig};
    let dir = temp_dir("ai");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets, fake);
    let origin = spawn_http_origin("ai-origin-ok").await;
    let proxy = spawn_http_proxy_with_mapping(true).await;
    let profile = Profile {
        nodes: vec![http_node("node_a", "出口 A", proxy.addr)],
        runtime: RuntimeConfig {
            default_target: Target::Reject,
            ..RuntimeConfig::default()
        },
        ai_routing: AiRoutingConfig {
            enabled: true,
            providers: vec![AiProviderRoute {
                provider_id: "prov-1".to_owned(),
                host: "ai.test.example".to_owned(),
                target: Target::Outbound {
                    id: "node_a".to_owned(),
                },
            }],
            agents: Vec::new(),
        },
        ..Profile::default()
    };
    service.save_profile(profile.clone()).await.unwrap();
    service.set_connected(true, false).await.unwrap();
    service.start_background().await;
    let shim_url = service.ai_shim_url().expect("shim url");
    let client = reqwest::Client::builder()
        .proxy(
            reqwest::Proxy::all(&shim_url)
                .unwrap()
                .no_proxy(reqwest::NoProxy::from_string("localhost,127.0.0.1,::1")),
        )
        .build()
        .unwrap();
    <NetworkService as AiHooks>::ai_started(&service, "req-ai-1", "Claude Code", "/v1/messages");
    <NetworkService as AiHooks>::ai_selection(
        &service,
        "req-ai-1",
        "prov-1",
        "Provider One",
        &["ai.test.example".to_owned()],
    );
    let response = client
        .get(format!("http://ai.test.example:{}/v1", origin.addr.port()))
        .send()
        .await
        .expect("request through AI shim");
    assert_eq!(response.status().as_u16(), 200);
    assert_eq!(response.text().await.unwrap(), "ai-origin-ok");
    let ai_hits = proxy
        .hosts
        .lock()
        .unwrap()
        .iter()
        .filter(|host| host.starts_with("ai.test.example:"))
        .count();
    assert!(
        ai_hits >= 1,
        "proxy hosts: {:?}",
        proxy.hosts.lock().unwrap()
    );
    <NetworkService as AiHooks>::ai_finished(&service, "req-ai-1");
    let view = service.ai_correlation_view().unwrap();
    assert!(view.enabled);
    assert!(view.ai_ingress_active);
    assert_eq!(view.in_flight.len(), 0);
    assert_eq!(view.correlations.len(), 1);
    let correlation = &view.correlations[0];
    assert_eq!(correlation.request_id, "req-ai-1");
    assert_eq!(correlation.client, "Claude Code");
    assert_eq!(correlation.provider_id.as_deref(), Some("prov-1"));
    assert!(correlation.gateway_controlled, "{correlation:?}");
    assert!(!correlation.local_bypass);
    let link = &correlation.connections[0];
    assert_eq!(link.target_host, "ai.test.example");
    assert!(
        ai_hits <= 2,
        "unexpected duplicate proxy handshakes: {ai_hits}"
    );
    assert_eq!(link.outbound_label.as_deref(), Some("出口 A"));
    assert_eq!(link.outbound_kind.as_deref(), Some("http_connect"));
    assert!(link
        .rule_label
        .as_deref()
        .is_some_and(|label| label.contains("ai.test.example")));
    assert!(link.upload_bytes > 0);
    assert!(link.download_bytes >= "ai-origin-ok".len() as u64);

    let mut disabled = service.get_active_profile().unwrap();
    disabled.ai_routing.enabled = false;
    service.save_profile(disabled).await.unwrap();
    let client = reqwest::Client::builder()
        .proxy(reqwest::Proxy::all(&shim_url).unwrap())
        .build()
        .unwrap();
    <NetworkService as AiHooks>::ai_started(&service, "req-local", "Codex", "/v1/responses");
    <NetworkService as AiHooks>::ai_selection(
        &service,
        "req-local",
        "local-prov",
        "Local Provider",
        &["127.0.0.1".to_owned()],
    );
    let response = client
        .get(format!("http://127.0.0.1:{}/local", origin.addr.port()))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status().as_u16(), 200);
    let _ = response.text().await.unwrap();
    <NetworkService as AiHooks>::ai_finished(&service, "req-local");
    let view = service.ai_correlation_view().unwrap();
    assert!(!view.enabled);
    let local = view
        .correlations
        .iter()
        .find(|item| item.request_id == "req-local")
        .unwrap();
    assert!(local.local_bypass);
    assert!(!local.gateway_controlled);
    assert!(local.connections.is_empty());
    service.shutdown_cleanup().await;
}

#[tokio::test]
async fn stale_profile_save_is_rejected_instead_of_overwriting_newer_fields() {
    let dir = temp_dir("revision");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets, fake);
    let mut profile = Profile::default();
    profile.nodes.push(http_node(
        "node_a",
        "出口 A",
        "127.0.0.1:1".parse().unwrap(),
    ));
    service.save_profile(profile.clone()).await.unwrap();
    // Another page/operation changes a field and bumps the revision.
    let mut fresh = service.get_active_profile().unwrap();
    fresh.name = "新页面保存".to_owned();
    let saved = service.save_profile(fresh).await.unwrap();
    let current_revision = saved.active().unwrap().revision;
    // The first page still holds revision 1.
    let mut stale_edit = profile;
    stale_edit.name = "过期页面保存".to_owned();
    let error = service.save_profile(stale_edit).await.unwrap_err();
    assert_eq!(error.code, "config_revision_conflict");
    let current = service.get_active_profile().unwrap();
    assert_eq!(current.revision, current_revision);
    assert_eq!(current.name, "新页面保存");
}

/// Local HTTP proxy that demands Proxy-Authorization for `user:pass` and
/// forwards CONNECT tunnels to the requested target.
async fn spawn_auth_proxy(user: &'static str, pass: &'static str) -> CountingProxy {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let hosts = Arc::new(Mutex::new(Vec::new()));
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let hits_task = hits.clone();
    let hosts_task = hosts.clone();
    let expected = format!("{user}:{pass}");
    let task = tokio::spawn(async move {
        let expected = base64_encode(expected.as_bytes());
        loop {
            let accepted = tokio::select! {
                _ = token.cancelled() => break,
                result = listener.accept() => result,
            };
            let Ok((mut stream, _)) = accepted else { break };
            let hits = hits_task.clone();
            let hosts = hosts_task.clone();
            let expected = expected.clone();
            tokio::spawn(async move {
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && head.len() < 16 * 1024 {
                    if stream.read_exact(&mut byte).await.is_err() {
                        return;
                    }
                    head.push(byte[0]);
                }
                let text = String::from_utf8_lossy(&head);
                let has_auth = text.lines().any(|line| {
                    let lower = line.to_ascii_lowercase();
                    lower.starts_with("proxy-authorization: basic ")
                        && line.trim().ends_with(&expected)
                });
                if !has_auth {
                    let _ = stream
                        .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic realm=\"test\"\r\nContent-Length: 0\r\n\r\n")
                        .await;
                    return;
                }
                let first = text.lines().next().unwrap_or("");
                let Some(authority) = first.split_whitespace().nth(1) else {
                    return;
                };
                hits.fetch_add(1, Ordering::SeqCst);
                hosts.lock().unwrap().push(authority.to_owned());
                let Ok(mut upstream) = TcpStream::connect(authority).await else {
                    let _ = stream.write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n").await;
                    return;
                };
                if stream
                    .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                    .await
                    .is_err()
                {
                    return;
                }
                let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
            });
        }
    });
    CountingProxy {
        addr,
        hits,
        hosts,
        cancel,
        task,
    }
}

fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        out.push(TABLE[(b[0] >> 2) as usize] as char);
        out.push(TABLE[(((b[0] & 3) << 4) | (b[1] >> 4)) as usize] as char);
        out.push(if chunk.len() > 1 {
            TABLE[(((b[1] & 15) << 2) | (b[2] >> 6)) as usize] as char
        } else {
            '='
        });
        out.push(if chunk.len() > 2 {
            TABLE[(b[2] & 63) as usize] as char
        } else {
            '='
        });
    }
    out
}

#[tokio::test]
async fn subscription_node_connects_in_global_mode_and_probes_after_restart() {
    let dir = temp_dir("subconnect");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets.clone(), fake.clone());
    let echo = spawn_echo().await;
    let proxy = spawn_http_proxy_with_mapping(false).await;
    let payload = format!(
        "proxies:\n  - name: \"订阅出口\"\n    type: http\n    server: 127.0.0.1\n    port: {}\nproxy-groups:\n  - name: auto\n    type: select\n    proxies:\n      - 订阅出口\nrules:\n  - GEOIP,US,DIRECT\n  - MATCH,auto\n",
        proxy.addr.port()
    );
    let server = spawn_subscription_server(&payload).await;
    let url = format!("http://{}/sub?token=secret", server.addr);
    let preview = service
        .subscription_preview_new(&url, Some("真实订阅".to_owned()))
        .await
        .unwrap();
    assert!(preview.can_confirm, "{:?}", preview.blocking_issues);
    assert_eq!(preview.summary.added, 1);
    let saved = service
        .subscription_confirm(&preview.plan_id)
        .await
        .unwrap();
    let active = saved.active().unwrap();
    let node_id = active.nodes[0].id.clone();
    let mut profile = active.clone();
    profile.runtime.mode = muxlayer_network::config::RuntimeMode::Global;
    profile.runtime.default_target = Target::Outbound {
        id: node_id.clone(),
    };
    profile.runtime.probe_target = format!("127.0.0.1:{}", echo.addr.port());
    service.save_profile(profile).await.unwrap();
    let probe = service.probe_node(&node_id).await.unwrap();
    assert!(probe.available, "{probe:?}");
    service.set_connected(true, false).await.unwrap();
    let listen = service.runtime().status().await.listen.unwrap();
    // Global mode must use the subscription node, not silently go DIRECT.
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"global-ok")
            .await
            .unwrap(),
        b"global-ok"
    );
    assert!(proxy.hits.load(Ordering::SeqCst) >= 1);
    service.set_connected(false, false).await.unwrap();
    drop(service);
    // Restart: the subscription registry and probe still work from persisted state.
    let reopened = open_service(&dir, secrets.clone(), fake);
    let probe = reopened.probe_node(&node_id).await.unwrap();
    assert!(probe.available, "{probe:?}");
}

#[tokio::test]
async fn smart_app_policy_directs_domestic_and_proxies_foreign() {
    let dir = temp_dir("smart");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets, fake);
    let echo = spawn_echo().await;
    let proxy = spawn_http_proxy_with_mapping(true).await;
    let dns = spawn_split_dns_server().await;
    let mut profile = Profile {
        nodes: vec![http_node("node_a", "出口 A", proxy.addr)],
        app_policies: vec![app_policy(
            "app_smart",
            "智能应用",
            AppPolicyMode::Smart,
            None,
        )],
        ..Profile::default()
    };
    profile.runtime.default_target = Target::Outbound {
        id: "node_a".to_owned(),
    };
    profile.dns = DnsConfig {
        default_route: DnsRoute::Direct,
        servers: vec![DnsServer {
            id: "dns_1".to_owned(),
            name: "本地 DNS".to_owned(),
            protocol: DnsServerProtocol::Udp,
            address: dns.addr.to_string(),
            via: None,
        }],
        cache: true,
        cache_ttl_seconds: 60,
        ipv4: true,
        ipv6: false,
        leak_policy: DnsLeakPolicy::FailClosed,
        ..DnsConfig::default()
    };
    service.save_profile(profile).await.unwrap();
    service.set_connected(true, false).await.unwrap();
    let apps = service.apps_view().await.unwrap();
    let smart = apps
        .policies
        .iter()
        .find(|policy| policy.id == "app_smart")
        .unwrap();
    let listen: SocketAddr = smart.listen.clone().unwrap().parse().unwrap();
    // Domestic domain matches builtin_cn_domains → DIRECT → local DNS 127.0.0.1.
    assert_eq!(
        echo_via(listen, "www.baidu.com", echo.addr.port(), b"cn-direct")
            .await
            .unwrap(),
        b"cn-direct"
    );
    assert_eq!(proxy.hits.load(Ordering::SeqCst), 0);
    // Private IP also matches builtin_private_cidr → DIRECT.
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"lan-direct")
            .await
            .unwrap(),
        b"lan-direct"
    );
    assert_eq!(proxy.hits.load(Ordering::SeqCst), 0);
    // Foreign domain falls through to the global default exit (proxy).
    assert_eq!(
        echo_via(listen, "example.org", echo.addr.port(), b"foreign-proxy")
            .await
            .unwrap(),
        b"foreign-proxy"
    );
    assert_eq!(proxy.hits.load(Ordering::SeqCst), 1);
    assert!(proxy
        .hosts
        .lock()
        .unwrap()
        .iter()
        .any(|host| host == &format!("example.org:{}", echo.addr.port())));
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn app_launch_env_keeps_the_same_port_across_reconnects() {
    let dir = temp_dir("envstable");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets, fake);
    let echo = spawn_echo().await;
    let profile = Profile {
        app_policies: vec![app_policy(
            "app_stable",
            "稳定应用",
            AppPolicyMode::Direct,
            None,
        )],
        ..Profile::default()
    };
    service.save_profile(profile).await.unwrap();
    // Offline: env can already be copied for the planned stable port.
    let env_offline = service.app_launch_env("app_stable").unwrap();
    assert!(env_offline.contains("127.0.0.1:"));
    let port_of = |env: &str| -> String {
        let marker = "HTTP_PROXY=http://127.0.0.1:";
        let rest = env.split(marker).nth(1).unwrap();
        rest.chars().take_while(|c| c.is_ascii_digit()).collect()
    };
    let port_before = port_of(&env_offline);
    service.set_connected(true, false).await.unwrap();
    let apps = service.apps_view().await.unwrap();
    let view = &apps.policies[0];
    assert_eq!(
        view.planned_listen.clone().unwrap(),
        format!("127.0.0.1:{port_before}")
    );
    let listen: SocketAddr = view.listen.clone().unwrap().parse().unwrap();
    assert_eq!(listen.port().to_string(), port_before);
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"stable")
            .await
            .unwrap(),
        b"stable"
    );
    service.set_connected(false, false).await.unwrap();
    assert_eq!(
        port_of(&service.app_launch_env("app_stable").unwrap()),
        port_before
    );
    service.set_connected(true, false).await.unwrap();
    assert_eq!(
        service.apps_view().await.unwrap().policies[0]
            .listen
            .clone()
            .unwrap()
            .parse::<SocketAddr>()
            .unwrap()
            .port()
            .to_string(),
        port_before
    );
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn credentialed_node_probe_survives_restart() {
    let dir = temp_dir("authrestart");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets.clone(), fake.clone());
    let echo = spawn_echo().await;
    let proxy = spawn_auth_proxy("alice", "s3cret").await;
    let node = ProxyNode {
        id: String::new(),
        label: "认证出口".to_owned(),
        protocol: ProxyProtocol::HttpConnect,
        host: "127.0.0.1".to_owned(),
        port: proxy.addr.port(),
        method: None,
        secret_ref: None,
        tls_sni: None,
        tls_insecure: false,
        credential_fingerprint: None,
        enabled: true,
        favorite: false,
        tags: Vec::new(),
        subscription_id: None,
        source: "manual".to_owned(),
        created_at_ms: 0,
        updated_at_ms: 0,
    };
    service
        .upsert_node(node, Some("alice:s3cret".to_owned()))
        .await
        .unwrap();
    let mut profile = service.get_active_profile().unwrap();
    let node_id = profile.nodes[0].id.clone();
    profile.runtime.probe_target = format!("127.0.0.1:{}", echo.addr.port());
    service.save_profile(profile).await.unwrap();
    drop(service);
    let reopened = open_service(&dir, secrets, fake);
    let probe = reopened.probe_node(&node_id).await.unwrap();
    assert!(probe.available, "{probe:?}");
    assert!(proxy.hits.load(Ordering::SeqCst) >= 1);
}

#[tokio::test]
async fn auto_connect_profile_connects_on_start_background() {
    let dir = temp_dir("autoconnect");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets, fake);
    let mut profile = Profile::default();
    profile.inbound.auto_connect = true;
    service.save_profile(profile).await.unwrap();
    service.start_background().await;
    assert_eq!(
        service.runtime().status().await.state,
        meshvia_gateway::runtime::GatewayState::Running
    );
    service.stop_background();
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn system_proxy_follows_listen_port_change_while_owned() {
    let dir = temp_dir("sysproxy-retarget");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets, fake.clone());
    let echo = spawn_echo().await;
    let pick_port = || {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap().port()
    };
    let port_a = pick_port();
    let port_b = pick_port();
    let mut profile = Profile::default();
    profile.inbound.mixed_port = port_a;
    profile.inbound.system_proxy = true;
    service.save_profile(profile).await.unwrap();
    service.set_connected(true, true).await.unwrap();
    assert_eq!(fake.snapshot().web.port, port_a);
    let mut updated = service.get_active_profile().unwrap();
    updated.inbound.mixed_port = port_b;
    service.save_profile(updated).await.unwrap();
    let snapshot = fake.snapshot();
    assert_eq!(
        snapshot.web.port, port_b,
        "system proxy must follow new port"
    );
    assert_eq!(snapshot.secure_web.port, port_b);
    assert_eq!(snapshot.socks.port, port_b);
    let status = service.system_proxy_status().await.unwrap();
    assert!(status.owned, "{status:?}");
    assert_eq!(status.state, SystemProxyState::Active);
    assert_eq!(
        status.target.as_ref().map(|target| target.port),
        Some(port_b)
    );
    assert_eq!(
        echo_via(
            format!("127.0.0.1:{port_b}").parse().unwrap(),
            "127.0.0.1",
            echo.addr.port(),
            b"new-port"
        )
        .await
        .unwrap(),
        b"new-port"
    );
    service.set_connected(false, false).await.unwrap();
    assert!(!fake.snapshot().web.enabled);
}

#[tokio::test]
async fn save_profile_stamps_app_policy_change_times_and_preserves_unchanged() {
    let dir = temp_dir("policy-times");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets, fake);
    let profile = Profile {
        app_policies: vec![app_policy("app_a", "应用 A", AppPolicyMode::Direct, None)],
        ..Profile::default()
    };
    let saved = service.save_profile(profile).await.unwrap();
    let first = &saved.profiles[0].app_policies[0];
    assert!(
        first.created_at_ms > 0 && first.updated_at_ms >= first.created_at_ms,
        "a saved policy must carry server-stamped times: {first:?}"
    );
    let created = first.created_at_ms;
    let updated = first.updated_at_ms;

    tokio::time::sleep(Duration::from_millis(5)).await;
    let mut unchanged = saved.profiles[0].clone();
    let saved = service.save_profile(unchanged.clone()).await.unwrap();
    let same = &saved.profiles[0].app_policies[0];
    assert_eq!(same.created_at_ms, created);
    assert_eq!(
        same.updated_at_ms, updated,
        "saving unrelated fields must not pretend the app policy changed"
    );

    tokio::time::sleep(Duration::from_millis(5)).await;
    unchanged.revision = saved.profiles[0].revision;
    unchanged.app_policies[0].mode = AppPolicyMode::Block;
    unchanged.app_policies[0].updated_at_ms = 0;
    let saved = service.save_profile(unchanged).await.unwrap();
    let changed = &saved.profiles[0].app_policies[0];
    assert_eq!(
        changed.created_at_ms, created,
        "changing a policy keeps its creation time"
    );
    assert!(
        changed.updated_at_ms > updated,
        "changing a policy must bump updated_at_ms so old connections no longer verify it"
    );
}
