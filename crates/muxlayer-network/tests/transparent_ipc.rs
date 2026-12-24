//! Identity resolution and authenticated local IPC tests for the macOS
//! transparent proxy bridge. The OS extension itself cannot be activated in
//! this environment (no Developer ID provisioning profile), so the wire
//! contract is exercised from an authenticated test client against the real
//! bridge server and the real gateway runtime.

use std::net::SocketAddr;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meshvia_desktop::{
    AutoProxySetting, NetworkSetup, ProxySetting, SystemProxyManager, SystemProxySnapshot,
};
use meshvia_gateway::connections::ConnectionStatus;
use meshvia_gateway::transparent::{
    decode_datagram_frame, encode_datagram_frame, SourceIdentityEvidence, TransparentDecisionKind,
    TransparentFlowMeta, TransparentFlowReply, TransparentIdentity, TransparentTransport,
};
use meshvia_types::MeshError;
use muxlayer_network::apps::BundleIdCache;
use muxlayer_network::config::{
    AppPolicy, AppPolicyMode, Profile, ProxyNode, ProxyProtocol, Rule, RuleKind, RuntimeConfig,
    Target,
};
use muxlayer_network::secret::MemorySecretStore;
use muxlayer_network::service::NetworkService;
use muxlayer_network::transparent::{
    resolve_flow_identity, IdentityEvidenceTrust, TransparentAuthReply, TransparentBridgeOptions,
    TransparentEvaluateReply, TransparentHello, TransparentRequest, TransparentStatusReply,
    TunSessionReply, TRANSPARENT_IPC_VERSION,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket, UnixStream};
use tokio_util::sync::CancellationToken;

// ── helpers ─────────────────────────────────────────────────────

/// App ingress ports are deterministic per policy id, so two services in the
/// same test process would collide on the same loopback port. Serialize the
/// tests that run a gateway service.
static IPC_SERVICE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

async fn serialize_services() -> tokio::sync::MutexGuard<'static, ()> {
    IPC_SERVICE_LOCK.lock().await
}

fn temp_dir(tag: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(1);
    // Keep the temporary state directory short: macOS limits AF_UNIX socket
    // paths to SUN_LEN (104 bytes) including the bridge socket path.
    let dir = PathBuf::from("/tmp").join(format!(
        "mlr9-{}-{}-{}",
        tag,
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn fake_bundle(root: &Path, app_name: &str, bundle_id: &str, executable: &str) -> String {
    let bundle = root.join(format!("{app_name}.app"));
    let contents = bundle.join("Contents");
    std::fs::create_dir_all(contents.join("MacOS")).unwrap();
    std::fs::write(
        contents.join("Info.plist"),
        format!(
            "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<plist version=\"1.0\"><dict><key>CFBundleIdentifier</key><string>{bundle_id}</string><key>CFBundleExecutable</key><string>{executable}</string></dict></plist>\n"
        ),
    )
    .unwrap();
    contents
        .join("MacOS")
        .join(executable)
        .to_string_lossy()
        .into_owned()
}

struct FakeSetup {
    snapshot: Mutex<SystemProxySnapshot>,
}

impl NetworkSetup for FakeSetup {
    fn run(&self, _program: &str, args: &[&str]) -> Result<String, MeshError> {
        let snapshot = self.snapshot.lock().unwrap().clone();
        let setting = |setting: &ProxySetting| {
            format!(
                "Enabled: {}\nServer: {}\nPort: {}\nAuthenticated Proxy Enabled: {}\n",
                if setting.enabled { "Yes" } else { "No" },
                setting.host,
                setting.port,
                if setting.authenticated { "1" } else { "0" }
            )
        };
        match args {
            ["-listnetworkserviceorder"] => Ok(format!(
                "(1) {}\n(Hardware Port: Test, Device: en5)\n",
                snapshot.service
            )),
            ["-getwebproxy", _] => Ok(setting(&snapshot.web)),
            ["-getsecurewebproxy", _] => Ok(setting(&snapshot.secure_web)),
            ["-getsocksfirewallproxy", _] => Ok(setting(&snapshot.socks)),
            ["-getautoproxyurl", _] => Ok(format!(
                "URL: {}\nEnabled: {}\n",
                snapshot.auto_proxy.url,
                if snapshot.auto_proxy.enabled {
                    "Yes"
                } else {
                    "No"
                }
            )),
            ["-getproxyautodiscovery", _] => Ok(format!(
                "Auto Proxy Discovery: {}\n",
                if snapshot.auto_discovery { "On" } else { "Off" }
            )),
            ["-getproxybypassdomains", _] => {
                if snapshot.bypass.is_empty() {
                    Ok("There aren't any bypass domains set on this network service.\n".to_owned())
                } else {
                    Ok(format!("{}\n", snapshot.bypass.join("\n")))
                }
            }
            _ => Ok(String::new()),
        }
    }
}

struct TestServer {
    addr: SocketAddr,
    hits: Arc<AtomicUsize>,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for TestServer {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

async fn spawn_http_proxy() -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                incoming = listener.accept() => {
                    let Ok((mut stream, _)) = incoming else { break };
                    let counter = counter.clone();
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
                        let first = text.lines().next().unwrap_or("");
                        let Some(authority) = first.split_whitespace().nth(1) else {
                            return;
                        };
                        if !first.starts_with("CONNECT ") {
                            return;
                        }
                        counter.fetch_add(1, Ordering::SeqCst);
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
            }
        }
    });
    TestServer {
        addr,
        hits,
        cancel,
        task,
    }
}

async fn spawn_echo() -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                incoming = listener.accept() => {
                    let Ok((mut stream, _)) = incoming else { break };
                    counter.fetch_add(1, Ordering::SeqCst);
                    tokio::spawn(async move {
                        let mut buffer = [0u8; 16 * 1024];
                        while let Ok(read) = stream.read(&mut buffer).await {
                            if read == 0 {
                                break;
                            }
                            if stream.write_all(&buffer[..read]).await.is_err() {
                                break;
                            }
                        }
                    });
                }
            }
        }
    });
    TestServer {
        addr,
        hits,
        cancel,
        task,
    }
}

