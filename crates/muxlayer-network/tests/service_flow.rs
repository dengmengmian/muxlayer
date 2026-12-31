//! End-to-end service tests with real local servers as independent oracles.

use base64::Engine as _;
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
    reject_writes: std::sync::atomic::AtomicBool,
    service: String,
    settings: Mutex<SystemProxySnapshot>,
    calls: AtomicUsize,
}

impl FakeSetup {
    fn new(snapshot: SystemProxySnapshot) -> Arc<Self> {
        Arc::new(Self {
            service: snapshot.service.clone(),
            reject_writes: std::sync::atomic::AtomicBool::new(false),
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
        if self.reject_writes.load(Ordering::SeqCst)
            && args.first().is_some_and(|arg| arg.starts_with("-set"))
        {
            return Err(MeshError::new(
                meshvia_types::ErrorCode::SystemProxyRestoreFailed,
            ));
        }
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

// In-process test clients have no external socket owner. Supply a helper
// executable path, keeping real bundle resolution and routing in the test.
struct AppPeer(Mutex<Option<String>>);

impl AppPeer {
    fn select(&self, dir: &std::path::Path, id: &str) {
        let contents = dir.join(format!("{id}.app/Contents"));
        std::fs::create_dir_all(&contents).unwrap();
        std::fs::write(contents.join("Info.plist"), format!("<plist><dict><key>CFBundleIdentifier</key><string>com.example.{id}</string></dict></plist>")).unwrap();
        *self.0.lock().unwrap() = Some(
            contents
                .join("Helpers/Browser.app/Contents/MacOS/Helper")
                .to_string_lossy()
                .into_owned(),
        );
    }
}

#[async_trait::async_trait]
impl meshvia_gateway::connections::ProcessLookup for AppPeer {
    async fn lookup(&self, _: SocketAddr) -> Option<meshvia_gateway::connections::LocalProcess> {
        let path = self.0.lock().unwrap().clone()?;
        Some(meshvia_gateway::connections::LocalProcess {
            pid: std::process::id(),
            name: "Helper".into(),
            app_label: None,
            executable_path: Some(path),
        })
    }
}

fn service_with_peer(dir: &PathBuf, fake: Arc<FakeSetup>) -> (Arc<NetworkService>, Arc<AppPeer>) {
    let peer = Arc::new(AppPeer(Mutex::new(None)));
    let service = NetworkService::open_with_process_lookup(
        dir,
        Arc::new(MemorySecretStore::default()),
        SystemProxyManager::with_runner(dir, fake),
        peer.clone(),
    )
    .unwrap();
    (service, peer)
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
    reject: Arc<std::sync::atomic::AtomicBool>,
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
    let reject = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let fault = reject.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break };
                    let hits = hits_task.clone();
                    let hosts = hosts_task.clone();
                    let reject=fault.load(Ordering::SeqCst);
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
                        if reject {
                            let _=stream.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\n\r\n").await;
                            return;
                        }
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
        reject,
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
        no_resolve: false,
        enabled: true,
    }
}

// ── tests ───────────────────────────────────────────────────────

#[cfg(target_os = "macos")]
#[tokio::test]
async fn mixed_port_routes_real_curl_by_app_policy() {
    let dir = temp_dir("mixed-curl");
    let service = open_service(
        &dir,
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let origin = spawn_http_origin("mixed-ok").await;
    let proxy = spawn_http_proxy_with_mapping(true).await;
    let mut policy = app_policy(
        "mixed_curl",
        "Curl",
        AppPolicyMode::Fixed,
        Some(Target::Outbound {
            id: "node_b".into(),
        }),
    );
    policy.identity_key = "path:/usr/bin/curl".into();
    service
        .save_profile(Profile {
            nodes: vec![http_node("node_b", "B", proxy.addr)],
            app_policies: vec![policy],
            ..Profile::default()
        })
        .await
        .unwrap();
    let listen = service
        .set_connected(true, false)
        .await
        .unwrap()
        .status
        .listen
        .unwrap();
    let output = tokio::process::Command::new("/usr/bin/curl")
        .env_clear()
        .args([
            "-fsS",
            "--max-time",
            "8",
            "-x",
            &format!("http://{listen}"),
            &format!("http://remote.test:{}/probe", origin.addr.port()),
        ])
        .output()
        .await
        .unwrap();
    assert_eq!(
        output.stdout,
        b"mixed-ok",
        "{:?} {}",
        output.status,
        String::from_utf8_lossy(&output.stderr)
    );
    let ingress = &service.runtime().app_ingress_status()[0];
    assert_eq!(ingress.accepted, 1);
    assert_eq!(ingress.transparent_accepted, 0);
    let connections = service.connections_view().await;
    assert!(connections
        .gateway
        .connections
        .iter()
        .any(|row| row.ingress == "mixed" && row.app_policy_id.as_deref() == Some("mixed_curl")));
    assert_eq!(proxy.hits.load(Ordering::SeqCst), 1);
    assert_eq!(
        service.apps_view().await.unwrap().policies[0].listen,
        Some(listen.to_string())
    );
    assert!(service.apps_view().await.unwrap().policies[0]
        .last_connection
        .is_some());
    service.set_connected(false, false).await.unwrap();
}

#[cfg(target_os = "macos")]
#[tokio::test]
async fn mixed_port_routes_concurrent_processes_by_name() {
    let dir = temp_dir("mixed-bundle");
    let service = open_service(
        &dir,
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let origin = spawn_http_origin("mixed-ok").await;
    let proxy = spawn_http_proxy_with_mapping(true).await;
    let mut policy = app_policy(
        "mixed_curl",
        "Curl",
        AppPolicyMode::Fixed,
        Some(Target::Outbound {
            id: "node_b".into(),
        }),
    );
    policy.identity_key = "name:curl".into();
    service
        .save_profile(Profile {
            nodes: vec![http_node("node_b", "B", proxy.addr)],
            app_policies: vec![policy],
            ..Profile::default()
        })
        .await
        .unwrap();
    let listen = service
        .set_connected(true, false)
        .await
        .unwrap()
        .status
        .listen
        .unwrap();
    let mut jobs = tokio::task::JoinSet::new();
    for _ in 0..8 {
        let helper = "/usr/bin/curl";
        jobs.spawn(async move {
            let output = tokio::process::Command::new(helper)
                .env_clear()
                .args([
                    "-fsS",
                    "--max-time",
                    "8",
                    "-x",
                    &format!("http://{listen}"),
                    &format!("http://remote.test:{}/probe", origin.addr.port()),
                ])
                .output()
                .await
                .unwrap();
            assert_eq!(
                output.stdout,
                b"mixed-ok",
                "{:?} {}",
                output.status,
                String::from_utf8_lossy(&output.stderr)
            );
        });
    }
    while let Some(job) = jobs.join_next().await {
        job.unwrap();
    }
    assert_eq!(proxy.hits.load(Ordering::SeqCst), 8);
    assert_eq!(
        service.apps_view().await.unwrap().policies[0].listen,
        Some(listen.to_string())
    );
    assert!(service.apps_view().await.unwrap().policies[0]
        .last_connection
        .is_some());
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn service_connects_routes_per_app_and_controls_a_real_curl_process() {
    let dir = temp_dir("flow");
    let fake = FakeSetup::new(clean_snapshot());
    let (service, peer) = service_with_peer(&dir, fake.clone());
    let echo = spawn_echo().await;
    let origin = spawn_http_origin("hello-from-origin").await;
    let proxy_a = spawn_http_proxy_with_mapping(true).await;
    let proxy_b = spawn_http_proxy_with_mapping(true).await;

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

    let apps = service.apps_view().await.unwrap();
    for policy in &apps.policies {
        assert_eq!(policy.listen.as_deref(), Some(listen.to_string().as_str()));
    }
    let listen_of = |id: &str| {
        peer.select(&dir, id);
        listen
    };
    for host in ["127.0.0.1", "localhost"] {
        assert_eq!(
            echo_via(listen_of("app_a"), host, echo.addr.port(), b"local")
                .await
                .unwrap(),
            b"local"
        );
        assert_eq!(
            proxy_a.hits.load(Ordering::SeqCst),
            1,
            "{host} must bypass the fixed node"
        );
    }
    assert_eq!(
        echo_via(listen_of("app_a"), "remote.test", echo.addr.port(), b"a")
            .await
            .unwrap(),
        b"a"
    );
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 2);
    assert_eq!(
        echo_via(listen_of("app_b"), "remote.test", echo.addr.port(), b"b")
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

    // Real curl process through the shared ingress using only env vars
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
            &format!("http://remote.test:{}/probe", origin.addr.port()),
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
    assert_eq!(evidence_a.target_host, "remote.test");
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
            // The loopback origin must exercise the proxy after rollback.
            mode: muxlayer_network::config::RuntimeMode::Global,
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

    // 2. A proxy loop must still fail instead of moving to another port.
    let mut looped = service.get_active_profile().unwrap();
    looped.inbound.mixed_port = proxy_a.addr.port();
    let error = service.save_profile(looped).await.unwrap_err();
    assert!(error.message.contains("proxy loop"), "{error}");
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
    assert_eq!(listen, initial_running);
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"still-alive")
            .await
            .unwrap(),
        b"still-alive"
    );
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 1);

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
async fn subscription_group_tracks_renames_and_keeps_bound_rules_on_shrink() {
    let dir = temp_dir("source-group");
    let service = open_service(
        &dir,
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let one = "proxies:\n  - {name: A, type: socks5, server: 127.0.0.1, port: 18081}\n";
    let server = spawn_subscription_server(&format!(
        "{one}  - {{name: B, type: socks5, server: 127.0.0.1, port: 18082}}\n"
    ))
    .await;
    let preview = service
        .subscription_preview_new(
            &format!("http://{}/sub", server.addr),
            Some("原名称".into()),
        )
        .await
        .unwrap();
    assert!(preview.can_confirm);
    service
        .subscription_confirm(&preview.plan_id)
        .await
        .unwrap();
    let mut profile = service.get_active_profile().unwrap();
    let sub = profile.subscriptions[0].id.clone();
    let group = profile.groups[0].id.clone();
    profile.subscriptions[0].name = "饿饭云".into();
    profile.rules.push(rule(
        "site",
        RuleKind::Domain,
        "example.com",
        Target::Group { id: group.clone() },
    ));
    service.save_profile(profile).await.unwrap();
    let renamed = service.get_active_profile().unwrap();
    assert_eq!(renamed.groups[0].name, "饿饭云");
    *server.payload.lock().unwrap() = one.into();
    let refresh = service.subscription_preview_refresh(&sub).await.unwrap();
    assert!(refresh.can_confirm, "{:?}", refresh.blocking_issues);
    service
        .subscription_confirm(&refresh.plan_id)
        .await
        .unwrap();
    let updated = service.get_active_profile().unwrap();
    assert_eq!(updated.groups[0].id, group);
    assert_eq!(updated.groups[0].members.len(), 1);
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
    let fake = FakeSetup::new(clean_snapshot());
    let (service, peer) = service_with_peer(&dir, fake.clone());
    peer.select(&dir, "app_q");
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
async fn failed_proxy_restore_keeps_listener_alive_for_retry() {
    let dir = temp_dir("restore-retry");
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, Arc::new(MemorySecretStore::default()), fake.clone());
    let mut profile = Profile::default();
    profile.inbound.system_proxy = true;
    service.save_profile(profile).await.unwrap();
    let active = service.set_connected(true, false).await.unwrap();
    assert!(active.system_proxy.owned);
    let addr = ("127.0.0.1", fake.snapshot().web.port);
    fake.reject_writes.store(true, Ordering::SeqCst);
    assert!(service.set_connected(false, false).await.is_err());
    assert!(fake.snapshot().web.enabled);
    TcpStream::connect(addr)
        .await
        .expect("proxy must remain reachable");
    fake.reject_writes.store(false, Ordering::SeqCst);
    service.set_connected(false, false).await.unwrap();
    assert!(!fake.snapshot().web.enabled);
    assert!(TcpStream::connect(addr).await.is_err());
}

#[tokio::test]
async fn failed_disk_write_preserves_stopped_dns() {
    let dir = temp_dir("offline-save");
    let service = open_service(
        &dir,
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let mut profile = service.get_active_profile().unwrap();
    profile.dns.cache = !profile.dns.cache;
    std::fs::create_dir(dir.join("profiles.json.tmp")).unwrap();
    assert!(service.save_profile(profile).await.is_err());
    assert_eq!(
        service.get_active_profile().unwrap().dns,
        service.dns_state().config
    );
}

#[tokio::test]
async fn rejected_import_never_applies_dns_overrides() {
    let dir = temp_dir("invalid-import");
    let service = open_service(
        &dir,
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    service.set_connected(true, false).await.unwrap();
    let mut config = service.get_config().unwrap();
    let id = service.get_active_profile().unwrap().id;
    let profile = config.profile_mut(&id).unwrap();
    profile
        .dns
        .hosts
        .insert("review.invalid".into(), vec!["192.0.2.9".into()]);
    profile.capture.max_body_bytes = 5 * 1024 * 1024;
    let json = serde_json::to_string(&config).unwrap();
    assert!(service.import_native_config(&json).await.is_err());
    assert_eq!(
        service.get_active_profile().unwrap().dns,
        service.dns_state().config
    );
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn native_import_requires_local_https_authorization() {
    let dir = temp_dir("import-debug");
    let service = open_service(
        &dir,
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    service.set_connected(true, false).await.unwrap();
    let mut config = service.get_config().unwrap();
    let id = service.get_active_profile().unwrap().id;
    let profile = config.profile_mut(&id).unwrap();
    profile.capture.mitm_enabled = true;
    profile.capture.authorized_hosts = vec!["review.invalid".into()];
    let saved = service
        .import_native_config(&serde_json::to_string(&config).unwrap())
        .await
        .unwrap();
    assert!(!service.https_debug_view().settings.enabled);
    assert!(!saved.active().unwrap().capture.mitm_enabled);
    assert_eq!(
        saved.active().unwrap().capture.authorized_hosts,
        ["review.invalid"]
    );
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
    assert!(
        !correlation.gateway_controlled,
        "a host and time window cannot prove a request used this connection"
    );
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

    // Another provider on the parent domain must not inherit this connection.
    service.ai_started("parent", "Codex", "/v1/responses");
    service.ai_selection("parent", "prov-2", "Provider Two", &["test.example".into()]);
    service.ai_finished("parent");
    assert!(service.ai_correlation_view().unwrap().correlations[0]
        .connections
        .is_empty());

    // A local first attempt must not classify the remote retry as loopback.
    service.ai_started("retry", "Codex", "/v1/responses");
    service.ai_selection("retry", "local", "Local", &["127.0.0.1".into()]);
    service.ai_selection("retry", "prov-1", "Provider One", &[]);
    let response = client
        .get(format!(
            "http://ai.test.example:{}/retry",
            origin.addr.port()
        ))
        .send()
        .await
        .unwrap();
    assert_eq!(response.text().await.unwrap(), "ai-origin-ok");
    service.ai_finished("retry");
    let retry = &service.ai_correlation_view().unwrap().correlations[0];
    assert!(!retry.gateway_controlled && !retry.local_bypass);
    assert!(!retry.connections.is_empty());
    assert_eq!(retry.provider_hosts, ["ai.test.example"]);

    // A reported destination takes precedence over a stale per-provider route.
    service.ai_started("retry-local", "Codex", "/v1/responses");
    service.ai_selection("retry-local", "other", "Other", &["ai.test.example".into()]);
    service.ai_selection(
        "retry-local",
        "prov-1",
        "Provider One",
        &["127.0.0.1".into()],
    );
    service.ai_finished("retry-local");
    let local_retry = &service.ai_correlation_view().unwrap().correlations[0];
    assert!(local_retry.local_bypass && local_retry.connections.is_empty());

    service.ai_started("unknown-host", "Codex", "/v1/responses");
    service.ai_selection("unknown-host", "other", "Other", &[]);
    service.ai_finished("unknown-host");
    let unknown = &service.ai_correlation_view().unwrap().correlations[0];
    assert!(!unknown.gateway_controlled && !unknown.local_bypass);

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
        reject: Default::default(),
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
    let origin = spawn_http_origin("").await;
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
    profile.runtime.probe_target = origin.addr.to_string();
    service.save_profile(profile).await.unwrap();
    let probe = service.probe_node(&node_id).await.unwrap();
    assert!(probe.available, "{probe:?}");
    assert!(probe.target.starts_with("http://127.0.0.1:"));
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
    assert!(probe.target.starts_with("http://127.0.0.1:"));
}

#[tokio::test]
async fn smart_app_policy_directs_domestic_and_proxies_foreign() {
    let dir = temp_dir("smart");
    let fake = FakeSetup::new(clean_snapshot());
    let (service, peer) = service_with_peer(&dir, fake.clone());
    peer.select(&dir, "app_smart");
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
async fn app_connect_handshake_without_payload_is_not_success() {
    let dir = temp_dir("app-evidence");
    let fake = FakeSetup::new(clean_snapshot());
    let (service, peer) = service_with_peer(&dir, fake.clone());
    peer.select(&dir, "empty");
    let echo = spawn_echo().await;
    service
        .save_profile(Profile {
            app_policies: vec![app_policy("empty", "空连接", AppPolicyMode::Direct, None)],
            ..Profile::default()
        })
        .await
        .unwrap();
    service.set_connected(true, false).await.unwrap();
    let apps = service.apps_view().await.unwrap();
    let listen = apps.policies[0].listen.as_ref().unwrap().parse().unwrap();
    echo_via(listen, "127.0.0.1", echo.addr.port(), b"")
        .await
        .unwrap();
    let apps = service.apps_view().await.unwrap();
    service.set_connected(false, false).await.unwrap();
    drop(service);
    std::fs::remove_dir_all(&dir).unwrap();
    let policy = &apps.policies[0];
    let latest = policy.last_connection.as_ref().unwrap();
    assert!(matches!(latest.status.as_str(), "active" | "closed"));
    assert_eq!((latest.upload_bytes, latest.download_bytes), (0, 0));
    assert!(policy.last_success.is_none());
}

#[tokio::test]
async fn app_evidence_codex_node_proxy_is_scoped_and_consistent_online_and_offline() {
    let dir = temp_dir("app-env-codex");
    let service = open_service(
        &dir,
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let mut codex = app_policy("codex", "ChatGPT", AppPolicyMode::Direct, None);
    codex.identity_key = "bundle:com.openai.codex".into();
    let mut other = app_policy("other", "Codex", AppPolicyMode::Direct, None);
    other.identity_key = "bundle:com.openai.codex.other".into();
    service
        .save_profile(Profile {
            app_policies: vec![codex, other],
            ..Profile::default()
        })
        .await
        .unwrap();

    let mut samples = Vec::new();
    for online in [false, true] {
        if online {
            service.set_connected(true, false).await.unwrap();
        }
        for policy in service.apps_view().await.unwrap().policies {
            let exported = service.app_launch_env(&policy.id).unwrap();
            samples.push((policy, exported, online));
        }
    }
    service.set_connected(false, false).await.unwrap();
    drop(service);
    std::fs::remove_dir_all(&dir).unwrap();
    assert_eq!(samples.len(), 4);
    for (policy, exported, online) in samples {
        assert_eq!(policy.listen.is_some(), online);
        assert_eq!(policy.launch_env.as_deref(), Some(exported.as_str()));
        let endpoint = policy.listen.or(policy.planned_listen).unwrap();
        assert!(exported.contains(&format!("HTTPS_PROXY=http://{endpoint} ")));
        assert_eq!(
            exported
                .split_whitespace()
                .filter(|item| item.starts_with("NODE_USE_ENV_PROXY="))
                .collect::<Vec<_>>(),
            if policy.id == "codex" {
                vec!["NODE_USE_ENV_PROXY=1"]
            } else {
                vec![]
            }
        );
    }
}

#[tokio::test]
async fn app_launch_env_follows_the_actual_mixed_port_across_reconnects() {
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
    assert_eq!(Some(listen), service.runtime().status().await.listen);
    assert_eq!(
        listen.port().to_string(),
        port_of(&service.app_launch_env("app_stable").unwrap())
    );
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
        service.apps_view().await.unwrap().policies[0].listen,
        service
            .runtime()
            .status()
            .await
            .listen
            .map(|addr| addr.to_string())
    );
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn restart_app_requires_enabled_policy_and_resolvable_executable() {
    let dir = temp_dir("restart-app-errors");
    let service = open_service(
        &dir,
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let mut by_name = app_policy("by_name", "Demo", AppPolicyMode::Direct, None);
    by_name.identity_key = "name:demo".into();
    let mut disabled = app_policy("disabled", "Disabled", AppPolicyMode::Direct, None);
    disabled.identity_key = "path:/usr/bin/demo".into();
    disabled.enabled = false;
    let mut missing_exe = app_policy("path_app", "Path App", AppPolicyMode::Direct, None);
    missing_exe.identity_key = format!(
        "path:{}",
        std::env::temp_dir()
            .join("muxlayer-restart-missing-binary")
            .display()
    );
    service
        .save_profile(Profile {
            app_policies: vec![by_name, disabled, missing_exe],
            ..Profile::default()
        })
        .await
        .unwrap();

    assert_eq!(
        service.restart_app("missing").await.unwrap_err().code,
        "app_policy_missing"
    );
    assert_eq!(
        service.restart_app("disabled").await.unwrap_err().code,
        "app_policy_missing"
    );
    assert_eq!(
        service.restart_app("by_name").await.unwrap_err().code,
        "app_restart_unsupported"
    );
    assert_eq!(
        service.restart_app("path_app").await.unwrap_err().code,
        "app_ingress_unavailable"
    );
    service.set_connected(true, false).await.unwrap();
    let missing_binary = service.restart_app("path_app").await.unwrap_err();
    service.set_connected(false, false).await.unwrap();
    assert_eq!(missing_binary.code, "app_restart_failed");
    assert!(
        missing_binary.message.contains("应用可执行文件不存在"),
        "unexpected error: {missing_binary:?}"
    );

    drop(service);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[tokio::test]
async fn manual_shadowsocks_upsert_validates_generated_secret_reference() {
    let dir = temp_dir("manual-ss");
    let secrets = Arc::new(MemorySecretStore::default());
    let service = open_service(&dir, secrets.clone(), FakeSetup::new(clean_snapshot()));
    let node = ProxyNode {
        protocol: ProxyProtocol::Shadowsocks,
        method: Some("chacha20-ietf-poly1305".to_owned()),
        ..http_node("", "Manual SS", "127.0.0.1:8388".parse().unwrap())
    };
    let secret = "synthetic-manual-node-secret";
    let saved = service
        .upsert_node(node.clone(), Some(secret.to_owned()))
        .await
        .unwrap();
    let mut stored = saved.active().unwrap().nodes[0].clone();
    let reference = stored.secret_ref.clone().unwrap();
    assert_eq!(reference, format!("node/{}", stored.id));
    assert!(secrets.get(&reference).unwrap() == secret);
    assert!(!serde_json::to_string(&saved).unwrap().contains(secret));

    let duplicate = service
        .upsert_node(node, Some("other".to_owned()))
        .await
        .unwrap_err();
    assert_eq!(duplicate.code, "node_duplicate");
    let empty = service
        .upsert_node(stored.clone(), Some(String::new()))
        .await
        .unwrap_err();
    assert_eq!(empty.code, "secret_empty");
    stored.label = "Renamed SS".to_owned();
    service.upsert_node(stored.clone(), None).await.unwrap();
    for method in [None, Some("x".repeat(65))] {
        stored.method = method;
        assert!(service
            .upsert_node(stored.clone(), Some("invalid".to_owned()))
            .await
            .is_err());
        assert!(secrets.get(&reference).unwrap() == secret);
    }
    drop(service);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn credentialed_node_probe_survives_restart() {
    let dir = temp_dir("authrestart");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets.clone(), fake.clone());
    let origin = spawn_http_origin("").await;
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
    profile.runtime.probe_target = origin.addr.to_string();
    service.save_profile(profile).await.unwrap();
    drop(service);
    let reopened = open_service(&dir, secrets, fake);
    let probe = reopened.probe_node(&node_id).await.unwrap();
    assert!(probe.available, "{probe:?}");
    assert!(probe.target.starts_with("http://127.0.0.1:"));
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
async fn saving_a_zero_port_selects_the_default_instead_of_randomizing() {
    let service = open_service(
        &temp_dir("default-port"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let mut profile = service.get_active_profile().unwrap();
    profile.inbound.mixed_port = 0;
    let saved = service.save_profile(profile).await.unwrap();
    assert_eq!(saved.active().unwrap().inbound.mixed_port, 7890);
}

#[tokio::test]
async fn occupied_proxy_port_uses_a_stable_temporary_address_until_restart() {
    let dir = temp_dir("busy-port");
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, Arc::new(MemorySecretStore::default()), fake.clone());
    let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let wanted = occupied.local_addr().unwrap();
    let mut profile = service.get_active_profile().unwrap();
    profile.inbound.mixed_port = wanted.port();
    profile.inbound.system_proxy = true;
    service.save_profile(profile).await.unwrap();

    let outcome = service.set_connected(true, true).await.unwrap();
    let temporary = outcome.status.listen.unwrap();
    assert!(temporary.ip().is_loopback());
    assert_ne!(temporary, wanted);
    assert_eq!(fake.snapshot().web.port, temporary.port());
    let mut saved = service.get_active_profile().unwrap();
    assert_eq!(saved.inbound.mixed_port, wanted.port());
    saved.name = "renamed".to_owned();
    service.save_profile(saved).await.unwrap();
    assert_eq!(service.runtime().status().await.listen, Some(temporary));
    service.set_connected(false, false).await.unwrap();
    drop(occupied);
    let restarted = service.set_connected(true, true).await.unwrap();
    assert_eq!(restarted.status.listen, Some(wanted));
    assert_eq!(fake.snapshot().web.port, wanted.port());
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

#[tokio::test]
async fn outline_static_and_config_imports_merge_into_active_profile_without_touching_existing_policies(
) {
    let dir = temp_dir("outline-merge");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets.clone(), fake);

    let mut profile = Profile::default();
    profile.nodes.push(ProxyNode {
        id: "node_existing".to_owned(),
        label: "现有节点".to_owned(),
        protocol: ProxyProtocol::Socks5,
        host: "127.0.0.1".to_owned(),
        port: 1080,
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
        created_at_ms: 1,
        updated_at_ms: 1,
    });
    profile.rules.push(rule(
        "rule_existing",
        RuleKind::DomainSuffix,
        "example.com",
        Target::Direct,
    ));
    profile.app_policies.push(AppPolicy {
        id: "app_existing".to_owned(),
        identity_key: "path:/usr/bin/curl".to_owned(),
        label: "curl".to_owned(),
        mode: AppPolicyMode::Fixed,
        target: Some(Target::Outbound {
            id: "node_existing".to_owned(),
        }),
        rules: Vec::new(),
        route_after_rules: None,
        upload_limit_kbps: None,
        download_limit_kbps: None,
        max_connections: None,
        quota_bytes: None,
        quota_period: None,
        enabled: true,
        created_at_ms: 1,
        updated_at_ms: 1,
    });
    service.save_profile(profile).await.unwrap();

    let key = format!(
        "ss://{}@outline.example:8388/?outline=1#Outline%20Node",
        base64_encode(b"chacha20-ietf-poly1305:first-outline-password")
    );
    let preview = service.import_clash_preview(&key, None, None).unwrap();
    assert!(preview.can_confirm, "{:?}", preview.blocking_issues);
    assert_eq!(preview.detected_format, "outline_access_key");
    assert_eq!(preview.report.source, "outline");
    assert_eq!(preview.profile.id, "default");
    assert_eq!(preview.profile.nodes.len(), 2);
    assert_eq!(preview.profile.rules.len(), 1);
    assert_eq!(preview.profile.app_policies.len(), 1);
    let preview_id = preview.preview_id.clone().unwrap();
    let saved = service.import_clash_confirm(&preview_id).await.unwrap();
    assert_eq!(saved.profiles.len(), 1);
    let active = saved.active().unwrap().clone();
    assert_eq!(active.id, "default");
    assert_eq!(active.nodes.len(), 2);
    assert_eq!(active.rules.len(), 1);
    assert_eq!(active.app_policies.len(), 1);
    assert_eq!(active.nodes[0].id, "node_existing");
    let outline_node = active
        .nodes
        .iter()
        .find(|node| node.label == "Outline Node")
        .unwrap();
    assert_eq!(outline_node.protocol, ProxyProtocol::Shadowsocks);
    assert_eq!(outline_node.source, "outline");
    assert!(outline_node.tags.iter().any(|tag| tag == "Outline"));
    let outline_id = outline_node.id.clone();
    let first_ref = outline_node.secret_ref.clone().unwrap();
    assert_eq!(secrets.get(&first_ref).unwrap(), "first-outline-password");

    // Pin an application to the Outline node.
    let mut bound = active.clone();
    bound.app_policies.push(AppPolicy {
        id: "app_outline".to_owned(),
        identity_key: "path:/opt/outline-test".to_owned(),
        label: "outline-test".to_owned(),
        mode: AppPolicyMode::Fixed,
        target: Some(Target::Outbound {
            id: outline_id.clone(),
        }),
        rules: Vec::new(),
        route_after_rules: None,
        upload_limit_kbps: None,
        download_limit_kbps: None,
        max_connections: None,
        quota_bytes: None,
        quota_period: None,
        enabled: true,
        created_at_ms: 1,
        updated_at_ms: 1,
    });
    service.save_profile(bound).await.unwrap();

    // Re-importing the same endpoint with a rotated password updates the node
    // in place: id and app binding survive; old secret reference is removed.
    let rotated = format!(
        "ss://{}@outline.example:8388/?outline=1#Outline%20Node",
        base64_encode(b"chacha20-ietf-poly1305:second-outline-password")
    );
    let preview2 = service.import_clash_preview(&rotated, None, None).unwrap();
    assert!(preview2.can_confirm, "{:?}", preview2.blocking_issues);
    let saved2 = service
        .import_clash_confirm(preview2.preview_id.as_deref().unwrap())
        .await
        .unwrap();
    let active2 = saved2.active().unwrap().clone();
    assert_eq!(active2.nodes.len(), 2);
    let rotated_node = active2
        .nodes
        .iter()
        .find(|node| node.id == outline_id)
        .unwrap();
    let second_ref = rotated_node.secret_ref.clone().unwrap();
    assert_ne!(second_ref, first_ref);
    assert_eq!(secrets.get(&second_ref).unwrap(), "second-outline-password");
    assert!(
        secrets.get(&first_ref).is_err(),
        "rotated secret reference must be cleaned up after commit"
    );
    assert!(matches!(
        &active2.app_policy("app_outline").unwrap().target,
        Some(Target::Outbound { id }) if *id == outline_id
    ));

    // Outline legacy JSON config import merges too.
    let json = r#"{"server":"outline-json.example","server_port":8389,"password":"json-password","method":"aes-256-gcm"}"#;
    let preview3 = service
        .import_clash_preview(json, Some("JSON 节点".to_owned()), None)
        .unwrap();
    assert!(preview3.can_confirm, "{:?}", preview3.blocking_issues);
    assert_eq!(preview3.detected_format, "outline_json");
    let saved3 = service
        .import_clash_confirm(preview3.preview_id.as_deref().unwrap())
        .await
        .unwrap();
    let active3 = saved3.active().unwrap().clone();
    assert_eq!(active3.nodes.len(), 3);
    assert_eq!(active3.rules.len(), 1);
    assert_eq!(active3.app_policies.len(), 2);
    let json_node = active3
        .nodes
        .iter()
        .find(|node| node.host == "outline-json.example")
        .unwrap();
    assert_eq!(json_node.label, "JSON 节点");
    assert_eq!(json_node.method.as_deref(), Some("aes-256-gcm"));

    // Unsupported Outline transports are rejected explicitly and leave the
    // active profile untouched.
    let websocket = r#"
transport:
  $type: tcpudp
  tcp:
    $type: shadowsocks
    endpoint:
      $type: websocket
      url: wss://example.com/SECRET_PATH/tcp
    cipher: chacha20-ietf-poly1305
    secret: SS_SECRET
"#;
    let error = service
        .import_clash_preview(websocket, None, None)
        .unwrap_err();
    assert!(error.message.contains("websocket"), "{error:?}");
    assert_eq!(
        service.get_active_profile().unwrap().nodes.len(),
        3,
        "failed import must not mutate the profile"
    );
}

async fn curl_via_proxy(listen: SocketAddr, url: &str, max_time: &str) -> std::process::Output {
    tokio::process::Command::new("/usr/bin/curl")
        .args(["-sS", "--max-time", max_time, url])
        .env_clear()
        .env("PATH", "/usr/bin:/bin:/usr/sbin:/sbin")
        .env("HTTP_PROXY", format!("http://{listen}"))
        .env("HTTPS_PROXY", format!("http://{listen}"))
        .env("http_proxy", format!("http://{listen}"))
        .env("https_proxy", format!("http://{listen}"))
        .env("NO_PROXY", "")
        .env("no_proxy", "")
        .output()
        .await
        .expect("spawn curl")
}

#[tokio::test]
#[ignore = "requires MUX_OUTLINE_KEY_FILE pointing at a real Outline Access Key"]
async fn live_outline_static_key_app_ingress_exit_ip_probe_and_observability() {
    let key_path = std::env::var("MUX_OUTLINE_KEY_FILE")
        .expect("MUX_OUTLINE_KEY_FILE is required for live Outline checks");
    let key = std::fs::read_to_string(&key_path)
        .expect("read local access key file")
        .trim()
        .to_owned();
    let dir = temp_dir("outline-live");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets.clone(), fake);

    let preview = service.import_clash_preview(&key, None, None).unwrap();
    assert!(preview.can_confirm, "{:?}", preview.blocking_issues);
    assert_eq!(preview.detected_format, "outline_access_key");
    let saved = service
        .import_clash_confirm(preview.preview_id.as_deref().unwrap())
        .await
        .unwrap();
    let active = saved.active().unwrap().clone();
    let node = active.nodes[0].clone();
    assert_eq!(node.source, "outline");
    assert_eq!(node.protocol, ProxyProtocol::Shadowsocks);
    let secret_ref = node.secret_ref.clone().unwrap();
    assert!(!secrets.get(&secret_ref).unwrap().is_empty());

    let mut profile = active;
    profile.inbound.system_proxy = false;
    profile.runtime.probe_target = "example.com:80".to_owned();
    profile.app_policies = vec![
        app_policy(
            "app_outline",
            "Outline App",
            AppPolicyMode::Fixed,
            Some(Target::Outbound {
                id: node.id.clone(),
            }),
        ),
        app_policy("app_direct", "Direct App", AppPolicyMode::Direct, None),
        app_policy("app_block", "Blocked App", AppPolicyMode::Block, None),
    ];
    service.save_profile(profile).await.unwrap();

    let probe = service.probe_node(&node.id).await.unwrap();
    eprintln!(
        "probe available={} handshake={:?} latency_ms={:?} detail={}",
        probe.available, probe.handshake, probe.latency_ms, probe.detail
    );
    assert!(probe.available, "Outline probe failed: {}", probe.detail);

    let outcome = service.set_connected(true, false).await.unwrap();
    assert_eq!(
        outcome.status.state,
        meshvia_gateway::runtime::GatewayState::Running
    );
    let listen = outcome.status.listen.unwrap();
    async fn route_curl(service: &NetworkService, id: &str) {
        let mut profile = service.get_active_profile().unwrap();
        for policy in &mut profile.app_policies {
            policy.identity_key = if policy.id == id {
                "path:/usr/bin/curl".into()
            } else {
                format!("bundle:com.example.{}", policy.id)
            };
        }
        service.save_profile(profile).await.unwrap();
    }
    route_curl(&service, "app_direct").await;
    let lookup_before = service.dns_lookup("example.com").await;
    eprintln!("dns lookup before direct: {lookup_before:?}");
    let direct_example = curl_via_proxy(listen, "https://example.com/", "15").await;
    eprintln!(
        "direct example status={:?} stderr={} body_len={}",
        direct_example.status.code(),
        String::from_utf8_lossy(&direct_example.stderr),
        direct_example.stdout.len()
    );
    let conns_after = service.connections_view().await;
    for conn in conns_after.gateway.connections.iter().rev().take(5) {
        eprintln!(
            "gw conn app={:?} target={}:{} status={:?} kind={:?} failure={:?}",
            conn.app_policy_id,
            conn.target_host,
            conn.target_port,
            conn.status,
            conn.outbound_kind,
            conn.failure
        );
    }
    for failure in conns_after.gateway.failures.iter().rev().take(3) {
        eprintln!("gw failure {:?}", failure);
    }
    assert!(direct_example.status.success(), "direct example failed");
    assert!(String::from_utf8_lossy(&direct_example.stdout).contains("Example Domain"));
    let direct = curl_via_proxy(listen, "https://ipinfo.io/ip", "15").await;
    eprintln!(
        "direct ipinfo status={:?} stderr={}",
        direct.status.code(),
        String::from_utf8_lossy(&direct.stderr)
    );
    assert!(
        direct.status.success(),
        "direct curl failed: {}",
        String::from_utf8_lossy(&direct.stderr)
    );
    let direct_ip = String::from_utf8_lossy(&direct.stdout).trim().to_owned();
    route_curl(&service, "app_outline").await;
    let outline = curl_via_proxy(listen, "https://ipinfo.io/ip", "20").await;
    assert!(
        outline.status.success(),
        "outline curl failed: {}",
        String::from_utf8_lossy(&outline.stderr)
    );
    let outline_ip = String::from_utf8_lossy(&outline.stdout).trim().to_owned();
    eprintln!("direct_ip={direct_ip} outline_ip={outline_ip}");
    assert!(!outline_ip.is_empty());
    assert_ne!(
        outline_ip, direct_ip,
        "Outline exit IP must differ from direct"
    );
    assert_ne!(
        outline_ip, "188.253.12.30",
        "Outline exit IP must differ from the existing system proxy"
    );

    let example = curl_via_proxy(listen, "https://example.com/", "15").await;
    assert!(
        example.status.success(),
        "outline example failed: {}",
        String::from_utf8_lossy(&example.stderr)
    );
    let body = String::from_utf8_lossy(&example.stdout);
    assert!(
        body.contains("Example Domain"),
        "unexpected example.com body"
    );

    route_curl(&service, "app_block").await;
    let blocked = curl_via_proxy(listen, "https://example.com/", "8").await;
    assert!(
        !blocked.status.success(),
        "blocked ingress must refuse requests"
    );
    eprintln!(
        "blocked stderr={}",
        String::from_utf8_lossy(&blocked.stderr)
    );

    let live_apps = service.apps_view().await.unwrap();
    let policy = live_apps
        .policies
        .iter()
        .find(|policy| policy.id == "app_outline")
        .unwrap();
    let evidence = policy
        .last_success
        .as_ref()
        .expect("Outline app policy must carry real connection evidence");
    eprintln!(
        "app evidence target={}:{} outbound={:?} kind={:?} status={}",
        evidence.target_host,
        evidence.target_port,
        evidence.outbound_label,
        evidence.outbound_kind,
        evidence.status
    );
    assert_eq!(evidence.outbound_kind.as_deref(), Some("shadowsocks"));
    assert_eq!(
        evidence.outbound_label.as_deref(),
        Some(node.label.as_str())
    );
    assert!(matches!(evidence.status.as_str(), "active" | "closed"));
    assert!(policy.last_connection.is_some());

    let connections = service.connections_view().await;
    let controlled: Vec<_> = connections
        .gateway
        .connections
        .iter()
        .filter(|conn| conn.app_policy_id.as_deref() == Some("app_outline"))
        .collect();
    assert!(!controlled.is_empty());
    assert!(controlled
        .iter()
        .all(|conn| conn.outbound_kind.as_deref() == Some("shadowsocks")));
    assert!(connections
        .gateway
        .connections
        .iter()
        .any(|conn| conn.app_policy_id.as_deref() == Some("app_direct")
            && conn.outbound_kind.as_deref() == Some("direct")));
    assert!(connections
        .gateway
        .connections
        .iter()
        .any(|conn| conn.app_policy_id.as_deref() == Some("app_block")
            && conn.status.as_str() == "rejected"));

    // Local DNS stays on the host and is not redirected through the proxy.
    let lookup = service.dns_lookup("example.com").await.unwrap();
    assert!(!lookup.addresses.is_empty());

    let outcome = service.set_connected(false, false).await.unwrap();
    assert_eq!(
        outcome.status.state,
        meshvia_gateway::runtime::GatewayState::Disabled
    );
}

#[tokio::test]
#[ignore = "requires outbound internet to httpbin.org for real HTTPS dynamic config fetch"]
async fn live_outline_dynamic_ssconf_https_import_refresh_and_failure_preserves_last_good() {
    let dir = temp_dir("outline-dynamic-live");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets.clone(), fake);

    let payload = r#"{"server":"outline-dynamic.example","server_port":8388,"password":"dynamic-test-password","method":"chacha20-ietf-poly1305"}"#;
    let encoded = base64::engine::general_purpose::STANDARD.encode(payload.as_bytes());
    let key = format!("ssconf://httpbin.org/base64/{encoded}#Dynamic%20Key");

    let preview = service
        .outline_preview_new(&key, None)
        .await
        .expect("real HTTPS dynamic Outline fetch must succeed");
    assert!(preview.can_confirm, "{:?}", preview.blocking_issues);
    assert_eq!(preview.summary.name, "Dynamic Key");
    assert_eq!(preview.summary.source_label, "Outline · httpbin.org");
    assert_eq!(preview.summary.added, 1);
    let saved = service
        .subscription_confirm(&preview.plan_id)
        .await
        .unwrap();
    let active = saved.active().unwrap().clone();
    assert_eq!(active.nodes.len(), 1);
    let node = active.nodes[0].clone();
    assert_eq!(node.label, "Dynamic Key");
    assert_eq!(node.host, "outline-dynamic.example");
    assert_eq!(node.source, "outline");
    assert_eq!(
        active.subscriptions[0].kind,
        muxlayer_network::config::SubscriptionKind::OutlineDynamic
    );
    let url_ref = active.subscriptions[0].url_ref.clone();
    let stored_url = secrets.get(&url_ref).unwrap();
    assert!(stored_url.starts_with("https://httpbin.org/base64/"));
    assert!(!stored_url.contains("ssconf://"));
    let node_secret_ref = node.secret_ref.clone().unwrap();
    assert_eq!(
        secrets.get(&node_secret_ref).unwrap(),
        "dynamic-test-password"
    );
    assert!(!format!("{preview:?}").contains("dynamic-test-password"));
    assert!(!format!("{saved:?}").contains("dynamic-test-password"));

    // Refreshing the same hosted config is a no-op with real HTTPS fetch.
    let refresh = service
        .subscription_preview_refresh(&active.subscriptions[0].id)
        .await
        .expect("dynamic refresh must fetch over HTTPS");
    assert!(refresh.can_confirm, "{:?}", refresh.blocking_issues);
    assert_eq!(refresh.summary.unchanged, 1);
    assert_eq!(refresh.summary.updated, 0);
    let saved2 = service
        .subscription_confirm(&refresh.plan_id)
        .await
        .unwrap();
    assert_eq!(saved2.active().unwrap().nodes[0].id, node.id);

    // HTTP error on refresh keeps the last good node and secret untouched.
    secrets
        .set(&url_ref, "https://httpbin.org/status/500")
        .unwrap();
    let error = service
        .subscription_preview_refresh(&active.subscriptions[0].id)
        .await
        .unwrap_err();
    assert_eq!(error.code, "outline_http_error");
    let still = service.get_active_profile().unwrap();
    assert_eq!(still.nodes.len(), 1);
    assert_eq!(still.nodes[0].id, node.id);
    assert_eq!(still.nodes[0].host, "outline-dynamic.example");
    assert_eq!(
        secrets.get(&node_secret_ref).unwrap(),
        "dynamic-test-password"
    );

    // A plain HTTPS URL hosting Outline JSON also routes to the Outline dynamic flow.
    let payload2 = r#"{"server":"outline-plain.example","server_port":8443,"password":"plain-url-password","method":"aes-256-gcm"}"#;
    let encoded2 = base64::engine::general_purpose::STANDARD.encode(payload2.as_bytes());
    let plain = service
        .subscription_preview_new(
            &format!("https://httpbin.org/base64/{encoded2}"),
            Some("Plain HTTPS Outline".to_owned()),
        )
        .await
        .expect("plain HTTPS Outline config must be detected");
    assert!(plain.can_confirm, "{:?}", plain.blocking_issues);
    assert_eq!(plain.summary.name, "Plain HTTPS Outline");
    let saved3 = service.subscription_confirm(&plain.plan_id).await.unwrap();
    let active3 = saved3.active().unwrap().clone();
    assert_eq!(active3.nodes.len(), 2);
    assert!(active3
        .nodes
        .iter()
        .any(|node| node.host == "outline-plain.example" && node.source == "outline"));
    assert_eq!(
        active3
            .subscriptions
            .iter()
            .filter(|sub| sub.kind == muxlayer_network::config::SubscriptionKind::OutlineDynamic)
            .count(),
        2
    );
}

async fn open_socks5_udp_association(proxy: SocketAddr) -> (TcpStream, SocketAddr) {
    let mut client = TcpStream::connect(proxy).await.unwrap();
    client.write_all(&[5, 1, 0]).await.unwrap();
    let mut greeting = [0u8; 2];
    client.read_exact(&mut greeting).await.unwrap();
    assert_eq!(greeting, [5, 0]);
    client
        .write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0])
        .await
        .unwrap();
    let mut header = [0u8; 4];
    client.read_exact(&mut header).await.unwrap();
    assert_eq!(header[0], 5);
    assert_eq!(header[1], 0);
    let ip = match header[3] {
        1 => {
            let mut octets = [0u8; 4];
            client.read_exact(&mut octets).await.unwrap();
            std::net::IpAddr::V4(std::net::Ipv4Addr::from(octets))
        }
        4 => {
            let mut octets = [0u8; 16];
            client.read_exact(&mut octets).await.unwrap();
            std::net::IpAddr::V6(std::net::Ipv6Addr::from(octets))
        }
        other => panic!("unexpected reply address type {other}"),
    };
    let mut port = [0u8; 2];
    client.read_exact(&mut port).await.unwrap();
    let relay = SocketAddr::new(ip, u16::from_be_bytes(port));
    let relay = if relay.ip().is_unspecified() {
        SocketAddr::new(proxy.ip(), relay.port())
    } else {
        relay
    };
    (client, relay)
}

#[tokio::test]
#[ignore = "requires MUX_OUTLINE_KEY_FILE pointing at a real Outline Access Key"]
async fn live_outline_gateway_socks5_udp_dns_round_trip() {
    let key_path = std::env::var("MUX_OUTLINE_KEY_FILE")
        .expect("MUX_OUTLINE_KEY_FILE is required for live Outline checks");
    let key = std::fs::read_to_string(&key_path)
        .expect("read local access key file")
        .trim()
        .to_owned();
    let dir = temp_dir("outline-udp");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets, fake);
    let preview = service.import_clash_preview(&key, None, None).unwrap();
    let saved = service
        .import_clash_confirm(preview.preview_id.as_deref().unwrap())
        .await
        .unwrap();
    let mut profile = saved.active().unwrap().clone();
    let node = profile.nodes[0].clone();
    profile.inbound.system_proxy = false;
    profile.runtime.default_target = Target::Outbound {
        id: node.id.clone(),
    };
    service.save_profile(profile).await.unwrap();
    let outcome = service.set_connected(true, false).await.unwrap();
    let listen: SocketAddr = outcome.status.listen.unwrap();
    let (_control, relay) = open_socks5_udp_association(listen).await;
    let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let dns_query: Vec<u8> = vec![
        0x4d, 0x55, 0x01, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x07, b'e', b'x',
        b'a', b'm', b'p', b'l', b'e', 0x03, b'c', b'o', b'm', 0x00, 0x00, 0x01, 0x00, 0x01,
    ];
    let mut datagram = vec![0u8, 0, 0, 1, 1, 1, 1, 1, 0, 53];
    datagram.extend_from_slice(&dns_query);
    client.send_to(&datagram, relay).await.unwrap();
    let mut buffer = vec![0u8; 2048];
    let (read, _) = tokio::time::timeout(Duration::from_secs(10), client.recv_from(&mut buffer))
        .await
        .expect("UDP relay through Outline must answer within 10s")
        .unwrap();
    assert_eq!(&buffer[..3], &[0, 0, 0]);
    assert_eq!(buffer[3], 1);
    let source_port = u16::from_be_bytes([buffer[8], buffer[9]]);
    assert_eq!(source_port, 53);
    let payload = &buffer[10..read];
    eprintln!(
        "gateway socks5 udp through Outline: bytes={} dns_id={:02x}{:02x} answers={}",
        payload.len(),
        payload[0],
        payload[1],
        u16::from_be_bytes([payload[6], payload[7]])
    );
    assert_eq!(&payload[..2], &[0x4d, 0x55]);
    assert!(u16::from_be_bytes([payload[6], payload[7]]) > 0);
    let live_apps = service.apps_view().await.unwrap();
    assert!(live_apps.policies.is_empty());
    let _ = service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
#[ignore = "requires MUX_OUTLINE_KEY_FILE pointing at a real Outline Access Key"]
async fn live_outline_wrong_password_fails_without_direct_fallback() {
    let key_path = std::env::var("MUX_OUTLINE_KEY_FILE")
        .expect("MUX_OUTLINE_KEY_FILE is required for live Outline checks");
    let key = std::fs::read_to_string(&key_path)
        .expect("read local access key file")
        .trim()
        .to_owned();
    let parts = muxlayer_network::outline::parse_ss_access_key(&key).unwrap();
    let dir = temp_dir("outline-bad-auth");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets.clone(), fake);
    let secret_ref = "node/bad_outline".to_owned();
    secrets
        .set(&secret_ref, "definitely-wrong-password")
        .unwrap();
    let node = ProxyNode {
        id: "node_bad_outline".to_owned(),
        label: "Outline 错误密码".to_owned(),
        protocol: ProxyProtocol::Shadowsocks,
        host: parts.host,
        port: parts.port,
        method: Some(parts.method),
        secret_ref: Some(secret_ref),
        tls_sni: None,
        tls_insecure: false,
        credential_fingerprint: None,
        enabled: true,
        favorite: false,
        tags: vec!["Outline".to_owned()],
        subscription_id: None,
        source: "outline".to_owned(),
        created_at_ms: 1,
        updated_at_ms: 1,
    };
    let mut profile = Profile::default();
    profile.runtime.probe_target = "example.com:80".to_owned();
    profile.inbound.system_proxy = false;
    profile.nodes.push(node.clone());
    profile.app_policies.push(app_policy(
        "app_bad_outline",
        "Bad Outline App",
        AppPolicyMode::Fixed,
        Some(Target::Outbound {
            id: node.id.clone(),
        }),
    ));
    profile.app_policies[0].identity_key = "path:/usr/bin/curl".into();
    service.save_profile(profile).await.unwrap();
    let probe = service.probe_node(&node.id).await.unwrap();
    eprintln!(
        "wrong-password probe available={} handshake={:?} detail={}",
        probe.available, probe.handshake, probe.detail
    );
    assert!(!probe.available);
    let outcome = service.set_connected(true, false).await.unwrap();
    assert_eq!(
        outcome.status.state,
        meshvia_gateway::runtime::GatewayState::Running
    );
    let apps = service.apps_view().await.unwrap();
    let listen: SocketAddr = apps
        .policies
        .iter()
        .find(|policy| policy.id == "app_bad_outline")
        .and_then(|policy| policy.listen.clone())
        .unwrap()
        .parse()
        .unwrap();
    let result = curl_via_proxy(listen, "https://example.com/", "12").await;
    eprintln!(
        "wrong-password curl success={} stderr={}",
        result.status.success(),
        String::from_utf8_lossy(&result.stderr)
    );
    assert!(
        !result.status.success(),
        "wrong credentials must fail instead of falling back to DIRECT"
    );
    assert!(
        !String::from_utf8_lossy(&result.stdout).contains("Example Domain"),
        "no content may be returned via an unauthorized direct path"
    );
    let live_apps = service.apps_view().await.unwrap();
    let policy = live_apps
        .policies
        .iter()
        .find(|policy| policy.id == "app_bad_outline")
        .unwrap();
    let evidence = policy
        .last_connection
        .as_ref()
        .expect("failed policy attempt must be observable");
    eprintln!(
        "wrong-password evidence status={} kind={:?} failure={:?}",
        evidence.status, evidence.outbound_kind, evidence.failure_category
    );
    assert_eq!(evidence.outbound_kind.as_deref(), Some("shadowsocks"));
    assert!(
        matches!(evidence.status.as_str(), "failed" | "connecting" | "active"),
        "a failed request must never be recorded as a successful verification: {}",
        evidence.status
    );
    assert!(
        evidence.failure_category.is_some() || evidence.status == "active",
        "failed attempts should carry a failure reason once settled"
    );
    let connections = service.connections_view().await;
    assert!(connections.gateway.connections.iter().all(|conn| {
        conn.app_policy_id.as_deref() != Some("app_bad_outline")
            || conn.outbound_kind.as_deref() == Some("shadowsocks")
    }));
    let _ = service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn subscription_refresh_and_node_switch_hot_apply_while_gateway_is_running() {
    let dir = temp_dir("hot-reload");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets.clone(), fake);
    let echo = spawn_echo().await;
    let proxy_a = spawn_http_proxy_with_mapping(false).await;
    let proxy_b = spawn_http_proxy_with_mapping(false).await;
    let payload = |label: &str, port: u16| {
        format!(
            "proxies:\n  - name: \"{label}\"\n    type: http\n    server: 127.0.0.1\n    port: {port}\nproxy-groups:\n  - name: auto\n    type: select\n    proxies:\n      - {label}\nrules:\n  - MATCH,auto\n"
        )
    };
    let server = spawn_subscription_server(&payload("订阅出口A", proxy_a.addr.port())).await;
    let url = format!("http://{}/sub?token=secret", server.addr);
    let preview = service
        .subscription_preview_new(&url, Some("热更新订阅".to_owned()))
        .await
        .unwrap();
    assert!(preview.can_confirm, "{:?}", preview.blocking_issues);
    let saved = service
        .subscription_confirm(&preview.plan_id)
        .await
        .unwrap();
    let active = saved.active().unwrap().clone();
    let node_id = active.nodes[0].id.clone();
    let subscription_id = active.subscriptions[0].id.clone();
    let mut profile = active;
    profile.runtime.mode = muxlayer_network::config::RuntimeMode::Global;
    profile.runtime.default_target = Target::Outbound {
        id: node_id.clone(),
    };
    profile.runtime.probe_target = format!("127.0.0.1:{}", echo.addr.port());
    service.save_profile(profile).await.unwrap();
    service.set_connected(true, false).await.unwrap();
    let listen = service.runtime().status().await.listen.unwrap();
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"before-refresh")
            .await
            .unwrap(),
        b"before-refresh"
    );
    let hits_a = proxy_a.hits.load(Ordering::SeqCst);
    assert_eq!(hits_a, 1, "initial flow must use the old subscription node");

    // Keep a long-lived tunnel open across subscription refresh and node switch.
    let mut old_stream = TcpStream::connect(listen).await.unwrap();
    let authority = format!("127.0.0.1:{}", echo.addr.port());
    old_stream
        .write_all(format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && head.len() < 4096 {
        old_stream.read_exact(&mut byte).await.unwrap();
        head.push(byte[0]);
    }
    assert!(String::from_utf8_lossy(&head).starts_with("HTTP/1.1 200"));
    old_stream.write_all(b"old-before").await.unwrap();
    let mut echoed = [0u8; 10];
    old_stream.read_exact(&mut echoed).await.unwrap();
    assert_eq!(&echoed, b"old-before");
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), hits_a + 1);

    // Refresh: rename the existing node (same natural key) and add a second
    // node pointing at proxy B, without restarting the running gateway.
    *server.payload.lock().unwrap() = format!(
        "proxies:\n  - name: \"订阅出口A改名\"\n    type: http\n    server: 127.0.0.1\n    port: {}\n  - name: \"新增出口B\"\n    type: http\n    server: 127.0.0.1\n    port: {}\nproxy-groups:\n  - name: auto\n    type: select\n    proxies:\n      - 订阅出口A改名\n      - 新增出口B\nrules:\n  - MATCH,auto\n",
        proxy_a.addr.port(),
        proxy_b.addr.port()
    );
    let refresh = service
        .subscription_preview_refresh(&subscription_id)
        .await
        .unwrap();
    assert!(refresh.can_confirm, "{:?}", refresh.blocking_issues);
    assert_eq!(refresh.summary.added, 1);
    assert_eq!(refresh.summary.updated, 1);
    let refreshed = service
        .subscription_confirm(&refresh.plan_id)
        .await
        .unwrap();
    let refreshed_active = refreshed.active().unwrap().clone();
    assert_eq!(refreshed_active.nodes.len(), 2);
    assert_eq!(refreshed_active.nodes[0].id, node_id);
    assert_eq!(refreshed_active.nodes[0].label, "订阅出口A改名");
    let new_node_id = refreshed_active.nodes[1].id.clone();
    let status = service.runtime().status().await;
    assert_eq!(
        status.state,
        meshvia_gateway::runtime::GatewayState::Running
    );
    assert_eq!(
        status.listen,
        Some(listen),
        "hot reload must reuse the running listener"
    );

    // Old established flow keeps its original outbound.
    old_stream.write_all(b"old-after").await.unwrap();
    let mut echoed = [0u8; 9];
    old_stream.read_exact(&mut echoed).await.unwrap();
    assert_eq!(&echoed, b"old-after");
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), hits_a + 1);

    // New connections observe the refreshed node label/policy without restart.
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"after-refresh")
            .await
            .unwrap(),
        b"after-refresh"
    );
    assert_eq!(
        proxy_a.hits.load(Ordering::SeqCst),
        hits_a + 2,
        "new connection after refresh still uses the (renamed) retained node"
    );
    let snapshot = service.runtime().connections();
    assert!(
        snapshot.connections.iter().any(|connection| {
            connection.target_port == echo.addr.port()
                && connection.outbound_label.as_deref() == Some("订阅出口A改名")
        }),
        "new connection must be recorded on the refreshed node label"
    );

    // Hot-switch the default exit to the newly added subscription node.
    let mut switched = refreshed_active.clone();
    switched.runtime.default_target = Target::Outbound {
        id: new_node_id.clone(),
    };
    service.save_profile(switched).await.unwrap();
    let status = service.runtime().status().await;
    assert_eq!(
        status.state,
        meshvia_gateway::runtime::GatewayState::Running
    );
    assert_eq!(
        status.listen,
        Some(listen),
        "node switch must reuse the running listener"
    );
    old_stream.write_all(b"old-still").await.unwrap();
    let mut echoed = [0u8; 9];
    old_stream.read_exact(&mut echoed).await.unwrap();
    assert_eq!(&echoed, b"old-still");
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), hits_a + 2);
    let hits_b_before = proxy_b.hits.load(Ordering::SeqCst);
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"after-switch")
            .await
            .unwrap(),
        b"after-switch"
    );
    assert_eq!(proxy_b.hits.load(Ordering::SeqCst), hits_b_before + 1);
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), hits_a + 2);
    assert!(service
        .runtime()
        .connections()
        .connections
        .iter()
        .any(|connection| {
            connection.target_port == echo.addr.port()
                && connection.outbound_label.as_deref() == Some("新增出口B")
        }));

    // A failing refresh must leave the previous runtime and config untouched.
    *server.payload.lock().unwrap() = payload("另一个节点", proxy_a.addr.port());
    let refused = service
        .subscription_preview_refresh(&subscription_id)
        .await
        .unwrap();
    assert!(!refused.can_confirm);
    assert!(refused
        .blocking_issues
        .iter()
        .any(|issue| issue.code == "removed_node_referenced"));
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"still-good")
            .await
            .unwrap(),
        b"still-good"
    );
    assert_eq!(proxy_b.hits.load(Ordering::SeqCst), hits_b_before + 2);
    assert_eq!(service.get_active_profile().unwrap().nodes.len(), 2);
    drop(old_stream);
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn clash_subscription_import_hot_applies_without_restarting_gateway() {
    let dir = temp_dir("import-hot");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets.clone(), fake);
    let echo = spawn_echo().await;
    let proxy_a = spawn_http_proxy_with_mapping(false).await;
    let proxy_b = spawn_http_proxy_with_mapping(false).await;
    let mut initial = Profile {
        nodes: vec![http_node("node_old", "旧出口", proxy_a.addr)],
        ..Profile::default()
    };
    initial.runtime.mode = muxlayer_network::config::RuntimeMode::Global;
    initial.runtime.default_target = Target::Outbound {
        id: "node_old".to_owned(),
    };
    service.save_profile(initial).await.unwrap();
    service.set_connected(true, false).await.unwrap();
    let listen = service.runtime().status().await.listen.unwrap();
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"before-import")
            .await
            .unwrap(),
        b"before-import"
    );
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 1);

    let yaml = format!(
        "proxies:\n  - name: \"导入出口\"\n    type: http\n    server: 127.0.0.1\n    port: {}\nproxy-groups:\n  - name: 导入选择\n    type: select\n    proxies:\n      - 导入出口\nrules:\n  - MATCH,导入选择\n",
        proxy_b.addr.port()
    );
    let preview = service
        .import_clash_preview(&yaml, Some("运行中导入".to_owned()), None)
        .unwrap();
    assert!(preview.can_confirm, "{:?}", preview.blocking_issues);
    let saved = service
        .import_clash_confirm(preview.preview_id.as_deref().unwrap())
        .await
        .unwrap();
    let active = saved.active().unwrap();
    assert_eq!(active.name, "运行中导入");
    assert_eq!(active.nodes.len(), 1);
    assert_eq!(active.nodes[0].port, proxy_b.addr.port());
    let status = service.runtime().status().await;
    assert_eq!(
        status.state,
        meshvia_gateway::runtime::GatewayState::Running
    );
    assert_eq!(
        status.listen,
        Some(listen),
        "import must reuse the running listener without restarting"
    );
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"after-import")
            .await
            .unwrap(),
        b"after-import"
    );
    assert_eq!(proxy_b.hits.load(Ordering::SeqCst), 1);
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 1);
    assert!(service
        .runtime()
        .connections()
        .connections
        .iter()
        .any(|connection| {
            connection.target_port == echo.addr.port()
                && connection.outbound_label.as_deref() == Some("导入出口")
        }));
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn first_launch_requests_smart_takeover_and_respects_existing_opt_out() {
    let dir = temp_dir("first-launch").join("network");
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, Arc::new(MemorySecretStore::default()), fake.clone());
    assert_eq!(
        service.get_active_profile().unwrap().inbound.mixed_port,
        7890
    );
    service.start_background().await;
    let status = service.runtime().status().await;
    assert!(
        status.listen.is_some(),
        "new install needs a local listener"
    );
    let address: SocketAddr = status.listen.unwrap().to_string().parse().unwrap();
    assert!(address.ip().is_loopback());
    assert_ne!(address.port(), 0);
    assert_eq!(fake.snapshot(), clean_snapshot());
    let fresh = service.get_active_profile().unwrap();
    assert!(fresh.inbound.auto_connect && fresh.inbound.transparent_enabled);
    assert_eq!(
        serde_json::to_value(fresh.runtime).unwrap()["fallback_direct"],
        false
    );
    service.stop_background();
    service.set_connected(false, false).await.unwrap();
    let mut opted_out = Profile::default();
    opted_out.inbound.auto_connect = false;
    opted_out.inbound.local_on_launch = false;
    service.save_profile(opted_out).await.unwrap();
    drop(service);
    let existing = open_service(&dir, Arc::new(MemorySecretStore::default()), fake);
    existing.start_background().await;
    assert!(existing.runtime().status().await.listen.is_none());
    existing.stop_background();
}

