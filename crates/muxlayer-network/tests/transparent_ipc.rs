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
                        // A remote test destination stays on the local echo server.
                        let authority = authority.replace("192.0.2.10:", "127.0.0.1:");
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

#[cfg(target_os = "macos")]
#[test]
fn extension_snapshot_resolves_the_nested_bundle_executable() {
    let dir = temp_dir("code-path");
    let resources = dir.join("Main.app/Contents/Resources");
    fake_bundle(&dir, "Main", "com.example.main", "Main");
    let helper = fake_bundle(&resources, "Spot", "com.example.helper", "ChatGPT Dot");
    std::fs::write(&helper, b"").unwrap();
    let evidence = SourceIdentityEvidence {
        executable_path: Some(resources.join("Spot.app").to_string_lossy().into_owned()),
        signing_identifier: Some("com.example.helper".to_owned()),
        ..SourceIdentityEvidence::default()
    };
    let resolved = resolve_flow_identity(&evidence, &BundleIdCache::new());
    std::fs::remove_dir_all(dir).unwrap();
    assert_eq!(
        resolved.identity.executable_path.as_deref(),
        Some(helper.as_str())
    );
    assert_eq!(resolved.trust, IdentityEvidenceTrust::ExtensionSnapshot);
    assert_eq!(resolved.identity.process_names, ["ChatGPT Dot", "Main"]);
    assert_eq!(
        resolved.identity.app_keys,
        [
            "bundle:com.example.main".to_owned(),
            format!("path:{}", resources.join("Spot.app").display()),
            format!("path:{helper}")
        ]
    );
}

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
    let legacy_dir = app_root.join("Legacy.app");
    let legacy_exec = fake_bundle(&app_root, "Legacy", "com.example.legacy", "Legacy Binary");
    std::fs::write(legacy_exec, b"").unwrap();
    let mut legacy_policy = profile
        .app_policy_by_identity("bundle:com.example.app_d")
        .unwrap()
        .clone();
    legacy_policy.id = "legacy_block".into();
    legacy_policy.identity_key = format!("path:{}", legacy_dir.display());
    profile.app_policies.push(legacy_policy);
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
            "192.0.2.10",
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

    // A pre-existing policy on the exact directory returned by SecCodeCopyPath
    // must remain effective when the executable can now be resolved.
    let legacy = evaluate(
        &mut control,
        meta_for(
            "flow-eval-legacy",
            TransparentTransport::Tcp,
            "unmanaged.example",
            443,
            SourceIdentityEvidence {
                executable_path: Some(legacy_dir.to_string_lossy().into_owned()),
                ..SourceIdentityEvidence::default()
            },
        ),
    )
    .await
    .decision
    .unwrap();
    assert_eq!(legacy.kind, TransparentDecisionKind::Reject);
    assert_eq!(legacy.app_policy_id.as_deref(), Some("legacy_block"));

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
                "192.0.2.10",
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
                "192.0.2.10",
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
async fn app_connections_disconnect_in_batch_by_identity() {
    let _serialized = serialize_services().await;
    let dir = temp_dir("batch-disconnect");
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

    let service = open_service(&dir).await;
    let mut profile = build_profile(proxy.addr, echo.addr.port());
    profile.inbound.transparent_enabled = true;
    service.save_profile(profile).await.unwrap();
    service.set_connected(true, true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let token = std::fs::read_to_string(Path::new(&bridge.token_path)).unwrap();
    let echo_port = echo.addr.port();
    let helper_identity = SourceIdentityEvidence {
        executable_path: Some(app_a_helper.to_string_lossy().into_owned()),
        process_name: Some("Spot".to_owned()),
        pid: Some(999),
        ..SourceIdentityEvidence::default()
    };

    let mut app_a_flows = Vec::new();
    for flow_id in ["batch-1", "batch-2"] {
        let (mut flow, auth) = hello(Path::new(&bridge.socket_path), &token).await;
        assert!(auth.ok);
        write_line(
            &mut flow,
            &TransparentRequest::TcpFlow {
                meta: meta_for(
                    flow_id,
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
        flow.write_all(b"x").await.unwrap();
        let mut echoed = [0u8; 1];
        flow.read_exact(&mut echoed).await.unwrap();
        app_a_flows.push((flow, reply.connection_id.unwrap()));
    }

    let (mut other_flow, auth) = hello(Path::new(&bridge.socket_path), &token).await;
    assert!(auth.ok);
    write_line(
        &mut other_flow,
        &TransparentRequest::TcpFlow {
            meta: meta_for(
                "batch-other",
                TransparentTransport::Tcp,
                "127.0.0.1",
                echo_port,
                SourceIdentityEvidence {
                    executable_path: Some(app_c_exe.clone()),
                    ..SourceIdentityEvidence::default()
                },
            ),
        },
    )
    .await;
    let other_reply = read_flow_reply(&mut other_flow).await;
    assert!(other_reply.ok, "{:?}", other_reply.error);
    let other_id = other_reply.connection_id.unwrap();
    other_flow.write_all(b"y").await.unwrap();
    let mut other_echoed = [0u8; 1];
    other_flow.read_exact(&mut other_echoed).await.unwrap();

    let removed = service.disconnect_app_connections("bundle:com.example.app_a");
    assert_eq!(
        removed, 2,
        "both active connections of app A must be closed"
    );
    for (mut flow, _id) in app_a_flows {
        let mut sink = [0u8; 4];
        let read = tokio::time::timeout(Duration::from_secs(3), flow.read(&mut sink))
            .await
            .expect("batch disconnect closes flow")
            .unwrap_or(0);
        assert_eq!(read, 0);
    }
    let snapshot = service.runtime().connections();
    for conn in snapshot
        .connections
        .iter()
        .filter(|conn| conn.app_key.as_deref() == Some("bundle:com.example.app_a"))
    {
        assert_eq!(conn.status, ConnectionStatus::Closed);
        assert_eq!(conn.detail.as_deref(), Some("已由用户断开"));
    }
    let other = snapshot
        .connections
        .iter()
        .find(|conn| conn.id == other_id)
        .expect("other app connection remains tracked");
    assert_eq!(other.status, ConnectionStatus::Active);
    assert_eq!(
        service.disconnect_app_connections("bundle:com.example.app_a"),
        0
    );
    assert_eq!(
        service.disconnect_app_connections("bundle:com.example.none"),
        0
    );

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

// ── Debug TUN simulator end-to-end packet flow ─────────────────────

#[cfg(test)]
mod dev_tun_sim_e2e {
    use super::*;
    use async_trait::async_trait;
    use std::collections::{HashMap, VecDeque};
    use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
    use std::time::Duration;

    use meshvia_gateway::connections::ConnectionStatus;
    use meshvia_gateway::dns_wire::{build_question_response, parse_query};
    use meshvia_gateway::domain::FakeIpPool;
    use meshvia_gateway::inbound::{DnsRecordResult, HostResolver};
    use meshvia_types::{ErrorCode, MeshError};
    use muxlayer_network::config::{Rule, RuleKind, Target};
    use smoltcp::iface::{Config as SmolConfig, Interface, SocketHandle, SocketSet};
    use smoltcp::phy::{
        ChecksumCapabilities, Device, DeviceCapabilities, Medium, RxToken, TxToken,
    };
    use smoltcp::socket::{tcp, udp, udp::UdpMetadata};
    use smoltcp::time::Instant as SmolInstant;
    use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr, IpEndpoint, Ipv4Address, Ipv6Address};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::sync::mpsc;

    const PEER_V4: Ipv4Addr = Ipv4Addr::new(10, 255, 0, 2);
    const PEER_V6: Ipv6Addr = Ipv6Addr::new(0x2001, 0xdb8, 0xffff, 0, 0, 0, 0, 2);

    fn test_v4(address: Ipv4Addr) -> Ipv4Address {
        let octets = address.octets();
        Ipv4Address::new(octets[0], octets[1], octets[2], octets[3])
    }

    fn test_v6(address: Ipv6Addr) -> Ipv6Address {
        let octets = address.octets();
        Ipv6Address::new(
            u16::from_be_bytes([octets[0], octets[1]]),
            u16::from_be_bytes([octets[2], octets[3]]),
            u16::from_be_bytes([octets[4], octets[5]]),
            u16::from_be_bytes([octets[6], octets[7]]),
            u16::from_be_bytes([octets[8], octets[9]]),
            u16::from_be_bytes([octets[10], octets[11]]),
            u16::from_be_bytes([octets[12], octets[13]]),
            u16::from_be_bytes([octets[14], octets[15]]),
        )
    }

    fn test_ip(address: IpAddr) -> IpAddress {
        match address {
            IpAddr::V4(value) => IpAddress::Ipv4(test_v4(value)),
            IpAddr::V6(value) => IpAddress::Ipv6(test_v6(value)),
        }
    }

    struct PeerDevice {
        rx: VecDeque<Vec<u8>>,
        tx: VecDeque<Vec<u8>>,
        mtu: usize,
    }

    struct PeerRx(Vec<u8>);

    impl RxToken for PeerRx {
        fn consume<R, F>(self, f: F) -> R
        where
            F: FnOnce(&[u8]) -> R,
        {
            f(&self.0)
        }
    }

    struct PeerTx<'a>(&'a mut VecDeque<Vec<u8>>);

    impl TxToken for PeerTx<'_> {
        fn consume<R, F>(self, len: usize, f: F) -> R
        where
            F: FnOnce(&mut [u8]) -> R,
        {
            let mut buffer = vec![0u8; len];
            let result = f(&mut buffer);
            if len > 0 && self.0.len() < 4096 {
                self.0.push_back(buffer);
            }
            result
        }
    }

    impl Device for PeerDevice {
        type RxToken<'a> = PeerRx;
        type TxToken<'a> = PeerTx<'a>;

        fn receive(
            &mut self,
            _timestamp: SmolInstant,
        ) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
            let packet = self.rx.pop_front()?;
            Some((PeerRx(packet), PeerTx(&mut self.tx)))
        }

        fn transmit(&mut self, _timestamp: SmolInstant) -> Option<Self::TxToken<'_>> {
            if self.tx.len() >= 4096 {
                return None;
            }
            Some(PeerTx(&mut self.tx))
        }

        #[allow(clippy::field_reassign_with_default)]
        fn capabilities(&self) -> DeviceCapabilities {
            let mut capabilities = DeviceCapabilities::default();
            capabilities.medium = Medium::Ip;
            capabilities.max_transmission_unit = self.mtu;
            capabilities.checksum = ChecksumCapabilities::default();
            capabilities
        }
    }

    struct PeerStack {
        iface: Interface,
        device: PeerDevice,
        sockets: SocketSet<'static>,
        next_port: u16,
    }

    impl PeerStack {
        fn new() -> Self {
            let mut device = PeerDevice {
                rx: VecDeque::new(),
                tx: VecDeque::new(),
                mtu: 1500,
            };
            let mut config = SmolConfig::new(HardwareAddress::Ip);
            config.random_seed = 0x5eed_1234;
            let mut iface = Interface::new(config, &mut device, SmolInstant::now());
            iface.update_ip_addrs(|addresses| {
                addresses
                    .push(IpCidr::new(IpAddress::Ipv4(test_v4(PEER_V4)), 32))
                    .unwrap();
                addresses
                    .push(IpCidr::new(IpAddress::Ipv6(test_v6(PEER_V6)), 128))
                    .unwrap();
            });
            iface
                .routes_mut()
                .add_default_ipv4_route(test_v4(PEER_V4))
                .unwrap();
            iface
                .routes_mut()
                .add_default_ipv6_route(test_v6(PEER_V6))
                .unwrap();
            Self {
                iface,
                device,
                sockets: SocketSet::new(Vec::new()),
                next_port: 40_000,
            }
        }

        fn alloc_port(&mut self) -> u16 {
            let port = self.next_port;
            self.next_port = if self.next_port >= 60_000 {
                40_001
            } else {
                self.next_port + 1
            };
            port
        }

        fn tcp_connect(&mut self, remote: SocketAddr, buffer_bytes: usize) -> SocketHandle {
            let mut socket = tcp::Socket::new(
                tcp::SocketBuffer::new(vec![0u8; buffer_bytes]),
                tcp::SocketBuffer::new(vec![0u8; buffer_bytes]),
            );
            socket.set_nagle_enabled(false);
            let local_port = self.alloc_port();
            let endpoint = IpEndpoint {
                addr: test_ip(remote.ip()),
                port: remote.port(),
            };
            socket
                .connect(self.iface.context(), endpoint, local_port)
                .expect("peer TCP connect");
            self.sockets.add(socket)
        }

        fn tcp(&mut self, handle: SocketHandle) -> &mut tcp::Socket<'static> {
            self.sockets.get_mut::<tcp::Socket>(handle)
        }

        fn udp_bind(&mut self, port: u16, buffer_bytes: usize) -> SocketHandle {
            let rx_buffer = udp::PacketBuffer::new(
                (0..128)
                    .map(|_| udp::PacketMetadata::EMPTY)
                    .collect::<Vec<_>>(),
                vec![0u8; buffer_bytes],
            );
            let tx_buffer = udp::PacketBuffer::new(
                (0..128)
                    .map(|_| udp::PacketMetadata::EMPTY)
                    .collect::<Vec<_>>(),
                vec![0u8; buffer_bytes],
            );
            let mut socket = udp::Socket::new(rx_buffer, tx_buffer);
            socket.bind(port).expect("peer UDP bind");
            self.sockets.add(socket)
        }

        fn udp(&mut self, handle: SocketHandle) -> &mut udp::Socket<'static> {
            self.sockets.get_mut::<udp::Socket>(handle)
        }

        fn poll(&mut self) -> Vec<Vec<u8>> {
            let _ = self
                .iface
                .poll(SmolInstant::now(), &mut self.device, &mut self.sockets);
            self.device.tx.drain(..).collect()
        }

        fn push_incoming(&mut self, packets: impl IntoIterator<Item = Vec<u8>>) {
            for packet in packets {
                if self.device.rx.len() < 4096 {
                    self.device.rx.push_back(packet);
                }
            }
        }
    }

    /// A CONNECT proxy that forwards every authority to the controlled echo
    /// backend, so Fake-IP domain targets are reachable without real DNS.
    struct MappingProxy {
        addr: SocketAddr,
        authorities: Arc<Mutex<Vec<String>>>,
        cancel: CancellationToken,
    }

    impl Drop for MappingProxy {
        fn drop(&mut self) {
            self.cancel.cancel();
        }
    }

    async fn spawn_mapping_proxy(backend: SocketAddr) -> MappingProxy {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let authorities = Arc::new(Mutex::new(Vec::new()));
        let record = authorities.clone();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = token.cancelled() => break,
                    incoming = listener.accept() => {
                        let Ok((mut stream, _)) = incoming else { break };
                        let record = record.clone();
                        tokio::spawn(async move {
                            let mut head = Vec::new();
                            let mut byte = [0u8; 1];
                            while !head.ends_with(b"\r\n\r\n") && head.len() < 16 * 1024 {
                                if stream.read_exact(&mut byte).await.is_err() { return; }
                                head.push(byte[0]);
                            }
                            let text = String::from_utf8_lossy(&head);
                            let first = text.lines().next().unwrap_or("");
                            if !first.starts_with("CONNECT ") { return; }
                            let Some(authority) = first.split_whitespace().nth(1) else { return; };
                            record.lock().unwrap().push(authority.to_owned());
                            let Ok(mut upstream) = TcpStream::connect(backend).await else { return; };
                            if stream.write_all(b"HTTP/1.1 200 Connection established\r\n\r\n").await.is_err() { return; }
                            let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
                        });
                    }
                }
            }
        });
        MappingProxy {
            addr,
            authorities,
            cancel,
        }
    }

    async fn spawn_tcp_echo_on(bind: &str) -> TestServer {
        let listener = TcpListener::bind(bind).await.unwrap();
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
                                if read == 0 { break; }
                                if stream.write_all(&buffer[..read]).await.is_err() { break; }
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

    async fn spawn_udp_echo_on(bind: &str) -> (SocketAddr, Arc<AtomicUsize>, CancellationToken) {
        let socket = UdpSocket::bind(bind).await.unwrap();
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

    #[derive(Default)]
    struct TestResolver {
        records: Mutex<HashMap<String, DnsRecordResult>>,
        resolve_calls: Mutex<Vec<String>>,
    }

    impl TestResolver {
        fn record(&self, host: &str, address: &str, ttl: u32) {
            let address: IpAddr = address.parse().unwrap();
            self.records.lock().unwrap().insert(
                host.to_owned(),
                DnsRecordResult {
                    rcode: 0,
                    addresses: vec![address],
                    cname_chain: Vec::new(),
                    ttl_seconds: ttl,
                    cached: false,
                },
            );
        }
    }

    #[async_trait]
    impl HostResolver for TestResolver {
        async fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, MeshError> {
            if let Ok(address) = host.parse::<IpAddr>() {
                return Ok(vec![address]);
            }
            self.records
                .lock()
                .unwrap()
                .get(host)
                .map(|record| record.addresses.clone())
                .ok_or_else(|| {
                    MeshError::with_context(ErrorCode::DnsResolutionFailed, "test resolver miss")
                })
        }

        async fn resolve_dns(
            &self,
            host: &str,
            _qtype: u16,
            _upstream_hint: Option<SocketAddr>,
            _prefer_tcp: bool,
        ) -> Result<DnsRecordResult, MeshError> {
            self.resolve_calls.lock().unwrap().push(host.to_owned());
            Ok(self
                .records
                .lock()
                .unwrap()
                .get(host)
                .cloned()
                .unwrap_or(DnsRecordResult {
                    rcode: 3,
                    addresses: Vec::new(),
                    cname_chain: Vec::new(),
                    ttl_seconds: 60,
                    cached: false,
                }))
        }

        async fn forward_dns(
            &self,
            query: &[u8],
            _host: &str,
            _upstream_hint: Option<SocketAddr>,
            _prefer_tcp: bool,
        ) -> Result<Vec<u8>, MeshError> {
            let question = parse_query(query).map_err(|_| {
                MeshError::with_context(ErrorCode::DnsResolutionFailed, "invalid DNS query")
            })?;
            Ok(build_question_response(&question, 0, &[], false))
        }

        fn is_local_domain(&self, _host: &str) -> bool {
            false
        }
    }

    struct BridgePeer {
        peer: PeerStack,
        rx: mpsc::Receiver<Vec<u8>>,
        tx: mpsc::Sender<Vec<u8>>,
        reader: tokio::task::JoinHandle<()>,
        writer: tokio::task::JoinHandle<()>,
    }

    impl BridgePeer {
        async fn connect(socket_path: &Path, token: &str) -> Self {
            let mut stream = UnixStream::connect(socket_path).await.unwrap();
            write_line(
                &mut stream,
                &TransparentHello {
                    version: TRANSPARENT_IPC_VERSION,
                    token: token.to_owned(),
                    client: "muxlayer-dev-tun-sim".to_owned(),
                },
            )
            .await;
            let line = read_line(&mut stream).await.expect("dev sim auth reply");
            let auth: TransparentAuthReply = serde_json::from_slice(&line).unwrap();
            assert!(auth.ok, "dev simulator bridge auth rejected");
            assert!(auth.gateway_available, "gateway must be available");
            write_line(&mut stream, &TransparentRequest::TunSession).await;
            let line = read_line(&mut stream).await.expect("tun_session ack");
            let ack: TunSessionReply = serde_json::from_slice(&line).unwrap();
            assert!(ack.ok, "tun_session rejected: {:?}", ack.error);

            let (mut read_half, mut write_half) = tokio::io::split(stream);
            let (tx, rx) = mpsc::channel::<Vec<u8>>(1024);
            let (out_tx, mut out_rx) = mpsc::channel::<Vec<u8>>(1024);
            let reader = tokio::spawn(async move {
                loop {
                    let mut length = [0u8; 4];
                    if read_half.read_exact(&mut length).await.is_err() {
                        break;
                    }
                    let length = u32::from_be_bytes(length) as usize;
                    if length == 0 || length > 65_535 {
                        break;
                    }
                    let mut packet = vec![0u8; length];
                    if read_half.read_exact(&mut packet).await.is_err() {
                        break;
                    }
                    if tx.send(packet).await.is_err() {
                        break;
                    }
                }
            });
            let writer = tokio::spawn(async move {
                while let Some(packet) = out_rx.recv().await {
                    if write_half
                        .write_all(&(packet.len() as u32).to_be_bytes())
                        .await
                        .is_err()
                    {
                        break;
                    }
                    if write_half.write_all(&packet).await.is_err() {
                        break;
                    }
                    if write_half.flush().await.is_err() {
                        break;
                    }
                }
                let _ = write_half.shutdown().await;
            });
            Self {
                peer: PeerStack::new(),
                rx,
                tx: out_tx,
                reader,
                writer,
            }
        }

        async fn pump_until(
            &mut self,
            timeout: Duration,
            mut condition: impl FnMut(&mut PeerStack) -> bool,
        ) -> bool {
            let deadline = tokio::time::Instant::now() + timeout;
            loop {
                while let Ok(packet) = self.rx.try_recv() {
                    self.peer.push_incoming([packet]);
                }
                let outgoing = self.peer.poll();
                for packet in outgoing {
                    match self.tx.try_send(packet) {
                        Ok(()) => {}
                        Err(mpsc::error::TrySendError::Full(packet)) => {
                            let _ = self.tx.send(packet).await;
                        }
                        Err(mpsc::error::TrySendError::Closed(_)) => break,
                    }
                }
                if condition(&mut self.peer) {
                    return true;
                }
                if tokio::time::Instant::now() >= deadline {
                    return false;
                }
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        }

        fn send_udp(&mut self, handle: SocketHandle, target: SocketAddr, payload: &[u8]) {
            self.peer
                .udp(handle)
                .send_slice(
                    payload,
                    UdpMetadata::from(IpEndpoint {
                        addr: test_ip(target.ip()),
                        port: target.port(),
                    }),
                )
                .expect("peer UDP send");
        }

        async fn close(self) {
            // Dropping the writer sender shuts down the framed stream; the
            // bridge then ends the TUN session and releases its bypass state.
            drop(self.tx);
            let _ = tokio::time::timeout(Duration::from_secs(2), self.writer).await;
            let _ = tokio::time::timeout(Duration::from_secs(2), self.reader).await;
        }
    }

    fn tcp_echo_roundtrip(
        handle: SocketHandle,
        payload: &[u8],
    ) -> impl FnMut(&mut PeerStack) -> bool {
        let mut received = Vec::new();
        let payload = payload.to_vec();
        move |peer: &mut PeerStack| {
            let socket = peer.tcp(handle);
            let mut buffer = [0u8; 1024];
            while socket.can_recv() {
                let Ok(count) = socket.recv_slice(&mut buffer) else {
                    break;
                };
                if count == 0 {
                    break;
                }
                received.extend_from_slice(&buffer[..count]);
            }
            received == payload[..]
        }
    }

    fn rule(id: &str, kind: RuleKind, value: String, target: Target) -> Rule {
        Rule {
            id: id.to_owned(),
            kind,
            value,
            target,
            no_resolve: false,
            enabled: true,
        }
    }

    fn dns_query_bytes(id: u16, name: &str, qtype: u16) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&id.to_be_bytes());
        out.extend_from_slice(&0x0100u16.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        for label in name.split('.') {
            out.push(label.len() as u8);
            out.extend_from_slice(label.as_bytes());
        }
        out.push(0);
        out.extend_from_slice(&qtype.to_be_bytes());
        out.extend_from_slice(&1u16.to_be_bytes());
        out
    }

    fn parse_first_a_address(response: &[u8]) -> Option<IpAddr> {
        if response.len() < 12 {
            return None;
        }
        let qdcount = usize::from(u16::from_be_bytes([response[4], response[5]]));
        let ancount = usize::from(u16::from_be_bytes([response[6], response[7]]));
        let mut pos = 12usize;
        for _ in 0..qdcount {
            while pos < response.len() && response[pos] != 0 {
                if response[pos] & 0xc0 == 0xc0 {
                    pos += 2;
                    break;
                }
                pos += usize::from(response[pos]) + 1;
            }
            if pos < response.len() && response[pos] == 0 {
                pos += 1;
            }
            pos += 4;
        }
        for _ in 0..ancount {
            if pos + 2 > response.len() {
                return None;
            }
            if response[pos] & 0xc0 == 0xc0 {
                pos += 2;
            } else {
                while pos < response.len() && response[pos] != 0 {
                    pos += usize::from(response[pos]) + 1;
                }
                pos += 1;
            }
            if pos + 10 > response.len() {
                return None;
            }
            let rtype = u16::from_be_bytes([response[pos], response[pos + 1]]);
            let rdlen = usize::from(u16::from_be_bytes([response[pos + 8], response[pos + 9]]));
            pos += 10;
            if pos + rdlen > response.len() {
                return None;
            }
            if rtype == 1 && rdlen == 4 {
                return Some(IpAddr::V4(Ipv4Addr::new(
                    response[pos],
                    response[pos + 1],
                    response[pos + 2],
                    response[pos + 3],
                )));
            }
            pos += rdlen;
        }
        None
    }

    #[tokio::test]
    async fn dev_simulator_authenticated_bridge_full_packet_e2e() {
        let _serialized = serialize_services().await;
        let dir = temp_dir("dev-tun-e2e");
        let direct_echo = spawn_tcp_echo_on("127.0.0.1:0").await;
        let proxy_echo = spawn_tcp_echo_on("127.0.0.1:0").await;
        let proxy = spawn_mapping_proxy(proxy_echo.addr).await;
        let (udp_addr, udp_hits, _udp_cancel) = spawn_udp_echo_on("127.0.0.1:0").await;
        let v6_echo = spawn_tcp_echo_on("[::1]:0").await;
        let (v6_udp_addr, v6_udp_hits, _v6_udp_cancel) = spawn_udp_echo_on("[::1]:0").await;
        let reject_port = {
            let probe = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = probe.local_addr().unwrap().port();
            drop(probe);
            port
        };

        let service = open_service(&dir).await;
        let mut profile = build_profile(proxy.addr, proxy_echo.addr.port());
        profile.inbound.transparent_enabled = true;
        profile.dns.fake_ip = true;
        profile.rules = vec![
            rule(
                "rule_fake_domain",
                RuleKind::DomainSuffix,
                "fake-a.test".to_owned(),
                Target::Outbound {
                    id: "node_proxy".to_owned(),
                },
            ),
            rule(
                "rule_direct_tcp",
                RuleKind::Port,
                direct_echo.addr.port().to_string(),
                Target::Direct,
            ),
            rule(
                "rule_proxy_tcp",
                RuleKind::Port,
                proxy_echo.addr.port().to_string(),
                Target::Outbound {
                    id: "node_proxy".to_owned(),
                },
            ),
            rule(
                "rule_direct_udp",
                RuleKind::Port,
                udp_addr.port().to_string(),
                Target::Direct,
            ),
            rule(
                "rule_v6_tcp",
                RuleKind::Port,
                v6_echo.addr.port().to_string(),
                Target::Direct,
            ),
            rule(
                "rule_v6_udp",
                RuleKind::Port,
                v6_udp_addr.port().to_string(),
                Target::Direct,
            ),
            rule(
                "rule_reject",
                RuleKind::Port,
                reject_port.to_string(),
                Target::Reject,
            ),
        ];
        let resolver = Arc::new(TestResolver::default());
        resolver.record("fake-a.test", "203.0.113.9", 60);
        service.save_profile(profile).await.unwrap();
        service.set_connected(true, true).await.unwrap();
        service.runtime().set_host_resolver(resolver.clone());
        let bridge = service.start_transparent_bridge().await.unwrap();
        let token = std::fs::read_to_string(&bridge.token_path).unwrap();
        let mut sim = BridgePeer::connect(Path::new(&bridge.socket_path), &token).await;

        // 1) IPv4 TCP through DIRECT.
        let direct_handle = sim.peer.tcp_connect(direct_echo.addr, 16 * 1024);
        assert!(
            sim.pump_until(Duration::from_secs(3), |peer| peer
                .tcp(direct_handle)
                .may_send())
                .await,
            "IPv4 DIRECT TCP handshake"
        );
        sim.peer
            .tcp(direct_handle)
            .send_slice(b"direct-e2e")
            .unwrap();
        assert!(
            sim.pump_until(
                Duration::from_secs(3),
                tcp_echo_roundtrip(direct_handle, b"direct-e2e"),
            )
            .await,
            "IPv4 DIRECT TCP echo through the authenticated bridge"
        );
        assert_eq!(direct_echo.hits.load(Ordering::SeqCst), 1);

        // 2) IPv4 TCP through the native HTTP CONNECT proxy outbound.
        let proxy_handle = sim.peer.tcp_connect(proxy_echo.addr, 16 * 1024);
        assert!(
            sim.pump_until(Duration::from_secs(3), |peer| peer
                .tcp(proxy_handle)
                .may_send())
                .await,
            "IPv4 proxy TCP handshake"
        );
        sim.peer.tcp(proxy_handle).send_slice(b"proxy-e2e").unwrap();
        assert!(
            sim.pump_until(
                Duration::from_secs(3),
                tcp_echo_roundtrip(proxy_handle, b"proxy-e2e"),
            )
            .await,
            "IPv4 proxied TCP echo through the authenticated bridge"
        );
        assert_eq!(
            proxy.authorities.lock().unwrap().as_slice(),
            [proxy_echo.addr.to_string()]
        );
        assert_eq!(proxy_echo.hits.load(Ordering::SeqCst), 1);

        // 3) IPv4 UDP through DIRECT.
        let udp_handle = sim.peer.udp_bind(46_000, 64 * 1024);
        sim.send_udp(udp_handle, udp_addr, b"udp-e2e");
        let mut udp_reply = Vec::new();
        assert!(
            sim.pump_until(Duration::from_secs(3), |peer| {
                let socket = peer.udp(udp_handle);
                let mut buffer = [0u8; 2048];
                while let Ok((count, _)) = socket.recv_slice(&mut buffer) {
                    udp_reply.extend_from_slice(&buffer[..count]);
                }
                udp_reply == b"udp-e2e"
            })
            .await,
            "IPv4 UDP echo through the authenticated bridge"
        );
        assert_eq!(udp_hits.load(Ordering::SeqCst), 1);

        // 4) IPv6 TCP and UDP through DIRECT.
        let v6_tcp = sim.peer.tcp_connect(v6_echo.addr, 16 * 1024);
        assert!(
            sim.pump_until(Duration::from_secs(3), |peer| peer.tcp(v6_tcp).may_send())
                .await,
            "IPv6 DIRECT TCP handshake"
        );
        sim.peer.tcp(v6_tcp).send_slice(b"v6-tcp-e2e").unwrap();
        assert!(
            sim.pump_until(
                Duration::from_secs(3),
                tcp_echo_roundtrip(v6_tcp, b"v6-tcp-e2e"),
            )
            .await,
            "IPv6 DIRECT TCP echo through the authenticated bridge"
        );
        assert_eq!(v6_echo.hits.load(Ordering::SeqCst), 1);

        let v6_udp = sim.peer.udp_bind(46_001, 64 * 1024);
        sim.send_udp(v6_udp, v6_udp_addr, b"v6-udp-e2e");
        let mut v6_udp_reply = Vec::new();
        assert!(
            sim.pump_until(Duration::from_secs(3), |peer| {
                let socket = peer.udp(v6_udp);
                let mut buffer = [0u8; 2048];
                while let Ok((count, _)) = socket.recv_slice(&mut buffer) {
                    v6_udp_reply.extend_from_slice(&buffer[..count]);
                }
                v6_udp_reply == b"v6-udp-e2e"
            })
            .await,
            "IPv6 UDP echo through the authenticated bridge"
        );
        assert_eq!(v6_udp_hits.load(Ordering::SeqCst), 1);

        // 5) REJECT resets the flow without touching a listener.
        let reject_target = SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), reject_port);
        let reject_handle = sim.peer.tcp_connect(reject_target, 4096);
        assert!(
            sim.pump_until(Duration::from_secs(3), |peer| matches!(
                peer.tcp(reject_handle).state(),
                tcp::State::Closed
            ))
            .await,
            "REJECT must reset the client flow"
        );

        // 6) DNS over UDP with Fake-IP attribution and domain rule routing.
        let dns_handle = sim.peer.udp_bind(53_000, 64 * 1024);
        let dns_server = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 53)), 53);
        sim.send_udp(
            dns_handle,
            dns_server,
            &dns_query_bytes(7, "fake-a.test", 1),
        );
        let mut dns_answer: Option<IpAddr> = None;
        assert!(
            sim.pump_until(Duration::from_secs(3), |peer| {
                let socket = peer.udp(dns_handle);
                let mut buffer = [0u8; 2048];
                while let Ok((count, _)) = socket.recv_slice(&mut buffer) {
                    if let Some(address) = parse_first_a_address(&buffer[..count]) {
                        dns_answer = Some(address);
                    }
                }
                dns_answer.is_some()
            })
            .await,
            "Fake-IP DNS answer through the authenticated bridge"
        );
        let fake_ip = dns_answer.expect("Fake-IP answer");
        assert!(
            FakeIpPool::is_fake_ip(fake_ip),
            "expected a Fake-IP address, got {fake_ip}"
        );
        assert!(
            resolver.resolve_calls.lock().unwrap().is_empty(),
            "proxied Fake-IP domains must not resolve through local DNS"
        );

        let fake_handle = sim
            .peer
            .tcp_connect(SocketAddr::new(fake_ip, 80), 16 * 1024);
        assert!(
            sim.pump_until(Duration::from_secs(3), |peer| peer
                .tcp(fake_handle)
                .may_send())
                .await,
            "Fake-IP TCP handshake"
        );
        sim.peer.tcp(fake_handle).send_slice(b"fake-e2e").unwrap();
        assert!(
            sim.pump_until(
                Duration::from_secs(3),
                tcp_echo_roundtrip(fake_handle, b"fake-e2e"),
            )
            .await,
            "Fake-IP domain echo through the proxy outbound"
        );
        assert!(
            proxy
                .authorities
                .lock()
                .unwrap()
                .iter()
                .any(|value| value == "fake-a.test:80"),
            "proxy must receive the attributed domain authority"
        );

        // Connection tracking: TUN flows are recorded with global rules and
        // never invent application identity.
        let snapshot = service.runtime().connections();
        let direct_record = snapshot
            .connections
            .iter()
            .find(|record| record.rule_id.as_deref() == Some("rule_direct_tcp"))
            .expect("DIRECT connection record");
        assert_eq!(direct_record.ingress, "tun");
        assert_eq!(direct_record.protocol.as_str(), "tun_tcp");
        assert_eq!(direct_record.target_port, direct_echo.addr.port());
        assert!(direct_record.app_name.is_none());
        let reject_record = snapshot
            .connections
            .iter()
            .find(|record| record.rule_id.as_deref() == Some("rule_reject"))
            .expect("REJECT connection record");
        assert_eq!(reject_record.status, ConnectionStatus::Rejected);
        let fake_record = snapshot
            .connections
            .iter()
            .find(|record| record.domain.as_deref() == Some("fake-a.test"))
            .expect("Fake-IP connection attributed to its domain");
        assert_eq!(fake_record.ingress, "tun");
        assert_eq!(fake_record.domain_evidence.as_deref(), Some("fake_ip"));
        assert_eq!(fake_record.rule_id.as_deref(), Some("rule_fake_domain"));
        assert!(
            snapshot
                .connections
                .iter()
                .any(|record| record.protocol.as_str() == "tun_udp"),
            "UDP flows are visible in the connection tracker"
        );

        // Closing the simulator session ends the TUN session and releases the
        // bypass binding; the bridge socket remains owned by the service.
        sim.close().await;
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

        service.set_connected(false, false).await.unwrap();
    }
}