async fn spawn_udp_echo() -> (SocketAddr, Arc<AtomicUsize>, CancellationToken) {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    tokio::spawn(async move {
        let mut buffer = [0u8; 65_507];
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                received = socket.recv_from(&mut buffer) => {
                    let Ok((read, source)) = received else { break };
                    counter.fetch_add(1, Ordering::SeqCst);
                    let _ = socket.send_to(&buffer[..read], source).await;
                }
            }
        }
    });
    (addr, hits, cancel)
}

async fn open_service(state_dir: &Path) -> Arc<NetworkService> {
    let secrets = Arc::new(MemorySecretStore::default());
    let setup = Arc::new(FakeSetup {
        snapshot: Mutex::new(SystemProxySnapshot {
            service: "Test LAN".to_owned(),
            web: ProxySetting::default(),
            secure_web: ProxySetting::default(),
            socks: ProxySetting::default(),
            auto_proxy: AutoProxySetting::default(),
            auto_discovery: false,
            bypass: vec!["127.0.0.1".to_owned()],
        }),
    });
    let manager = SystemProxyManager::with_runner(state_dir, setup);
    let service = NetworkService::open_with(state_dir, secrets, manager).unwrap();
    service.set_transparent_bridge_options(TransparentBridgeOptions {
        peer_requirement: None,
        tun_bypass_interface: Some("lo0".to_owned()),
    });
    service
}

fn build_profile(proxy_addr: SocketAddr, echo_port: u16) -> Profile {
    let nodes = vec![ProxyNode {
        id: "node_proxy".to_owned(),
        label: "测试出口".to_owned(),
        protocol: ProxyProtocol::HttpConnect,
        host: proxy_addr.ip().to_string(),
        port: proxy_addr.port(),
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
    }];
    let rules = vec![Rule {
        id: "rule_echo_port".to_owned(),
        kind: RuleKind::Port,
        value: echo_port.to_string(),
        target: Target::Outbound {
            id: "node_proxy".to_owned(),
        },
        no_resolve: false,
        enabled: true,
    }];
    let runtime = RuntimeConfig::default();
    let app_policies = vec![
        AppPolicy {
            id: "app_a".to_owned(),
            identity_key: "bundle:com.example.app_a".to_owned(),
            label: "应用 A".to_owned(),
            mode: AppPolicyMode::Fixed,
            target: Some(Target::Outbound {
                id: "node_proxy".to_owned(),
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
        },
        AppPolicy {
            id: "app_c".to_owned(),
            identity_key: "bundle:com.example.app_c".to_owned(),
            label: "应用 C".to_owned(),
            mode: AppPolicyMode::Direct,
            ..AppPolicy {
                id: String::new(),
                identity_key: String::new(),
                label: String::new(),
                mode: AppPolicyMode::Default,
                target: None,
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
            }
        },
        AppPolicy {
            id: "app_d".to_owned(),
            identity_key: "bundle:com.example.app_d".to_owned(),
            label: "应用 D".to_owned(),
            mode: AppPolicyMode::Block,
            target: None,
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
        },
    ];
    Profile {
        name: "透明代理测试".to_owned(),
        nodes,
        rules,
        runtime,
        app_policies,
        ..Profile::default()
    }
}

fn meta_for(
    id: &str,
    transport: TransparentTransport,
    host: &str,
    port: u16,
    identity: SourceIdentityEvidence,
) -> TransparentFlowMeta {
    TransparentFlowMeta {
        protocol_version: 1,
        flow_id: id.to_owned(),
        transport,
        remote_host: host.to_owned(),
        remote_port: port,
        remote_hostname: None,
        local_address: None,
        local_port: None,
        identity,
    }
}

async fn write_line(stream: &mut UnixStream, value: &impl serde::Serialize) {
    let mut bytes = serde_json::to_vec(value).unwrap();
    bytes.push(b'\n');
    stream.write_all(&bytes).await.unwrap();
}

async fn read_line(stream: &mut UnixStream) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut byte))
            .await
            .ok()?
            .ok()?;
        if byte[0] == b'\n' {
            return Some(line);
        }
        line.push(byte[0]);
    }
}

async fn hello(socket: &Path, token: &str) -> (UnixStream, TransparentAuthReply) {
    let mut stream = UnixStream::connect(socket).await.unwrap();
    write_line(
        &mut stream,
        &TransparentHello {
            version: TRANSPARENT_IPC_VERSION,
            token: token.to_owned(),
            client: "transparent-ipc-test".to_owned(),
        },
    )
    .await;
    let line = read_line(&mut stream).await.expect("auth reply line");
    let reply: TransparentAuthReply = serde_json::from_slice(&line).unwrap();
    (stream, reply)
}

async fn evaluate(stream: &mut UnixStream, meta: TransparentFlowMeta) -> TransparentEvaluateReply {
    write_line(stream, &TransparentRequest::Evaluate { meta }).await;
    let line = read_line(stream).await.expect("evaluate reply");
    serde_json::from_slice(&line).unwrap()
}

async fn read_flow_reply(stream: &mut UnixStream) -> TransparentFlowReply {
    let line = read_line(stream).await.expect("flow reply");
    serde_json::from_slice(&line).unwrap()
}

// ── identity resolution ─────────────────────────────────────────