#[tokio::test]
async fn first_launch_manual_node_changes_live_default_but_not_lan_or_block() {
    let dir = temp_dir("manual-first").join("network");
    let service = open_service(
        &dir,
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let echo = spawn_echo().await;
    let proxy = spawn_http_proxy_with_mapping(false).await;
    let mut p = service.get_active_profile().unwrap();
    p.rules
        .push(rule("deny", RuleKind::Port, "1", Target::Reject));
    service.save_profile(p).await.unwrap();
    let listen = service
        .connect_local_only()
        .await
        .unwrap()
        .status
        .listen
        .unwrap()
        .to_string()
        .parse()
        .unwrap();
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"lan")
            .await
            .unwrap(),
        b"lan"
    );
    assert!(echo_via(listen, "127.0.0.1", 1, b"x").await.is_err());
    service
        .upsert_node(http_node("", "local", proxy.addr), None)
        .await
        .unwrap();
    let profile = service.get_active_profile().unwrap();
    let route = service
        .runtime()
        .diagnostic_routes()
        .unwrap()
        .default
        .unwrap();
    assert_eq!(route.outbound.label, profile.nodes[0].label);
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), b"lan")
            .await
            .unwrap(),
        b"lan"
    );
    assert_eq!(proxy.hits.load(Ordering::SeqCst), 0);
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn recovery_single_manual_failure_does_not_change_exit() {
    let service = open_service(
        &temp_dir("recovery-single"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let a = spawn_http_proxy_with_mapping(false).await;
    let b = spawn_http_proxy_with_mapping(false).await;
    let echo = spawn_echo().await;
    let mut p = Profile {
        nodes: vec![
            http_node("node_a", "A", a.addr),
            http_node("node_b", "B", b.addr),
        ],
        ..Default::default()
    };
    muxlayer_network::config::ensure_default_groups(&mut p);
    p.runtime.probe_target = echo.addr.to_string();
    service.save_profile(p).await.unwrap();
    service.connect_local_only().await.unwrap();
    drop(a);
    tokio::task::yield_now().await;
    assert!(!service.probe_node("node_a").await.unwrap().available);
    assert_eq!(
        service
            .runtime()
            .diagnostic_routes()
            .unwrap()
            .default
            .unwrap()
            .outbound
            .label,
        "A"
    );
    let center = serde_json::to_value(service.proxy_center().await.unwrap()).unwrap();
    assert_eq!(center["recovery"]["candidates"], 2);
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn recovery_live_policy_keeps_listener_and_original_mode() {
    use muxlayer_network::config::RuntimeMode;
    let service = open_service(
        &temp_dir("live-policy"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let a = spawn_http_proxy_with_mapping(false).await;
    let b = spawn_http_proxy_with_mapping(false).await;
    let outside = spawn_http_proxy_with_mapping(false).await;
    let echo = spawn_echo().await;
    let mut p = Profile {
        nodes: vec![
            http_node("node_a", "A", a.addr),
            http_node("node_b", "B", b.addr),
        ],
        ..Default::default()
    };
    muxlayer_network::config::ensure_default_groups(&mut p);
    p.nodes.push(http_node("node_c", "C", outside.addr));
    p.runtime.mode = RuntimeMode::Global;
    p.runtime.fallback_direct = true;
    p.rules
        .push(rule("deny", RuleKind::Port, "1", Target::Reject));
    service.save_profile(p.clone()).await.unwrap();
    let listen = service
        .connect_local_only()
        .await
        .unwrap()
        .status
        .listen
        .unwrap()
        .to_string()
        .parse()
        .unwrap();
    let send = || echo_via(listen, "127.0.0.1", echo.addr.port(), b"once");
    assert_eq!(send().await.unwrap(), b"once");
    assert_eq!(a.hits.load(Ordering::SeqCst), 1);
    let state = || async {
        serde_json::to_value(service.proxy_center().await.unwrap()).unwrap()["recovery"].clone()
    };
    assert_eq!(state().await["candidates"], 2);
    use meshvia_gateway::runtime::recovery::Observation::*;
    let health = service.runtime().recovery().unwrap();
    let ids = service
        .proxy_center()
        .await
        .unwrap()
        .nodes
        .into_iter()
        .map(|n| n.gateway_id.unwrap())
        .collect::<Vec<_>>();
    let (epoch, batch) = health.batch(1);
    assert_eq!(batch.len(), 2);
    assert!(batch.iter().all(|route| route.outbound.id != ids[2]));
    let check = |i: usize, observation| health.record(epoch, &ids[i], observation, 10);
    check(0, Verified(12));
    check(1, Verified(16));
    check(0, Failed("timeout"));
    assert_eq!(state().await["node"], ids[0]);
    check(0, Inconclusive("dns"));
    check(0, Inconclusive("offline"));
    check(0, Failed("timeout"));
    assert_eq!(state().await["unavailable"], 0);
    check(0, Failed("timeout"));
    assert_eq!(state().await["state"], "switched");
    assert_eq!(state().await["last_switch_ms"], 10);
    let rows = serde_json::to_value(service.proxy_center().await.unwrap()).unwrap();
    assert_eq!(rows["nodes"][0]["health"]["down"], true);
    assert_eq!(rows["nodes"][1]["health"]["latency_ms"], 16);
    assert_eq!(send().await.unwrap(), b"once");
    assert_eq!(b.hits.load(Ordering::SeqCst), 1);
    check(1, Failed("authentication"));
    check(1, Failed("authentication"));
    assert_eq!(state().await["state"], "fallback");
    assert_eq!(send().await.unwrap(), b"once");
    assert_eq!(b.hits.load(Ordering::SeqCst), 1);
    assert_eq!(a.hits.load(Ordering::SeqCst), 1);
    assert_eq!(outside.hits.load(Ordering::SeqCst), 0);
    assert_eq!(
        service.get_active_profile().unwrap().runtime.mode,
        RuntimeMode::Global
    );
    check(0, Verified(17));
    assert_eq!(state().await["state"], "fallback");
    check(0, Verified(16));
    assert_eq!(send().await.unwrap(), b"once");
    assert_eq!(a.hits.load(Ordering::SeqCst), 2);
    service.handle_system_network_event().await;
    check(0, Failed("late"));
    check(0, Failed("late"));
    assert_eq!(state().await["unavailable"], 0);
    let (fresh, _) = health.batch(100);
    let (wake, _) = health.batch(100_000);
    assert_ne!(fresh, wake);

    p = service.get_active_profile().unwrap();
    p.runtime.fallback_direct = false;
    // Explicit rules override built-in private IP routing.
    p.runtime.mode = RuntimeMode::Rule;
    p.runtime.auto_select = false;
    p.rules
        .push(rule("allow", RuleKind::Domain, "localhost", Target::Direct));
    p.rules.push(rule(
        "via_proxy",
        RuleKind::Port,
        &echo.addr.port().to_string(),
        p.runtime.default_target.clone(),
    ));
    service.save_profile(p.clone()).await.unwrap();
    assert_eq!(state().await["candidates"], 1);
    for _ in 0..2 {
        health.record(wake, &ids[0], Failed("stale"), 200);
    }
    assert_eq!(state().await["unavailable"], 0);
    let strict = service.runtime().recovery().unwrap();
    for _ in 0..2 {
        strict.record(0, &ids[0], Failed("timeout"), 20);
    }
    assert_eq!(state().await["state"], "blocked");
    assert!(send().await.is_err());
    assert_eq!(
        echo_via(listen, "localhost", echo.addr.port(), b"direct")
            .await
            .unwrap(),
        b"direct"
    );
    for _ in 0..2 {
        strict.record(0, &ids[0], Verified(10), 30);
    }
    assert_eq!(send().await.unwrap(), b"once");
    p = service.get_active_profile().unwrap();
    p.runtime.mode = RuntimeMode::Direct;
    service.save_profile(p).await.unwrap();
    assert!(service.runtime().recovery().unwrap().batch(0).1.is_empty());
    assert_eq!(send().await.unwrap(), b"once");
    assert_eq!(a.hits.load(Ordering::SeqCst), 3);
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn recovery_background_verifies_repeated_proxy_auth_rejections() {
    let service = open_service(
        &temp_dir("auth-probe"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut p = Profile::default();
    p.nodes.push(http_node(
        "node_auth",
        "auth",
        listener.local_addr().unwrap(),
    ));
    p.runtime.default_target = Target::Outbound {
        id: "node_auth".into(),
    };
    p.runtime.probe_target = "127.0.0.1:1".into();
    p.runtime.fallback_direct = true;
    service.save_profile(p).await.unwrap();
    let task = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            let mut buf = [0; 2048];
            let n = stream.read(&mut buf).await.unwrap();
            assert!(n > 0);
            stream
                .write_all(
                    b"HTTP/1.1 407 Proxy Authentication Required\r\nContent-Length: 0\r\n\r\n",
                )
                .await
                .unwrap();
        }
    });
    service.connect_local_only().await.unwrap();
    service.start_background().await;
    let confirmed = tokio::time::timeout(Duration::from_secs(13), async {
        loop {
            let view = service.runtime().recovery_view().unwrap();
            if view.state == "fallback" {
                assert_eq!(view.reason, Some("authentication"));
                break;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
    })
    .await;
    service.stop_background();
    service.set_connected(false, false).await.unwrap();
    task.abort();
    assert!(
        confirmed.is_ok(),
        "no confirmed fallback after repeated HTTP 407"
    );
}

#[tokio::test]
async fn recovery_first_subscription_is_hot_and_failed_refresh_keeps_cached_route() {
    let service = open_service(
        &temp_dir("first-sub").join("network"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let proxy = spawn_http_proxy_with_mapping(true).await;
    let echo = spawn_echo().await;
    let listen = service
        .connect_local_only()
        .await
        .unwrap()
        .status
        .listen
        .unwrap()
        .to_string()
        .parse()
        .unwrap();
    let server = spawn_subscription_server(&format!(
        "proxies:\n  - name: A\n    type: http\n    server: 127.0.0.1\n    port: {}\n",
        proxy.addr.port()
    ))
    .await;
    let preview = service
        .subscription_preview_new(&format!("http://{}/sub", server.addr), None)
        .await
        .unwrap();
    let saved = service
        .subscription_confirm(&preview.plan_id)
        .await
        .unwrap();
    let sub = &saved.active().unwrap().subscriptions[0].id;
    assert_eq!(
        echo_via(listen, "example.test", echo.addr.port(), b"hot")
            .await
            .unwrap(),
        b"hot"
    );
    drop(server);
    tokio::task::yield_now().await;
    assert!(service.subscription_preview_refresh(sub).await.is_err());
    assert_eq!(
        echo_via(listen, "example.test", echo.addr.port(), b"cached")
            .await
            .unwrap(),
        b"cached"
    );
    assert_eq!(proxy.hits.load(Ordering::SeqCst), 2);
    assert!(service.get_active_profile().unwrap().subscriptions[0]
        .last_error
        .is_some());
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn recovery_import_while_smart_is_live_preserves_safety_and_listener() {
    let service = open_service(
        &temp_dir("live-import").join("network"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let proxy = spawn_http_proxy_with_mapping(true).await;
    let echo = spawn_echo().await;
    let mut p = service.get_active_profile().unwrap();
    p.runtime.fallback_direct = false;
    p.rules
        .push(rule("deny", RuleKind::Domain, "block.test", Target::Reject));
    service.save_profile(p).await.unwrap();
    let listen = service
        .set_connected(true, false)
        .await
        .unwrap()
        .status
        .listen
        .unwrap()
        .to_string()
        .parse()
        .unwrap();
    let yaml = format!(
        "proxies:\n  - name: A\n    type: http\n    server: 127.0.0.1\n    port: {}\n",
        proxy.addr.port()
    );
    let preview = service.import_clash_preview(&yaml, None, None).unwrap();
    service
        .import_clash_confirm(&preview.preview_id.unwrap())
        .await
        .unwrap();
    assert_eq!(
        echo_via(listen, "example.test", echo.addr.port(), b"import")
            .await
            .unwrap(),
        b"import"
    );
    assert!(echo_via(listen, "block.test", echo.addr.port(), b"x")
        .await
        .is_err());
    assert_eq!(proxy.hits.load(Ordering::SeqCst), 1);
    let current = service.get_active_profile().unwrap();
    assert!(current.inbound.transparent_enabled && !current.runtime.fallback_direct);
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn recovery_second_manual_node_joins_only_the_generated_group() {
    let service = open_service(
        &temp_dir("second").join("network"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    service.connect_local_only().await.unwrap();
    for port in [5101, 5102] {
        service
            .upsert_node(
                http_node("", &format!("node {port}"), ([127, 0, 0, 1], port).into()),
                None,
            )
            .await
            .unwrap();
    }
    assert_eq!(service.runtime().recovery_view().unwrap().candidates, 2);
    let mut p = service.get_active_profile().unwrap();
    assert_eq!(p.groups.len(), 1);
    p.groups[0].name = "香港".into();
    service.save_profile(p).await.unwrap();
    service
        .upsert_node(http_node("", "new", ([127, 0, 0, 1], 5103).into()), None)
        .await
        .unwrap();
    assert_eq!(service.runtime().recovery_view().unwrap().candidates, 2);
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
#[ignore = "requires public HTTPS connectivity through two ephemeral loopback proxies"]
async fn live_automatic_failover_with_real_tls_and_no_request_replay() {
    let dir = temp_dir("live-recovery");
    let service = open_service(
        &dir,
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let a = spawn_http_proxy_with_mapping(false).await;
    let b = spawn_http_proxy_with_mapping(false).await;
    let echo = spawn_echo().await;
    let mut p = Profile::default();
    p.runtime.fallback_direct = true;
    p.runtime.probe_interval_seconds = 5;
    p.nodes = vec![
        http_node("node_a", "A", a.addr),
        http_node("node_b", "B", b.addr),
    ];
    muxlayer_network::config::ensure_default_groups(&mut p);
    p.groups[0].group_type = muxlayer_network::config::GroupType::Fallback;
    service.save_profile(p).await.unwrap();
    let listen = service
        .connect_local_only()
        .await
        .unwrap()
        .status
        .listen
        .unwrap()
        .to_string()
        .parse()
        .unwrap();
    service.start_background().await;
    for (expected, fail_a, fail_b) in [
        ("healthy", false, false),
        ("switched", true, false),
        ("fallback", true, true),
        ("partial", false, true),
    ] {
        a.reject.store(fail_a, Ordering::SeqCst);
        b.reject.store(fail_b, Ordering::SeqCst);
        let result = tokio::time::timeout(Duration::from_secs(70), async {
            loop {
                let view = service.runtime().recovery_view().unwrap();
                if view.state == expected
                    || (expected == "partial"
                        && view.unavailable == 1
                        && view.node == service.proxy_center().await.unwrap().nodes[0].gateway_id
                        && view.latency_ms.is_some())
                {
                    eprintln!("{expected}: {view:?}");
                    break;
                }
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        })
        .await;
        assert!(
            result.is_ok(),
            "waiting for {expected}: {:?}",
            service.runtime().recovery_view()
        );
        assert_eq!(
            echo_via(listen, "127.0.0.1", echo.addr.port(), expected.as_bytes())
                .await
                .unwrap(),
            expected.as_bytes()
        );
    }
    let business = |proxy: &CountingProxy| {
        proxy
            .hosts
            .lock()
            .unwrap()
            .iter()
            .filter(|authority| **authority == echo.addr.to_string())
            .count()
    };
    assert_eq!((business(&a), business(&b)), (2, 1));
    service.stop_background();
    service.set_connected(false, false).await.unwrap();
    drop(service);
    std::fs::remove_dir_all(dir).unwrap();
}

#[tokio::test]
async fn recovery_managed_nodes_can_be_deleted_without_dangling_bindings() {
    let service = open_service(
        &temp_dir("remove").join("network"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    service.connect_local_only().await.unwrap();
    service
        .upsert_node(http_node("", "one", ([127, 0, 0, 1], 5101).into()), None)
        .await
        .unwrap();
    let mut p = service.get_active_profile().unwrap();
    assert!(p.groups.is_empty());
    assert_eq!(
        p.runtime.default_target,
        Target::Outbound {
            id: p.nodes[0].id.clone()
        }
    );
    service
        .upsert_node(http_node("", "two", ([127, 0, 0, 1], 5102).into()), None)
        .await
        .unwrap();
    p = service.get_active_profile().unwrap();
    assert_eq!(p.groups.len(), 1);
    p.nodes.pop();
    service.save_profile(p).await.unwrap();
    p = service.get_active_profile().unwrap();
    assert!(p.groups.is_empty());
    assert_eq!(
        p.runtime.default_target,
        Target::Outbound {
            id: p.nodes[0].id.clone()
        }
    );
    p.nodes.clear();
    service.save_profile(p).await.unwrap();
    let active = service.get_active_profile().unwrap();
    assert!(active.groups.is_empty() && active.runtime.default_target == Target::Direct);
    assert_eq!(service.runtime().recovery_view().unwrap().state, "direct");
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn recovery_strict_default_does_not_select_implicit_direct_member() {
    let service = open_service(
        &temp_dir("strict-group"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let mut p = Profile::default();
    p.nodes
        .push(http_node("node_a", "A", ([127, 0, 0, 1], 5100).into()));
    p.groups.push(muxlayer_network::config::ProxyGroup {
        id: "strict".into(),
        name: "Strict".into(),
        group_type: muxlayer_network::config::GroupType::UrlTest,
        members: vec!["node_a".into(), "direct".into()],
        selected: None,
        enabled: true,
        interval_seconds: 300,
        timeout_ms: 5000,
        tolerance_ms: 50,
        cooldown_seconds: 30,
    });
    p.runtime.default_target = Target::Group {
        id: "strict".into(),
    };
    service.save_profile(p).await.unwrap();
    service.connect_local_only().await.unwrap();
    let health = service.runtime().recovery().unwrap();
    let id = service.runtime().recovery_view().unwrap().node.unwrap();
    for _ in 0..2 {
        health.record(
            0,
            &id,
            meshvia_gateway::runtime::recovery::Observation::Failed("timeout"),
            1,
        );
    }
    assert!(service
        .runtime()
        .diagnostic_routes()
        .unwrap()
        .default
        .is_err());
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn recovery_smart_full_import_keeps_original_profile_and_user_direct() {
    let service = open_service(
        &temp_dir("keep-old").join("network"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let mut p = service.get_active_profile().unwrap();
    p.runtime.fallback_direct = true;
    p.runtime.mode = muxlayer_network::config::RuntimeMode::Direct;
    service.save_profile(p).await.unwrap();
    service.set_connected(true, false).await.unwrap();
    let yaml="proxies:\n  - name: A\n    type: http\n    server: 127.0.0.1\n    port: 5022\nrules:\n  - MATCH,A\n";
    let preview = service.import_clash_preview(yaml, None, None).unwrap();
    let saved = service
        .import_clash_confirm(&preview.preview_id.unwrap())
        .await
        .unwrap();
    assert_eq!(saved.profiles.len(), 2);
    assert!(saved.active().unwrap().runtime.fallback_direct);
    assert_eq!(
        saved.active().unwrap().runtime.mode,
        muxlayer_network::config::RuntimeMode::Direct
    );
    assert_eq!(service.runtime().recovery_view().unwrap().state, "direct");
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn recovery_bounds_work_and_stops_scanning_when_a_backup_is_ready() {
    use meshvia_gateway::runtime::recovery::Observation::*;
    let service = open_service(
        &temp_dir("bounds"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let mut p = Profile::default();
    for port in 5000..5100 {
        let name = format!("n{port}");
        p.nodes
            .push(http_node(&name, &name, ([127, 0, 0, 1], port).into()));
    }
    muxlayer_network::config::ensure_default_groups(&mut p);
    service.save_profile(p).await.unwrap();
    service.connect_local_only().await.unwrap();
    let health = service.runtime().recovery().unwrap();
    let (epoch, jobs) = health.batch(100);
    assert!(jobs.len() <= 3);
    for job in &jobs {
        health.record(epoch, &job.outbound.id, Verified(20), 100);
    }
    assert!(health.batch(200).1.is_empty());
    for job in &jobs {
        health.record(epoch, &job.outbound.id, Failed("timeout"), 300);
        health.record(epoch, &job.outbound.id, Failed("timeout"), 400);
    }
    let (_, next) = health.batch(11_000);
    assert!(
        next.iter()
            .any(|j| !jobs.iter().any(|k| k.outbound.id == j.outbound.id)),
        "retries must not starve untested candidates"
    );
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn smart_without_nodes_obeys_explicit_lan_denials_and_allows_other_private_flows() {
    use meshvia_gateway::{
        proxy::ProxyTarget,
        transparent::{TransparentDecisionKind, TransparentIdentity},
    };
    let service = open_service(
        &temp_dir("private-block").join("network"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let mut profile = service.get_active_profile().unwrap();
    profile
        .rules
        .push(rule("deny", RuleKind::Port, "4567", Target::Reject));
    service.save_profile(profile).await.unwrap();
    service.connect_local_only().await.unwrap();
    let runtime = service.runtime();
    let source = TransparentIdentity::default();
    for port in [4567, 4568] {
        let target = ProxyTarget::new("192.168.10.1", port).unwrap();
        let decision = runtime.evaluate_transparent_flow(&target, &source).await;
        assert_eq!(
            decision.kind,
            if port == 4567 {
                TransparentDecisionKind::Reject
            } else {
                TransparentDecisionKind::PassThrough
            }
        );
    }
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn desktop_launch_legacy_profile_starts_loopback_without_restoring_takeover() {
    let dir = temp_dir("legacy-launch");
    let secrets = Arc::new(MemorySecretStore::default());
    let fake = FakeSetup::new(clean_snapshot());
    let service = open_service(&dir, secrets.clone(), fake.clone());
    let mut p = Profile::default();
    p.inbound.system_proxy = true;
    p.inbound.auto_connect = false;
    service.save_profile(p).await.unwrap();
    drop(service);
    let file = dir.join("profiles.json");
    let mut raw: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
    raw["profiles"][0]["inbound"]
        .as_object_mut()
        .unwrap()
        .remove("local_on_launch");
    std::fs::write(&file, serde_json::to_vec(&raw).unwrap()).unwrap();
    let service = open_service(&dir, secrets.clone(), fake.clone());
    service.start_background().await;
    let listen = service
        .runtime()
        .status()
        .await
        .listen
        .expect("old profiles need a loopback listener");
    let address: SocketAddr = listen.to_string().parse().unwrap();
    assert!(address.ip().is_loopback());
    assert_eq!(fake.snapshot(), clean_snapshot());
    service.stop_background();
    service.set_connected(false, false).await.unwrap();
    let mut off = service.get_active_profile().unwrap();
    off.inbound.local_on_launch = false;
    service.save_profile(off).await.unwrap();
    drop(service);
    let reopened = open_service(&dir, secrets, fake);
    reopened.start_background().await;
    assert!(reopened.runtime().status().await.listen.is_none());
    reopened.stop_background();
}

#[tokio::test]
async fn desktop_launch_keeps_short_transfers_before_overview_is_opened() {
    let service = open_service(
        &temp_dir("traffic-window"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let mut p = Profile::default();
    p.inbound.local_on_launch = true;
    service.save_profile(p).await.unwrap();
    service.start_background().await;
    let listen = service
        .runtime()
        .status()
        .await
        .listen
        .unwrap()
        .to_string()
        .parse()
        .unwrap();
    let echo = spawn_echo().await;
    let body = vec![7u8; 2048];
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), &body)
            .await
            .unwrap(),
        body
    );
    tokio::time::sleep(Duration::from_millis(2400)).await;
    let view = serde_json::to_value(service.overview().await.unwrap()).unwrap();
    let history = view["proxy_traffic"]
        .as_array()
        .expect("missing gateway history");
    assert!(history
        .iter()
        .any(|r| r["down"].as_u64().unwrap() > 0 && r["up"].as_u64().unwrap() > 0));
    assert_eq!(history.last().unwrap()["down"], 0);
    assert_eq!(history.last().unwrap()["up"], 0);
    service.stop_background();
    service.set_connected(false, false).await.unwrap();
}

#[test]
fn desktop_launch_default_profile_requests_only_local_service() {
    let inbound = Profile::default().inbound;
    assert!(inbound.local_on_launch);
    assert!(
        !inbound.auto_connect
            && !inbound.system_proxy
            && !inbound.transparent_enabled
            && !inbound.tun_enabled
    );
}

#[tokio::test]
async fn desktop_launch_delayed_manual_start_counts_the_first_request() {
    let service = open_service(
        &temp_dir("delayed-start"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let mut p = Profile::default();
    p.inbound.local_on_launch = false;
    service.save_profile(p).await.unwrap();
    service.start_background().await;
    tokio::time::sleep(Duration::from_millis(4200)).await;
    let listen = service
        .connect_local_only()
        .await
        .unwrap()
        .status
        .listen
        .unwrap()
        .to_string()
        .parse()
        .unwrap();
    let echo = spawn_echo().await;
    let body = vec![4u8; 128];
    assert_eq!(
        echo_via(listen, "127.0.0.1", echo.addr.port(), &body)
            .await
            .unwrap(),
        body
    );
    tokio::time::sleep(Duration::from_millis(2100)).await;
    let overview = service.overview().await.unwrap();
    assert!(overview
        .proxy_traffic
        .iter()
        .any(|s| s.up > 0 && s.down > 0));
    service.stop_background();
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn outage_restores_domestic_direct_for_pinned_app_until_recovery() {
    use meshvia_gateway::runtime::recovery::Observation::{Failed, Verified};
    let dir = temp_dir("isolated-doubao");
    let fake = FakeSetup::new(clean_snapshot());
    let (service, peer) = service_with_peer(&dir, fake.clone());
    let echo = spawn_echo().await;
    let dns = spawn_dns_server("127.0.0.1").await;
    let a = spawn_http_proxy_with_mapping(true).await;
    let b = spawn_http_proxy_with_mapping(true).await;
    let mut profile = Profile::default();
    profile.inbound.mixed_port = TcpListener::bind("127.0.0.1:0")
        .await
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    profile.inbound.system_proxy = true;
    profile.nodes = vec![
        http_node("node_a", "A", a.addr),
        http_node("node_b", "B", b.addr),
    ];
    profile.runtime.default_target = Target::Outbound {
        id: "node_a".into(),
    };
    profile.runtime.fallback_direct = false;
    profile.rules = vec![
        rule(
            "deny_cn",
            RuleKind::Domain,
            "blocked.baidu.com",
            Target::Reject,
        ),
        rule("deny_lan", RuleKind::Domain, "blocked.lan", Target::Reject),
    ];
    peer.select(&dir, "doubao");
    profile.app_policies = vec![app_policy(
        "doubao",
        "Doubao",
        AppPolicyMode::Fixed,
        Some(Target::Outbound {
            id: "node_b".into(),
        }),
    )];
    profile.dns = DnsConfig {
        default_route: DnsRoute::Direct,
        servers: vec![DnsServer {
            id: "local_dns".into(),
            name: "test".into(),
            protocol: DnsServerProtocol::Udp,
            address: dns.addr.to_string(),
            via: None,
        }],
        ipv6: false,
        ipv4: true,
        leak_policy: DnsLeakPolicy::FailClosed,
        ..DnsConfig::default()
    };
    service.save_profile(profile).await.unwrap();
    let out = service.set_connected(true, false).await.unwrap();
    let listen = out.status.listen.unwrap();
    let port = echo.addr.port();
    let send = |host: &'static str| async move {
        tokio::time::timeout(
            Duration::from_secs(4),
            echo_via(listen, host, port, b"ping"),
        )
        .await
        .expect("test timed out")
    };
    let hits = || (a.hits.load(Ordering::SeqCst), b.hits.load(Ordering::SeqCst));
    assert_eq!(send("www.baidu.com").await.unwrap(), b"ping");
    assert_eq!(hits(), (0, 1));
    let health = service.runtime().recovery().unwrap();
    let (epoch, _) = health.batch(1);
    let id = service
        .proxy_center()
        .await
        .unwrap()
        .nodes
        .into_iter()
        .find(|n| n.label == "B")
        .unwrap()
        .gateway_id
        .unwrap();
    for i in 1..=2 {
        health.record(epoch, &id, Failed("timeout"), i);
    }
    for host in ["outside.test", "blocked.baidu.com", "blocked.lan"] {
        assert!(send(host).await.is_err(), "{host}");
    }
    assert_eq!(send("router.lan").await.unwrap(), b"ping");
    assert_eq!(send("www.baidu.com").await.unwrap(), b"ping");
    assert_eq!(hits(), (0, 1));
    for i in 10..=11 {
        health.record(epoch, &id, Verified(1), i);
    }
    assert_eq!(send("www.baidu.com").await.unwrap(), b"ping");
    assert_eq!(hits(), (0, 2));
    service.set_connected(false, false).await.unwrap();
}

#[test]
fn unified_probe_config_migrates_default_and_validates_urls() {
    let default = "https://www.gstatic.com/generate_204";
    assert_eq!(RuntimeConfig::default().probe_target, default);
    let mut runtime = RuntimeConfig::default();
    runtime.probe_target = "www.gstatic.com:80".into();
    let restored: RuntimeConfig =
        serde_json::from_value(serde_json::to_value(runtime).unwrap()).unwrap();
    assert_eq!(restored.probe_target, default);
    for invalid in [
        "ftp://example.org:90",
        "https://user:pwd@example.org:443",
        "https://example.org/#x",
        "http://example.org:0",
    ] {
        assert!(muxlayer_network::compile::parse_probe_target(invalid).is_none());
    }
}

#[tokio::test]
async fn unified_probe_reuses_tunnel_and_clears_blocked_route() {
    use meshvia_gateway::runtime::recovery::Observation::Failed;
    let service = open_service(
        &temp_dir("verified"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let proxy = spawn_http_proxy_with_mapping(true).await;
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut p = Profile::default();
    p.nodes.push(http_node("node_a", "A", proxy.addr));
    p.runtime.default_target = Target::Outbound {
        id: "node_a".into(),
    };
    p.runtime.probe_target = format!(
        "http://test.invalid:{}/check?q=1",
        origin.local_addr().unwrap().port()
    );
    service.save_profile(p).await.unwrap();
    service.connect_local_only().await.unwrap();
    let health = service.runtime().recovery().unwrap();
    let (epoch, jobs) = health.batch(1);
    let id = &jobs[0].outbound.id;
    health.record(epoch, id, Failed("forwarding"), 1);
    health.record(epoch, id, Failed("forwarding"), 2);
    assert!(health.node_health(id).unwrap().down);
    let server = tokio::spawn(async move {
        let (mut stream, _) = origin.accept().await.unwrap();
        for round in 0..2 {
            let mut req = Vec::new();
            while !req.ends_with(b"\r\n\r\n") {
                req.push(stream.read_u8().await.unwrap());
            }
            assert!(req.starts_with(b"HEAD /check?q=1 HTTP/1.1\r\n"));
            if round == 0 {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
            stream
                .write_all(b"HTTP/1.1 204 No Content\r\n\r\n")
                .await
                .unwrap();
        }
    });
    let probe = service.probe_node("node_a").await.unwrap();
    assert!(probe.available, "{probe:?}");
    server.await.unwrap();
    assert!(probe.latency_ms.unwrap() < 200);
    assert!(!health.node_health(id).unwrap().down);
    assert_eq!(service.runtime().recovery_view().unwrap().state, "healthy");
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn unified_probe_batch_bounds_concurrency_and_preserves_order() {
    let service = open_service(
        &temp_dir("parallel"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let mut proxies = Vec::new();
    let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut p = Profile::default();
    for i in 0..12 {
        let proxy = spawn_http_proxy_with_mapping(true).await;
        p.nodes.push(http_node(
            &format!("node_{i}"),
            &format!("N{i}"),
            proxy.addr,
        ));
        proxies.push(proxy);
    }
    p.runtime.probe_target = origin.local_addr().unwrap().to_string();
    service.save_profile(p).await.unwrap();
    let server = tokio::spawn(async move {
        let mut clients = vec![];
        for _ in 0..12 {
            let (mut socket, _) = origin.accept().await.unwrap();
            let mut buf = [0; 1024];
            socket.read_exact(&mut buf[..4]).await.unwrap();
            clients.push(socket);
            if clients.len() == 6 {
                assert!(
                    tokio::time::timeout(Duration::from_millis(50), origin.accept())
                        .await
                        .is_err()
                );
                for mut s in clients.drain(..) {
                    s.read(&mut buf).await.unwrap();
                    s.write_all(b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n")
                        .await
                        .unwrap();
                }
            }
        }
    });
    let results = tokio::time::timeout(Duration::from_secs(4), service.probe_all())
        .await
        .unwrap()
        .unwrap();
    server.await.unwrap();
    assert_eq!(results.len(), 12);
    for (i, (id, r)) in results.iter().enumerate() {
        assert_eq!(id, &format!("node_{i}"));
        assert!(r.available);
    }
}

#[tokio::test]
async fn unified_probe_background_uses_saved_target_and_manual_recovers_immediately() {
    use meshvia_gateway::runtime::recovery::Observation::Failed;
    let service = open_service(
        &temp_dir("shared-target"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let proxy = spawn_http_proxy_with_mapping(true).await;
    let origin = spawn_http_origin("").await;
    let mut p = Profile::default();
    p.nodes.push(http_node("node_a", "A", proxy.addr));
    p.runtime.default_target = Target::Outbound {
        id: "node_a".into(),
    };
    p.runtime.probe_target = origin.addr.to_string();
    service.save_profile(p).await.unwrap();
    service.connect_local_only().await.unwrap();
    let health = service.runtime().recovery().unwrap();
    let (epoch, jobs) = health.batch(1);
    let id = &jobs[0].outbound.id;
    health.record(epoch, id, Failed("forwarding"), 1);
    health.record(epoch, id, Failed("forwarding"), 2);
    assert!(service.probe_node("node_a").await.unwrap().available);
    assert!(!health.node_health(id).unwrap().down);
    health.network_changed();
    proxy.hosts.lock().unwrap().clear();
    service.start_background().await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while proxy.hosts.lock().unwrap().is_empty() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(proxy.hosts.lock().unwrap()[0], origin.addr.to_string());
    service.stop_background();
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn unified_probe_retries_independent_target_on_invalid_http() {
    let service = open_service(
        &temp_dir("backup"),
        Arc::new(MemorySecretStore::default()),
        FakeSetup::new(clean_snapshot()),
    );
    let proxy = spawn_http_proxy_with_mapping(true).await;
    let echo = spawn_echo().await;
    let mut p = Profile::default();
    p.nodes.push(http_node("node_a", "A", proxy.addr));
    p.runtime.probe_target = echo.addr.to_string();
    service.save_profile(p).await.unwrap();
    let r = service.probe_node("node_a").await.unwrap();
    assert!(!r.available);
    assert_eq!(
        proxy.hosts.lock().unwrap().as_slice(),
        [echo.addr.to_string(), "cp.cloudflare.com:443".into()]
    );
}