#[test]
fn identity_aggregates_nested_helpers_to_outermost_bundle_and_never_trusts_display_names() {
    let dir = temp_dir("identity");
    let main_exe = fake_bundle(&dir, "ExampleA", "com.example.app_a", "ExampleA");
    let bundle = Path::new(&main_exe)
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let helper = bundle.join("Contents/Resources/Spot.app/Contents/MacOS/Spot");
    let helper_path = helper.to_string_lossy().into_owned();
    let cache = BundleIdCache::new();

    // A helper inside a nested .app inside the main bundle aggregates to the
    // outermost application identity; the helper's own signing id and display
    // name cannot redirect the policy.
    let evidence = SourceIdentityEvidence {
        signing_identifier: Some("com.example.helper.spot".to_owned()),
        bundle_id: Some("com.example.helper.spot".to_owned()),
        executable_path: Some(helper_path.clone()),
        process_name: Some("Spot".to_owned()),
        pid: Some(4242),
        pid_start_time_us: Some(123),
        ..SourceIdentityEvidence::default()
    };
    assert!(evidence.validate().is_ok());
    let resolved = resolve_flow_identity(&evidence, &cache);
    assert_eq!(resolved.trust, IdentityEvidenceTrust::ExtensionSnapshot);
    assert_eq!(resolved.identity.app_keys[0], "bundle:com.example.app_a");
    assert_eq!(resolved.identity.app_keys[1], format!("path:{helper_path}"));
    assert_eq!(resolved.identity.app_label.as_deref(), Some("ExampleA"));
    assert_eq!(
        resolved.identity.process_names.first().map(String::as_str),
        Some("Spot")
    );
    assert_eq!(resolved.identity.process_pid, Some(4242));
    assert_eq!(
        resolved.identity.executable_path.as_deref(),
        Some(helper_path.as_str())
    );
    // No policy key is ever derived from the display/process name or PID.
    assert!(resolved
        .identity
        .app_keys
        .iter()
        .all(|key| !key.starts_with("name:") && !key.contains("4242")));

    // Spoofed bundle id with an unrelated executable path: the path wins and
    // the claimed bundle id never becomes a policy key.
    let spoof = SourceIdentityEvidence {
        bundle_id: Some("com.example.app_a".to_owned()),
        signing_identifier: Some("com.example.app_a".to_owned()),
        executable_path: Some("/usr/bin/true".to_owned()),
        process_name: Some("ExampleA".to_owned()),
        ..SourceIdentityEvidence::default()
    };
    let resolved = resolve_flow_identity(&spoof, &cache);
    assert_eq!(resolved.identity.app_keys, vec!["path:/usr/bin/true"]);
    assert_eq!(resolved.identity.app_label.as_deref(), Some("true"));

    // CLI binaries use their executable path identity without a bundle.
    let cli = SourceIdentityEvidence {
        executable_path: Some("/opt/homebrew/bin/rg".to_owned()),
        process_name: Some("rg".to_owned()),
        ..SourceIdentityEvidence::default()
    };
    let resolved = resolve_flow_identity(&cli, &cache);
    assert_eq!(
        resolved.identity.app_keys,
        vec!["path:/opt/homebrew/bin/rg"]
    );

    // Without any executable path only a well-formed signing identifier can
    // identify an app; an unknown process stays unidentified.
    let no_path = SourceIdentityEvidence {
        signing_identifier: Some("com.example.tool".to_owned()),
        process_name: Some("Tool".to_owned()),
        ..SourceIdentityEvidence::default()
    };
    let resolved = resolve_flow_identity(&no_path, &cache);
    assert_eq!(resolved.identity.app_keys, vec!["bundle:com.example.tool"]);
    let empty = resolve_flow_identity(&SourceIdentityEvidence::default(), &cache);
    assert!(empty.identity.app_keys.is_empty());
    assert_eq!(empty.trust, IdentityEvidenceTrust::Unidentified);

    // An unparseable audit token falls back to the extension's kernel-derived
    // snapshot path instead of inventing an identity.
    let bad_token = SourceIdentityEvidence {
        executable_path: Some("/usr/bin/true".to_owned()),
        audit_token: Some("00".repeat(32)),
        ..SourceIdentityEvidence::default()
    };
    let resolved = resolve_flow_identity(&bad_token, &cache);
    assert_eq!(resolved.identity.app_keys, vec!["path:/usr/bin/true"]);

    // Malformed paths never become identities.
    let bad_path = SourceIdentityEvidence {
        executable_path: Some("/usr/bin/../etc/passwd".to_owned()),
        ..SourceIdentityEvidence::default()
    };
    let resolved = resolve_flow_identity(&bad_path, &cache);
    assert!(resolved.identity.app_keys.is_empty());
}

// ── authenticated IPC bridge ────────────────────────────────────

#[tokio::test]
async fn ipc_rejects_missing_or_wrong_token_and_never_grants_flow_identity() {
    let _serialized = serialize_services().await;
    let dir = temp_dir("ipc-auth");
    let proxy = spawn_http_proxy().await;
    let echo = spawn_echo().await;
    let service = open_service(&dir).await;
    let mut profile = build_profile(proxy.addr, echo.addr.port());
    profile.inbound.transparent_enabled = true;
    service.save_profile(profile).await.unwrap();
    let outcome = service.set_connected(true, true).await.unwrap();
    assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    let bridge = service.start_transparent_bridge().await.unwrap();

    // Wrong token: rejected and no further request is processed.
    let (mut stream, reply) = hello(Path::new(&bridge.socket_path), "not-the-token").await;
    assert!(!reply.ok);
    assert_eq!(reply.error.as_deref(), Some("auth_failed"));
    let mut probe = serde_json::to_vec(&TransparentRequest::Evaluate {
        meta: meta_for(
            "flow-bad",
            TransparentTransport::Tcp,
            "127.0.0.1",
            echo.addr.port(),
            SourceIdentityEvidence::default(),
        ),
    })
    .unwrap();
    probe.push(b'\n');
    let _ = stream.write_all(&probe).await;
    assert!(read_line(&mut stream).await.is_none());

    // Missing token.
    let (_, reply) = hello(Path::new(&bridge.socket_path), "").await;
    assert!(!reply.ok);

    // Unterminated oversized hello line is closed without buffering forever.
    let mut raw = UnixStream::connect(Path::new(&bridge.socket_path))
        .await
        .unwrap();
    let chunk = vec![b'a'; 4096];
    for _ in 0..6 {
        if raw.write_all(&chunk).await.is_err() {
            break;
        }
    }
    let mut tail = Vec::new();
    let _ = tokio::time::timeout(Duration::from_secs(3), raw.read_to_end(&mut tail)).await;
    if !tail.is_empty() {
        let reply: TransparentAuthReply =
            serde_json::from_slice(tail.strip_suffix(b"\n").unwrap_or(&tail)).unwrap();
        assert!(!reply.ok);
        assert_eq!(reply.error.as_deref(), Some("bad_request"));
    }

    // Permission bits: private directory, socket and token file.
    let dir_mode = std::fs::metadata(Path::new(&bridge.socket_path).parent().unwrap())
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(dir_mode, 0o700);
    let token_mode = std::fs::metadata(Path::new(&bridge.token_path))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(token_mode, 0o600);
    let token = std::fs::read_to_string(Path::new(&bridge.token_path)).unwrap();
    assert_eq!(token.len(), 64);
    let socket_mode = std::fs::metadata(Path::new(&bridge.socket_path))
        .unwrap()
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(socket_mode & 0o077, 0);

    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn ipc_enforces_code_signature_requirement_for_extension_clients() {
    let _serialized = serialize_services().await;
    let dir = temp_dir("ipc-requirement");
    let proxy = spawn_http_proxy().await;
    let echo = spawn_echo().await;
    let service = open_service(&dir).await;
    service.set_transparent_bridge_options(TransparentBridgeOptions {
        peer_requirement: Some(
            "identifier \"com.muxlayer.transparent-extension\" and anchor apple generic and certificate leaf[subject.OU] = \"ZZZZZZZZZZ\""
                .to_owned(),
        ),
        tun_bypass_interface: Some("lo0".to_owned()),
    });
    let mut profile = build_profile(proxy.addr, echo.addr.port());
    profile.inbound.transparent_enabled = true;
    service.save_profile(profile).await.unwrap();
    service.set_connected(true, true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let token = std::fs::read_to_string(Path::new(&bridge.token_path)).unwrap();

    // The test process is not signed as the extension, so a valid token alone
    // is not enough while a requirement is configured.
    let (mut stream, reply) = hello(Path::new(&bridge.socket_path), &token).await;
    assert!(!reply.ok);
    assert_eq!(reply.error.as_deref(), Some("peer_signature_rejected"));
    let mut probe = serde_json::to_vec(&TransparentRequest::Evaluate {
        meta: meta_for(
            "flow-unsigned",
            TransparentTransport::Tcp,
            "127.0.0.1",
            echo.addr.port(),
            SourceIdentityEvidence::default(),
        ),
    })
    .unwrap();
    probe.push(b'\n');
    let _ = stream.write_all(&probe).await;
    assert!(read_line(&mut stream).await.is_none());

    // Malformed requirement fails closed at bridge start instead of silently
    // dropping authentication.
    service.stop_transparent_bridge().await.unwrap();
    service.set_transparent_bridge_options(TransparentBridgeOptions {
        peer_requirement: Some("not a valid requirement ((".to_owned()),
        tun_bypass_interface: Some("lo0".to_owned()),
    });
    assert!(service.start_transparent_bridge().await.is_err());

    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn ipc_evaluates_and_tunnels_tcp_flows_with_resolved_identity_and_policy_updates() {
    let _serialized = serialize_services().await;
    let dir = temp_dir("ipc-tcp");
    let proxy = spawn_http_proxy().await;
    let echo = spawn_echo().await;
    let app_root = dir.join("apps");
    std::fs::create_dir_all(&app_root).unwrap();
    let app_a_exe = fake_bundle(&app_root, "ExampleA", "com.example.app_a", "ExampleA");
    let app_a_bundle = Path::new(&app_a_exe)
        .parent()
        .unwrap()
        .parent()
        .unwrap()
        .parent()
        .unwrap();
    let app_a_helper = app_a_bundle.join("Contents/Resources/Spot.app/Contents/MacOS/Spot");
    let app_c_exe = fake_bundle(&app_root, "ExampleC", "com.example.app_c", "ExampleC");
    let app_d_exe = fake_bundle(&app_root, "ExampleD", "com.example.app_d", "ExampleD");

    let service = open_service(&dir).await;
    let mut profile = build_profile(proxy.addr, echo.addr.port());
    profile.inbound.transparent_enabled = true;
    service.save_profile(profile.clone()).await.unwrap();
    service.set_connected(true, true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let token = std::fs::read_to_string(Path::new(&bridge.token_path)).unwrap();

    let (mut control, auth) = hello(Path::new(&bridge.socket_path), &token).await;
    assert!(auth.ok, "{:?}", auth.error);
    assert_eq!(auth.protocol_version, TRANSPARENT_IPC_VERSION);
    assert!(auth.gateway_available);

    // Status request reports the live bridge view.
    write_line(&mut control, &TransparentRequest::Status).await;
    let line = read_line(&mut control).await.unwrap();
    let status: TransparentStatusReply = serde_json::from_slice(&line).unwrap();
    assert!(status.ok);
    assert!(status.gateway_available);
    assert_eq!(status.protocol_version, TRANSPARENT_IPC_VERSION);

    let echo_port = echo.addr.port();
    let helper_identity = SourceIdentityEvidence {
        executable_path: Some(app_a_helper.to_string_lossy().into_owned()),
        process_name: Some("Spot".to_owned()),
        pid: Some(999),
        ..SourceIdentityEvidence::default()
    };

    // Evaluate helper → parent bundle policy (fixed outbound).
    let decision = evaluate(
        &mut control,
        meta_for(
            "flow-eval-1",
            TransparentTransport::Tcp,
            "127.0.0.1",
            echo_port,
            helper_identity.clone(),
        ),
    )
    .await;
    assert!(decision.ok);
    let decision = decision.decision.unwrap();
    assert_eq!(decision.kind, TransparentDecisionKind::Tunnel);
    assert!(decision.managed);
    assert_eq!(decision.app_policy_id.as_deref(), Some("app_a"));
    assert_eq!(decision.outbound_label.as_deref(), Some("测试出口"));

    // Evaluate blocked app.
    let decision = evaluate(
        &mut control,
        meta_for(
            "flow-eval-2",
            TransparentTransport::Tcp,
            "127.0.0.1",
            echo_port,
            SourceIdentityEvidence {
                executable_path: Some(app_d_exe.clone()),
                ..SourceIdentityEvidence::default()
            },
        ),
    )
    .await
    .decision
    .unwrap();
    assert_eq!(decision.kind, TransparentDecisionKind::Reject);
    assert!(decision.managed);

    // Evaluate spoofed identity: claimed bundle id does not match path → unmanaged.
    let spoof = evaluate(
        &mut control,
        meta_for(
            "flow-eval-3",
            TransparentTransport::Tcp,
            "unmanaged.example",
            80,
            SourceIdentityEvidence {
                executable_path: Some("/usr/bin/true".to_owned()),
                bundle_id: Some("com.example.app_a".to_owned()),
                process_name: Some("ExampleA".to_owned()),
                ..SourceIdentityEvidence::default()
            },
        ),
    )
    .await
    .decision
    .unwrap();
    assert_eq!(spoof.kind, TransparentDecisionKind::PassThrough);
    assert!(!spoof.managed);

    // Evaluate direct app.
    let direct = evaluate(
        &mut control,
        meta_for(
            "flow-eval-4",
            TransparentTransport::Tcp,
            "unmanaged.example",
            80,
            SourceIdentityEvidence {
                executable_path: Some(app_c_exe.clone()),
                ..SourceIdentityEvidence::default()
            },
        ),
    )
    .await
    .decision
    .unwrap();
    assert_eq!(direct.kind, TransparentDecisionKind::Tunnel);
    assert_eq!(direct.outbound_kind.as_deref(), Some("direct"));

    // Invalid meta is rejected without touching the gateway.
    let bad = evaluate(
        &mut control,
        TransparentFlowMeta {
            protocol_version: 7,
            flow_id: "bad".to_owned(),
            transport: TransparentTransport::Tcp,
            remote_host: "127.0.0.1".to_owned(),
            remote_port: echo_port,
            remote_hostname: None,
            local_address: None,
            local_port: None,
            identity: SourceIdentityEvidence::default(),
        },
    )
    .await;
    assert!(!bad.ok);
    assert_eq!(bad.error.as_deref(), Some("invalid_flow"));

    // Open a TCP flow over a separate authenticated connection.
    let (mut flow, auth) = hello(Path::new(&bridge.socket_path), &token).await;
    assert!(auth.ok);
    write_line(
        &mut flow,
        &TransparentRequest::TcpFlow {
            meta: meta_for(
                "flow-tcp-1",
                TransparentTransport::Tcp,
                "127.0.0.1",
                echo_port,
                helper_identity.clone(),
            ),
        },
    )
    .await;
    let reply = read_flow_reply(&mut flow).await;
    assert!(reply.ok, "{:?}", reply.error);
    assert_eq!(reply.decision, TransparentDecisionKind::Tunnel);
    assert_eq!(reply.app_policy_id.as_deref(), Some("app_a"));
    let connection_id = reply.connection_id.unwrap();
    assert_eq!(proxy.hits.load(Ordering::SeqCst), 1);

    flow.write_all(b"hello via transparent").await.unwrap();
    let mut echoed = vec![0u8; 21];
    tokio::time::timeout(Duration::from_secs(3), flow.read_exact(&mut echoed))
        .await
        .expect("echo")
        .unwrap();
    assert_eq!(&echoed, b"hello via transparent");
    assert_eq!(echo.hits.load(Ordering::SeqCst), 1);

    // Live connection record is tagged transparent with the resolved policy.
    let snapshot = service.runtime().connections();
    let record = snapshot
        .connections
        .iter()
        .find(|conn| conn.id == connection_id)
        .expect("record");
    assert_eq!(record.ingress, "transparent");
    assert_eq!(record.app_policy_id.as_deref(), Some("app_a"));
    assert_eq!(record.app_key.as_deref(), Some("bundle:com.example.app_a"));
    assert_eq!(record.protocol.as_str(), "transparent_tcp");
    assert_eq!(record.outbound_label.as_deref(), Some("测试出口"));
    assert_eq!(record.upload_bytes, 21);
    assert_eq!(record.download_bytes, 21);

    // Save a new policy for app_a: fixed outbound → direct. New flows must use
    // the new decision without restarting the extension or gateway.
    let mut updated = profile.clone();
    updated.revision += 1;
    for policy in &mut updated.app_policies {
        if policy.id == "app_a" {
            policy.mode = AppPolicyMode::Direct;
            policy.target = None;
            policy.updated_at_ms += 1;
        }
    }
    service.save_profile(updated).await.unwrap();

    let (mut flow2, auth) = hello(Path::new(&bridge.socket_path), &token).await;
    assert!(auth.ok);
    write_line(
        &mut flow2,
        &TransparentRequest::TcpFlow {
            meta: meta_for(
                "flow-tcp-2",
                TransparentTransport::Tcp,
                "127.0.0.1",
                echo_port,
                helper_identity.clone(),
            ),
        },
    )
    .await;
    let reply2 = read_flow_reply(&mut flow2).await;
    assert!(reply2.ok, "{:?}", reply2.error);
    let second_id = reply2.connection_id.unwrap();
    flow2.write_all(b"new-policy").await.unwrap();
    let mut echoed2 = [0u8; 10];
    flow2.read_exact(&mut echoed2).await.unwrap();
    assert_eq!(&echoed2, b"new-policy");
    let record2 = service
        .runtime()
        .connections()
        .connections
        .into_iter()
        .find(|conn| conn.id == second_id)
        .unwrap();
    assert_eq!(record2.outbound_kind.as_deref(), Some("direct"));
    assert_eq!(proxy.hits.load(Ordering::SeqCst), 1);
    assert_eq!(echo.hits.load(Ordering::SeqCst), 2);

    // The first flow keeps its original outbound and now carries a second
    // chunk. Its record still shows the historical outbound label.
    flow.write_all(b"still-old").await.unwrap();
    let mut echoed3 = [0u8; 9];
    flow.read_exact(&mut echoed3).await.unwrap();
    assert_eq!(&echoed3, b"still-old");
    let old_record = service
        .runtime()
        .connections()
        .connections
        .into_iter()
        .find(|conn| conn.id == connection_id)
        .unwrap();
    assert_eq!(old_record.outbound_label.as_deref(), Some("测试出口"));
    assert_eq!(old_record.upload_bytes, 30);

    // Blocked app over the data plane is refused (not passed through) and
    // produces a rejected record.
    let (mut blocked, auth) = hello(Path::new(&bridge.socket_path), &token).await;
    assert!(auth.ok);
    write_line(
        &mut blocked,
        &TransparentRequest::TcpFlow {
            meta: meta_for(
                "flow-blocked",
                TransparentTransport::Tcp,
                "127.0.0.1",
                echo_port,
                SourceIdentityEvidence {
                    executable_path: Some(app_d_exe.clone()),
                    ..SourceIdentityEvidence::default()
                },
            ),
        },
    )
    .await;
    let reply = read_flow_reply(&mut blocked).await;
    assert!(!reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::Reject);
    assert!(reply
        .error
        .as_deref()
        .is_some_and(|text| text.contains("规则")));
    assert_eq!(echo.hits.load(Ordering::SeqCst), 2);

    // User disconnect of the managed connection closes the tunnel.
    assert!(service.runtime().disconnect_connection(connection_id));
    let mut sink = [0u8; 8];
    let read = tokio::time::timeout(Duration::from_secs(3), flow.read(&mut sink))
        .await
        .expect("disconnect closes flow")
        .unwrap_or(0);
    assert_eq!(read, 0);
    let snapshot = service.runtime().connections();
    let closed = snapshot
        .connections
        .iter()
        .find(|conn| conn.id == connection_id)
        .unwrap();
    assert_eq!(closed.status, ConnectionStatus::Closed);
    assert_eq!(closed.detail.as_deref(), Some("已由用户断开"));

    // Persisted flag and gateway stop tear the bridge down.
    let status = service.transparent_status().await.unwrap();
    assert!(status.enabled);
    assert!(status.bridge_running);
    service.set_connected(false, false).await.unwrap();
    let status = service.transparent_status().await.unwrap();
    assert!(!status.bridge_running);
    assert!(!status.gateway_ready);
    assert!(!Path::new(&bridge.socket_path).exists());
    assert!(!Path::new(&bridge.token_path).exists());
    // New connections cannot reach the removed socket.
    assert!(UnixStream::connect(Path::new(&bridge.socket_path))
        .await
        .is_err());
}

#[tokio::test]
async fn ipc_udp_flow_round_trips_and_refuses_unsupported_or_blocked_exits() {
    let _serialized = serialize_services().await;
    let dir = temp_dir("ipc-udp");
    let proxy = spawn_http_proxy().await;
    let echo = spawn_echo().await;
    let (udp_addr, udp_hits, udp_cancel) = spawn_udp_echo().await;
    let app_root = dir.join("apps");
    std::fs::create_dir_all(&app_root).unwrap();
    let app_c_exe = fake_bundle(&app_root, "ExampleC", "com.example.app_c", "ExampleC");
    let app_a_exe = fake_bundle(&app_root, "ExampleA", "com.example.app_a", "ExampleA");
    let app_d_exe = fake_bundle(&app_root, "ExampleD", "com.example.app_d", "ExampleD");

    let service = open_service(&dir).await;
    let mut profile = build_profile(proxy.addr, echo.addr.port());
    profile.inbound.transparent_enabled = true;
    service.save_profile(profile).await.unwrap();
    service.set_connected(true, true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let token = std::fs::read_to_string(Path::new(&bridge.token_path)).unwrap();
    let udp_port = udp_addr.port();

    // Direct app UDP flow round trip.
    let (mut flow, auth) = hello(Path::new(&bridge.socket_path), &token).await;
    assert!(auth.ok);
    write_line(
        &mut flow,
        &TransparentRequest::UdpFlow {
            meta: meta_for(
                "flow-udp-direct",
                TransparentTransport::Udp,
                "127.0.0.1",
                udp_port,
                SourceIdentityEvidence {
                    executable_path: Some(app_c_exe.clone()),
                    ..SourceIdentityEvidence::default()
                },
            ),
        },
    )
    .await;
    let reply = read_flow_reply(&mut flow).await;
    assert!(reply.ok, "{:?}", reply.error);
    assert_eq!(reply.app_policy_id.as_deref(), Some("app_c"));
    let connection_id = reply.connection_id.unwrap();

    let target = meshvia_gateway::proxy::ProxyTarget::new("127.0.0.1", udp_port).unwrap();
    let frame = encode_datagram_frame(&target, b"transparent-dns").unwrap();
    flow.write_all(&frame).await.unwrap();
    let mut length = [0u8; 4];
    flow.read_exact(&mut length).await.unwrap();
    let mut body = vec![0u8; u32::from_be_bytes(length) as usize];
    flow.read_exact(&mut body).await.unwrap();
    let (source, payload) = decode_datagram_frame(&body).unwrap();
    assert_eq!(source, target);
    assert_eq!(payload, b"transparent-dns");
    assert_eq!(udp_hits.load(Ordering::SeqCst), 1);
    let record = service
        .runtime()
        .connections()
        .connections
        .into_iter()
        .find(|conn| conn.id == connection_id)
        .unwrap();
    assert_eq!(record.protocol.as_str(), "transparent_udp");
    assert_eq!(record.ingress, "transparent");
    assert!(record.upload_bytes >= 14 && record.download_bytes >= 14);

    // TCP-only HTTP CONNECT outbound: refused up front, no direct UDP sent.
    let (mut flow, auth) = hello(Path::new(&bridge.socket_path), &token).await;
    assert!(auth.ok);
    write_line(
        &mut flow,
        &TransparentRequest::UdpFlow {
            meta: meta_for(
                "flow-udp-unsupported",
                TransparentTransport::Udp,
                "127.0.0.1",
                udp_port,
                SourceIdentityEvidence {
                    executable_path: Some(app_a_exe.clone()),
                    ..SourceIdentityEvidence::default()
                },
            ),
        },
    )
    .await;
    let reply = read_flow_reply(&mut flow).await;
    assert!(!reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::FailClosed);
    assert!(reply
        .error
        .as_deref()
        .is_some_and(|text| text.contains("UDP")));
    assert_eq!(udp_hits.load(Ordering::SeqCst), 1);

    // Blocked app: rejected without sending any datagram.
    let (mut flow, auth) = hello(Path::new(&bridge.socket_path), &token).await;
    assert!(auth.ok);
    write_line(
        &mut flow,
        &TransparentRequest::UdpFlow {
            meta: meta_for(
                "flow-udp-blocked",
                TransparentTransport::Udp,
                "127.0.0.1",
                udp_port,
                SourceIdentityEvidence {
                    executable_path: Some(app_d_exe.clone()),
                    ..SourceIdentityEvidence::default()
                },
            ),
        },
    )
    .await;
    let reply = read_flow_reply(&mut flow).await;
    assert!(!reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::Reject);
    assert_eq!(udp_hits.load(Ordering::SeqCst), 1);

    udp_cancel.cancel();
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn active_bridge_blocks_unsynchronized_profile_replacement() {
    let _serialized = serialize_services().await;
    let service = open_service(&temp_dir("switch")).await;
    let original = service.get_active_profile().unwrap();
    service.set_connected(true, false).await.unwrap();
    service.set_transparent_enabled(true).await.unwrap();
    assert!(service.create_profile("next").await.is_err());
    assert_eq!(service.get_active_profile().unwrap().id, original.id);
    let status = service.transparent_status().await.unwrap();
    assert!(status.enabled && status.bridge_running);
    service.set_transparent_enabled(false).await.unwrap();
    service.create_profile("next").await.unwrap();
    let status = service.transparent_status().await.unwrap();
    assert!(!status.enabled && !status.bridge_running);
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn transparent_enable_requires_running_gateway_and_closes_cleanly() {
    let _serialized = serialize_services().await;
    let dir = temp_dir("ipc-lifecycle");
    let proxy = spawn_http_proxy().await;
    let echo = spawn_echo().await;
    let service = open_service(&dir).await;
    let profile = build_profile(proxy.addr, echo.addr.port());
    service.save_profile(profile).await.unwrap();

    // Gateway not running yet: enabling transparent takeover is refused and
    // nothing is persisted.
    let error = service.set_transparent_enabled(true).await.unwrap_err();
    assert_eq!(error.code, "gateway_not_running");
    assert!(
        !service
            .get_active_profile()
            .unwrap()
            .inbound
            .transparent_enabled
    );
    let status = service.transparent_status().await.unwrap();
    assert!(status.platform_supported);
    assert!(!status.enabled);
    assert!(!status.bridge_running);

    // Start gateway, enable transparent mode → bridge starts and intent persists.
    service.set_connected(true, true).await.unwrap();
    let status = service.set_transparent_enabled(true).await.unwrap();
    assert!(status.enabled);
    assert!(status.bridge_running);
    assert!(status.gateway_ready);
    assert!(
        service
            .get_active_profile()
            .unwrap()
            .inbound
            .transparent_enabled
    );
    let info = status.bridge.expect("bridge info");
    assert!(Path::new(&info.socket_path).exists());
    assert!(Path::new(&info.token_path).exists());

    // Disable removes runtime files and persisted intent.
    let status = service.set_transparent_enabled(false).await.unwrap();
    assert!(!status.enabled);
    assert!(!status.bridge_running);
    assert!(!Path::new(&info.socket_path).exists());
    assert!(!Path::new(&info.token_path).exists());
    assert!(
        !service
            .get_active_profile()
            .unwrap()
            .inbound
            .transparent_enabled
    );

    // Re-enable and shutdown_cleanup must remove artifacts too.
    let status = service.set_transparent_enabled(true).await.unwrap();
    let info = status.bridge.unwrap();
    assert!(Path::new(&info.socket_path).exists());
    let report = service.shutdown_cleanup().await;
    assert!(report.gateway_stopped);
    assert!(!Path::new(&info.socket_path).exists());
    assert!(!Path::new(&info.token_path).exists());
}

#[tokio::test]
async fn ipc_bridge_enforces_connection_limit_and_rejects_second_bridge_instance() {
    let _serialized = serialize_services().await;
    let dir = temp_dir("ipc-limits");
    let proxy = spawn_http_proxy().await;
    let echo = spawn_echo().await;
    let app_root = dir.join("apps");
    std::fs::create_dir_all(&app_root).unwrap();
    let app_a_exe = fake_bundle(&app_root, "ExampleA", "com.example.app_a", "ExampleA");

    let service = open_service(&dir).await;
    let mut profile = build_profile(proxy.addr, echo.addr.port());
    for policy in &mut profile.app_policies {
        if policy.id == "app_a" {
            policy.max_connections = Some(1);
        }
    }
    profile.inbound.transparent_enabled = true;
    service.save_profile(profile).await.unwrap();
    service.set_connected(true, true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let token = std::fs::read_to_string(Path::new(&bridge.token_path)).unwrap();

    let identity = SourceIdentityEvidence {
        executable_path: Some(app_a_exe.clone()),
        ..SourceIdentityEvidence::default()
    };
    let (mut first, auth) = hello(Path::new(&bridge.socket_path), &token).await;
    assert!(auth.ok);
    write_line(
        &mut first,
        &TransparentRequest::TcpFlow {
            meta: meta_for(
                "flow-limit-1",
                TransparentTransport::Tcp,
                "127.0.0.1",
                echo.addr.port(),
                identity.clone(),
            ),
        },
    )
    .await;
    let reply = read_flow_reply(&mut first).await;
    assert!(reply.ok, "{:?}", reply.error);

    // Second concurrent flow for the same policy exceeds max_connections=1.
    let (mut second, auth) = hello(Path::new(&bridge.socket_path), &token).await;
    assert!(auth.ok);
    write_line(
        &mut second,
        &TransparentRequest::TcpFlow {
            meta: meta_for(
                "flow-limit-2",
                TransparentTransport::Tcp,
                "127.0.0.1",
                echo.addr.port(),
                identity.clone(),
            ),
        },
    )
    .await;
    let reply = read_flow_reply(&mut second).await;
    assert!(!reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::FailClosed);
    assert_eq!(reply.error.as_deref(), Some("max_connections_reached"));

    // Starting the bridge again on the same service is idempotent.
    let info = service.start_transparent_bridge().await.unwrap();
    assert_eq!(info.socket_path, bridge.socket_path);

    let status = service.transparent_bridge_status();
    assert!(status.connected_clients >= 1);

    drop(first);
    drop(second);
    service.set_connected(false, false).await.unwrap();
}

#[tokio::test]
async fn bridge_refuses_to_replace_a_live_socket() {
    let _serialized = serialize_services().await;
    let dir = temp_dir("ipc-live-socket");
    let proxy = spawn_http_proxy().await;
    let echo = spawn_echo().await;
    let _ = &proxy;
    let dir_for_socket = dir.join("transparent");
    std::fs::create_dir_all(&dir_for_socket).unwrap();
    let live_listener =
        std::os::unix::net::UnixListener::bind(dir_for_socket.join("bridge.sock")).unwrap();

    let service = open_service(&dir).await;
    let mut profile = build_profile(proxy.addr, echo.addr.port());
    profile.inbound.transparent_enabled = false;
    service.save_profile(profile).await.unwrap();
    service.set_connected(true, true).await.unwrap();
    let error = service.start_transparent_bridge().await.unwrap_err();
    assert_eq!(error.code, "bridge_already_running");
    // The pre-existing socket is untouched.
    assert!(dir_for_socket.join("bridge.sock").exists());
    drop(live_listener);
    service.set_connected(false, false).await.unwrap();
}

#[test]
fn transparent_identity_sanitizer_is_shared_by_bridge() {
    let identity = TransparentIdentity {
        app_keys: vec!["bundle:com.example.app_a".to_owned(), "bad\nkey".to_owned()],
        process_names: vec!["Spot".to_owned()],
        app_label: Some("Example".to_owned()),
        process_pid: Some(0),
        executable_path: Some("/usr/bin/../bad".to_owned()),
    }
    .sanitized();
    assert_eq!(identity.app_keys, vec!["bundle:com.example.app_a"]);
    assert_eq!(identity.process_names, vec!["Spot"]);
    assert!(identity.process_pid.is_none());
    assert!(identity.executable_path.is_none());
}

fn checksum16(bytes: &[u8]) -> u16 {
    let mut sum = 0u32;
    let mut chunks = bytes.chunks_exact(2);
    for chunk in &mut chunks {
        sum += u32::from(u16::from_be_bytes([chunk[0], chunk[1]]));
    }
    if let Some(&last) = chunks.remainder().first() {
        sum += u32::from(last) << 8;
    }
    while (sum >> 16) != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

fn ipv4_tcp_syn() -> Vec<u8> {
    let src = [10u8, 255, 0, 2];
    let dst = [127u8, 0, 0, 1];
    let mut tcp = vec![0u8; 20];
    tcp[0..2].copy_from_slice(&40_000u16.to_be_bytes());
    tcp[2..4].copy_from_slice(&9u16.to_be_bytes());
    tcp[4..8].copy_from_slice(&1000u32.to_be_bytes());
    tcp[12] = 0x50;
    tcp[13] = 0x02;
    tcp[14..16].copy_from_slice(&65_535u16.to_be_bytes());
    let mut pseudo = Vec::new();
    pseudo.extend_from_slice(&src);
    pseudo.extend_from_slice(&dst);
    pseudo.push(0);
    pseudo.push(6);
    pseudo.extend_from_slice(&(tcp.len() as u16).to_be_bytes());
    pseudo.extend_from_slice(&tcp);
    let tcp_checksum = checksum16(&pseudo);
    tcp[16..18].copy_from_slice(&tcp_checksum.to_be_bytes());

    let mut packet = vec![0u8; 40];
    packet[0] = 0x45;
    packet[2..4].copy_from_slice(&40u16.to_be_bytes());
    packet[6..8].copy_from_slice(&0x4000u16.to_be_bytes());
    packet[8] = 64;
    packet[9] = 6;
    packet[12..16].copy_from_slice(&src);
    packet[16..20].copy_from_slice(&dst);
    let ip_checksum = checksum16(&packet[..20]);
    packet[10..12].copy_from_slice(&ip_checksum.to_be_bytes());
    packet[20..].copy_from_slice(&tcp);
    packet
}

#[tokio::test]
async fn authenticated_bridge_tun_session_exchanges_raw_packets() {
    let _serialized = serialize_services().await;
    let dir = temp_dir("tun-bridge");
    let proxy = spawn_http_proxy().await;
    let echo = spawn_echo().await;
    let service = open_service(&dir).await;
    let mut profile = build_profile(proxy.addr, echo.addr.port());
    profile.inbound.transparent_enabled = true;
    service.save_profile(profile).await.unwrap();
    let outcome = service.set_connected(true, true).await.unwrap();
    assert!(outcome.warnings.is_empty(), "{:?}", outcome.warnings);
    let bridge = service.start_transparent_bridge().await.unwrap();
    let token = std::fs::read_to_string(&bridge.token_path).unwrap();

    let (mut stream, auth) = hello(Path::new(&bridge.socket_path), &token).await;
    assert!(auth.ok, "authenticated bridge hello");
    assert!(auth.gateway_available);
    write_line(&mut stream, &TransparentRequest::TunSession).await;
    let line = read_line(&mut stream)
        .await
        .expect("TUN session acknowledgement");
    let ack: TunSessionReply = serde_json::from_slice(&line).unwrap();
    assert!(ack.ok, "TUN session rejected: {:?}", ack.error);
    assert_eq!(
        meshvia_connect::platform::outbound_bypass_interface().as_deref(),
        Some("lo0"),
        "bridge must require physical outbound binding while TUN owns the route"
    );

    let syn = ipv4_tcp_syn();
    stream
        .write_all(&(syn.len() as u32).to_be_bytes())
        .await
        .unwrap();
    stream.write_all(&syn).await.unwrap();
    stream.flush().await.unwrap();

    let mut length = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut length))
        .await
        .expect("TUN reply length before timeout")
        .expect("TUN reply length");
    let reply_len = u32::from_be_bytes(length) as usize;
    assert!((40..=65_535).contains(&reply_len));
    let mut reply = vec![0u8; reply_len];
    tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut reply))
        .await
        .expect("TUN reply body before timeout")
        .expect("TUN reply body");
    assert_eq!(reply[0] >> 4, 4);
    assert_eq!(reply[9], 6, "reply is TCP");
    assert_eq!(&reply[12..16], &[127, 0, 0, 1]);
    assert_eq!(&reply[16..20], &[10, 255, 0, 2]);
    let tcp = &reply[20..];
    assert_eq!(u16::from_be_bytes([tcp[0], tcp[1]]), 9);
    assert_eq!(u16::from_be_bytes([tcp[2], tcp[3]]), 40_000);
    assert_eq!(tcp[13] & 0x12, 0x12, "SYN-ACK flags");
    // Dropping the authenticated stream ends the tunnel session cleanly and
    // releases the process-global outbound bypass.
    drop(stream);
    let cleared = tokio::time::timeout(Duration::from_secs(3), async {
        while meshvia_connect::platform::outbound_bypass_interface().is_some() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await;
    assert!(
        cleared.is_ok(),
        "TUN outbound bypass must clear after session close"
    );
}
