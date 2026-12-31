//! Integration tests for the transparent-flow data plane.
//!
//! The operating-system extension is not required for these tests: each test
//! drives the same gateway entry points the authenticated local IPC bridge
//! calls, over an in-memory stream. Outbounds are real local sockets (echo
//! origins and HTTP CONNECT proxies) so routing, byte accounting and failure
//! behaviour are observed end to end instead of mocked.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use meshvia_gateway::connections::ConnectionStatus;
use meshvia_gateway::policy::{GatewayMode, GatewayRuleConfig, GatewayRuleKind, RuleTarget};
use meshvia_gateway::proxy::ProxyTarget;
use meshvia_gateway::runtime::{
    AppIngressPolicy, GatewayAppIngressConfig, GatewayConfig, GatewayOutboundConfig,
    GatewayOutboundKind, GatewayRuntime, GatewayState, SecretResolver,
};
use meshvia_gateway::snapshot::ProxyEndpoint;
use meshvia_gateway::transparent::{
    decode_datagram_frame, encode_datagram_frame, read_json_line, write_json_line,
    TransparentDecisionKind, TransparentFlowReply, TransparentIdentity,
};
use meshvia_types::{ErrorCode, MeshError};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

struct NoSecrets;

#[async_trait]
impl SecretResolver for NoSecrets {
    async fn resolve(&self, _reference: &str) -> Result<Zeroizing<String>, MeshError> {
        Err(MeshError::with_context(
            ErrorCode::SecretStoreFailed,
            "no secrets in this test",
        ))
    }
}

struct TestServer {
    addr: SocketAddr,
    accepted: Arc<AtomicUsize>,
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
    let accepted = Arc::new(AtomicUsize::new(0));
    let counter = accepted.clone();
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
        accepted,
        cancel,
        task,
    }
}

/// Echo server that waits for the client's half-close (EOF) before replying.
/// It proves the transparent relay propagates independent EOF in both
/// directions instead of tearing the whole connection down.
async fn spawn_half_close_echo() -> TestServer {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accepted = Arc::new(AtomicUsize::new(0));
    let counter = accepted.clone();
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
                        let mut received = Vec::new();
                        if stream.read_to_end(&mut received).await.is_err() {
                            return;
                        }
                        let _ = stream.write_all(&received).await;
                        let _ = stream.shutdown().await;
                    });
                }
            }
        }
    });
    TestServer {
        addr,
        accepted,
        cancel,
        task,
    }
}

async fn spawn_udp_echo() -> (SocketAddr, Arc<AtomicUsize>, CancellationToken) {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let counter = Arc::new(AtomicUsize::new(0));
    let hits = counter.clone();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    tokio::spawn(async move {
        let mut buffer = [0u8; 65_507];
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                received = socket.recv_from(&mut buffer) => {
                    let Ok((read, source)) = received else { break };
                    hits.fetch_add(1, Ordering::SeqCst);
                    let _ = socket.send_to(&buffer[..read], source).await;
                }
            }
        }
    });
    (addr, counter, cancel)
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
                            let _ = stream
                                .write_all(b"HTTP/1.1 502 Bad Gateway\r\n\r\n")
                                .await;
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
        accepted: hits,
        cancel,
        task,
    }
}

fn http_outbound(label: &str, addr: SocketAddr, enabled: bool) -> GatewayOutboundConfig {
    let mut outbound = GatewayOutboundConfig {
        id: String::new(),
        label: label.to_owned(),
        kind: GatewayOutboundKind::HttpConnect,
        endpoint: ProxyEndpoint {
            host: addr.ip().to_string(),
            port: addr.port(),
        },
        method: None,
        secret_reference: None,
        server_name: None,
        tls_insecure: false,
        enabled,
        subscription_id: None,
    };
    outbound.id = outbound.derived_id().unwrap().to_string();
    outbound
}

fn app_ingress(id: &str, label: &str, policy: AppIngressPolicy) -> GatewayAppIngressConfig {
    GatewayAppIngressConfig {
        id: id.to_owned(),
        app_key: format!("bundle:com.example.{id}"),
        label: label.to_owned(),
        listen_port: Some(0),
        policy,
        upload_limit_bps: None,
        download_limit_bps: None,
        max_connections: None,
    }
}

fn identity(keys: &[&str]) -> TransparentIdentity {
    TransparentIdentity {
        app_keys: keys.iter().map(|key| (*key).to_owned()).collect(),
        process_names: vec!["Example".to_owned()],
        app_label: Some("Example".to_owned()),
        process_pid: Some(4242),
        executable_path: Some("/usr/bin/Example".to_owned()),
    }
}

fn target(addr: SocketAddr) -> ProxyTarget {
    ProxyTarget::new(addr.ip().to_string(), addr.port()).unwrap()
}

fn runtime() -> Arc<GatewayRuntime> {
    GatewayRuntime::new(
        Arc::new(NoSecrets),
        meshvia_gateway::runtime::GatewayOptions::default(),
    )
}

struct Harness {
    echo: TestServer,
    proxy_a: TestServer,
    proxy_b: TestServer,
    ob_b: GatewayOutboundConfig,
    config: GatewayConfig,
}

async fn harness() -> Harness {
    let echo = spawn_echo().await;
    let proxy_a = spawn_http_proxy().await;
    let proxy_b = spawn_http_proxy().await;
    let ob_a = http_outbound("出口 A", proxy_a.addr, true);
    let ob_b = http_outbound("出口 B", proxy_b.addr, true);
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = closed.local_addr().unwrap();
    drop(closed);
    let ob_down = http_outbound("离线节点", closed_addr, true);
    // A disabled outbound needs a distinct endpoint; this port is never
    // contacted because routing rejects disabled nodes before connecting.
    let mut disabled_port = proxy_b.addr.port().wrapping_add(1).max(1);
    while [proxy_a.addr.port(), proxy_b.addr.port(), closed_addr.port()].contains(&disabled_port) {
        disabled_port = disabled_port.wrapping_add(1).max(1);
    }
    let disabled_addr = SocketAddr::new(proxy_b.addr.ip(), disabled_port);
    let ob_disabled = http_outbound("已禁用节点", disabled_addr, false);
    let config = GatewayConfig {
        enabled: true,
        mode: GatewayMode::Rule,
        outbounds: vec![
            ob_a.clone(),
            ob_b.clone(),
            ob_down.clone(),
            ob_disabled.clone(),
        ],
        rules: vec![
            GatewayRuleConfig {
                id: "echo_port".to_owned(),
                kind: GatewayRuleKind::Port,
                value: echo.addr.port().to_string(),
                target: RuleTarget::Outbound {
                    id: ob_a.id.clone(),
                },
                no_resolve: false,
            },
            GatewayRuleConfig {
                id: "process_rule".to_owned(),
                kind: GatewayRuleKind::ProcessName,
                value: "Example".to_owned(),
                target: RuleTarget::Outbound {
                    id: ob_b.id.clone(),
                },
                no_resolve: false,
            },
        ],
        default_target: RuleTarget::Direct,
        app_ingresses: vec![
            app_ingress(
                "app_a",
                "应用 A",
                AppIngressPolicy::Target {
                    target: RuleTarget::Outbound {
                        id: ob_a.id.clone(),
                    },
                },
            ),
            app_ingress(
                "app_b",
                "应用 B",
                AppIngressPolicy::Target {
                    target: RuleTarget::Outbound {
                        id: ob_b.id.clone(),
                    },
                },
            ),
            app_ingress("app_c", "应用 C", AppIngressPolicy::Direct),
            app_ingress("app_d", "应用 D", AppIngressPolicy::Reject),
            app_ingress(
                "app_e",
                "应用 E",
                AppIngressPolicy::Custom {
                    rules: vec![GatewayRuleConfig {
                        id: "e_direct_domain".to_owned(),
                        kind: GatewayRuleKind::DomainSuffix,
                        value: "direct.example".to_owned(),
                        target: RuleTarget::Direct,
                        no_resolve: false,
                    }],
                    fallback: Some(RuleTarget::Outbound {
                        id: ob_b.id.clone(),
                    }),
                },
            ),
            app_ingress(
                "app_down",
                "应用离线",
                AppIngressPolicy::Target {
                    target: RuleTarget::Outbound {
                        id: ob_down.id.clone(),
                    },
                },
            ),
            app_ingress(
                "app_disabled",
                "应用禁用节点",
                AppIngressPolicy::Target {
                    target: RuleTarget::Outbound {
                        id: ob_disabled.id.clone(),
                    },
                },
            ),
            app_ingress("app_inherit", "应用继承", AppIngressPolicy::Inherit),
        ],
        ..GatewayConfig::default()
    };
    Harness {
        echo,
        proxy_a,
        proxy_b,
        ob_b,
        config,
    }
}

async fn read_reply(stream: &mut DuplexStream) -> TransparentFlowReply {
    let line = tokio::time::timeout(Duration::from_secs(3), read_json_line(stream))
        .await
        .expect("reply line in time")
        .expect("reply line readable")
        .expect("reply line present");
    serde_json::from_slice(&line).expect("reply is a flow reply")
}

async fn open_tcp_flow(
    runtime: &Arc<GatewayRuntime>,
    target: ProxyTarget,
    identity: TransparentIdentity,
) -> (DuplexStream, tokio::task::JoinHandle<Result<(), MeshError>>) {
    let (mut client, server) = tokio::io::duplex(256 * 1024);
    let runtime = runtime.clone();
    let task = tokio::spawn(async move {
        runtime
            .serve_transparent_tcp(server, target, identity)
            .await
    });
    // The reply arrives after the upstream connect attempt, so reading it
    // with a bound also proves the handshake cannot hang forever.
    let _ = &mut client;
    (client, task)
}

#[tokio::test]
async fn evaluate_uses_application_policy_before_global_rules_and_never_falls_back() {
    let h = harness().await;
    let rt = runtime();
    let echo_target = target(h.echo.addr);
    // Before the gateway is running, every decision fails closed.
    let before = rt
        .evaluate_transparent_flow(&echo_target, &identity(&["bundle:com.example.app_c"]))
        .await;
    assert_eq!(before.kind, TransparentDecisionKind::FailClosed);
    assert_eq!(before.detail.as_deref(), Some("gateway_unavailable"));

    let status = rt.apply(h.config.clone()).await.unwrap();
    assert_eq!(status.state, GatewayState::Running);

    // Fixed proxy app → tunnel even though the global port rule also points to
    // outbound A (app policy wins and is evaluated first).
    let app_a = rt
        .evaluate_transparent_flow(&echo_target, &identity(&["bundle:com.example.app_a"]))
        .await;
    assert_eq!(app_a.kind, TransparentDecisionKind::Tunnel);
    assert!(app_a.managed);
    assert_eq!(app_a.app_policy_id.as_deref(), Some("app_a"));
    assert_eq!(app_a.outbound_label.as_deref(), Some("出口 A"));

    // Helper identity ordering: the first matching key wins, later aliases do
    // not override it.
    let bundle_first = rt
        .evaluate_transparent_flow(
            &echo_target,
            &identity(&["bundle:com.example.app_b", "bundle:com.example.app_a"]),
        )
        .await;
    assert_eq!(bundle_first.app_policy_id.as_deref(), Some("app_b"));
    assert_eq!(bundle_first.outbound_label.as_deref(), Some("出口 B"));

    // Explicit direct policy is still carried by the gateway so the UI can
    // prove direct egress with real connection records.
    let app_c = rt
        .evaluate_transparent_flow(&echo_target, &identity(&["bundle:com.example.app_c"]))
        .await;
    assert_eq!(app_c.kind, TransparentDecisionKind::Tunnel);
    assert!(app_c.managed);
    assert_eq!(app_c.outbound_kind.as_deref(), Some("direct"));

    // Block policy returns a reject decision, not pass-through.
    let app_d = rt
        .evaluate_transparent_flow(&echo_target, &identity(&["bundle:com.example.app_d"]))
        .await;
    assert_eq!(app_d.kind, TransparentDecisionKind::Reject);
    assert!(app_d.managed);

    // Custom rules: unmatched target falls back to the configured node.
    let app_e = rt
        .evaluate_transparent_flow(&echo_target, &identity(&["bundle:com.example.app_e"]))
        .await;
    assert_eq!(app_e.kind, TransparentDecisionKind::Tunnel);
    assert_eq!(app_e.outbound_label.as_deref(), Some("出口 B"));
    let app_e_direct = rt
        .evaluate_transparent_flow(
            &ProxyTarget::new("direct.example", 443).unwrap(),
            &identity(&["bundle:com.example.app_e"]),
        )
        .await;
    assert_eq!(app_e_direct.kind, TransparentDecisionKind::Tunnel);
    assert_eq!(app_e_direct.outbound_kind.as_deref(), Some("direct"));

    // Inherit policy evaluates the global rule set.
    let app_h = rt
        .evaluate_transparent_flow(&echo_target, &identity(&["bundle:com.example.app_inherit"]))
        .await;
    assert_eq!(app_h.kind, TransparentDecisionKind::Tunnel);
    assert_eq!(app_h.rule_id.as_deref(), Some("echo_port"));

    // PROCESS-NAME rules see only the explicit, resolved process names.
    let app_inherit_other_port = rt
        .evaluate_transparent_flow(
            &ProxyTarget::new("127.0.0.1", h.echo.addr.port().wrapping_add(1000)).unwrap(),
            &identity(&["bundle:com.example.app_inherit"]),
        )
        .await;
    assert_eq!(app_inherit_other_port.kind, TransparentDecisionKind::Tunnel);
    assert_eq!(
        app_inherit_other_port.outbound_label.as_deref(),
        Some("出口 B")
    );

    // Unmanaged application: direct result is passed back to the system stack
    // instead of being tunnelled through the gateway.
    let unlisted = TransparentIdentity {
        app_keys: vec!["bundle:com.example.unlisted".to_owned()],
        process_names: Vec::new(),
        app_label: None,
        process_pid: None,
        executable_path: None,
    };
    let unmanaged = rt
        .evaluate_transparent_flow(
            &ProxyTarget::new("unmanaged.example", 80).unwrap(),
            &unlisted,
        )
        .await;
    assert_eq!(unmanaged.kind, TransparentDecisionKind::PassThrough);
    assert!(!unmanaged.managed);

    // A Fake-IP cannot be dialed by the system stack, so even an unmanaged
    // direct decision for a Fake-IP target must be tunnelled back through the
    // gateway to recover the real destination from DNS mapping/evidence.
    let fake_target = ProxyTarget::new("198.18.1.1", 80).unwrap();
    let unmanaged_fake = rt.evaluate_transparent_flow(&fake_target, &unlisted).await;
    assert_eq!(unmanaged_fake.kind, TransparentDecisionKind::Tunnel);
    assert_eq!(unmanaged_fake.outbound_kind.as_deref(), Some("direct"));

    // Unmanaged application whose traffic matches a global proxy rule is
    // tunnelled (not passed through) and stays unmanaged.
    let unmanaged_proxy = rt.evaluate_transparent_flow(&echo_target, &unlisted).await;
    assert_eq!(unmanaged_proxy.kind, TransparentDecisionKind::Tunnel);
    assert!(!unmanaged_proxy.managed);
    assert_eq!(unmanaged_proxy.outbound_label.as_deref(), Some("出口 A"));

    // A fixed node that is configured but offline still evaluates as tunnel:
    // reachability is tested by the real connect attempt at flow time, which
    // fails closed and never goes direct.
    let offline = rt
        .evaluate_transparent_flow(&echo_target, &identity(&["bundle:com.example.app_down"]))
        .await;
    assert_eq!(offline.kind, TransparentDecisionKind::Tunnel);
    assert_eq!(offline.outbound_label.as_deref(), Some("离线节点"));
    assert_eq!(offline.detail, None);

    // Ordinary DNS (port 53) uses the system resolver instead of the app's
    // proxy outbound, while a blocked app still has its DNS rejected.
    let dns_target = ProxyTarget::new("8.8.8.8", 53).unwrap();
    let dns_proxied = rt
        .evaluate_transparent_flow(&dns_target, &identity(&["bundle:com.example.app_a"]))
        .await;
    assert_eq!(dns_proxied.kind, TransparentDecisionKind::PassThrough);
    assert_eq!(dns_proxied.detail.as_deref(), Some("dns_system_resolver"));
    let dns_blocked = rt
        .evaluate_transparent_flow(&dns_target, &identity(&["bundle:com.example.app_d"]))
        .await;
    assert_eq!(dns_blocked.kind, TransparentDecisionKind::Reject);

    // A disabled node is an explicit FailClosed decision.
    let disabled = rt
        .evaluate_transparent_flow(
            &echo_target,
            &identity(&["bundle:com.example.app_disabled"]),
        )
        .await;
    assert_eq!(disabled.kind, TransparentDecisionKind::FailClosed);
    assert_eq!(disabled.detail.as_deref(), Some("outbound_unavailable"));

    rt.stop().await.unwrap();
    let stopped = rt
        .evaluate_transparent_flow(&echo_target, &identity(&["bundle:com.example.app_a"]))
        .await;
    assert_eq!(stopped.kind, TransparentDecisionKind::FailClosed);
    assert_eq!(stopped.detail.as_deref(), Some("gateway_unavailable"));
}

#[tokio::test]
async fn transparent_tcp_relays_bytes_counts_once_and_records_application_identity() {
    let h = harness().await;
    let rt = runtime();
    rt.apply(h.config.clone()).await.unwrap();
    let echo_target = target(h.echo.addr);

    let (mut client, task) = open_tcp_flow(
        &rt,
        echo_target.clone(),
        identity(&[
            "bundle:com.example.app_a",
            "path:/Applications/Example.app/Contents/MacOS/Example",
        ]),
    )
    .await;
    let reply = read_reply(&mut client).await;
    assert!(reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::Tunnel);
    assert!(reply.managed);
    assert_eq!(reply.app_policy_id.as_deref(), Some("app_a"));
    assert!(reply.connection_id.is_some());
    assert_eq!(h.proxy_a.accepted.load(Ordering::SeqCst), 1);
    assert_eq!(h.proxy_b.accepted.load(Ordering::SeqCst), 0);
    assert_eq!(h.echo.accepted.load(Ordering::SeqCst), 1);

    client.write_all(b"hello transparent").await.unwrap();
    let mut buffer = [0u8; 17];
    tokio::time::timeout(Duration::from_secs(3), client.read_exact(&mut buffer))
        .await
        .expect("echo response")
        .unwrap();
    assert_eq!(&buffer, b"hello transparent");

    // Live record while the tunnel is open.
    let live = rt.connections();
    let record = live
        .connections
        .iter()
        .find(|conn| conn.id == reply.connection_id.unwrap())
        .expect("connection record");
    assert_eq!(record.status, ConnectionStatus::Active);
    assert_eq!(record.ingress, "transparent");
    assert_eq!(record.app_policy_id.as_deref(), Some("app_a"));
    assert_eq!(record.app_key.as_deref(), Some("bundle:com.example.app_a"));
    assert_eq!(record.app_policy_label.as_deref(), Some("应用 A"));
    assert_eq!(record.app_name.as_deref(), Some("Example"));
    assert_eq!(record.process_name.as_deref(), Some("Example"));
    assert_eq!(record.process_pid, Some(4242));
    assert_eq!(record.executable_path.as_deref(), Some("/usr/bin/Example"));
    assert_eq!(record.protocol.as_str(), "transparent_tcp");
    assert_eq!(record.network, "tcp");
    assert_eq!(record.outbound_label.as_deref(), Some("出口 A"));
    assert_eq!(record.upload_bytes, 17);
    assert_eq!(record.download_bytes, 17);
    assert!(record.disconnectable);

    client.shutdown().await.unwrap();
    task.await.unwrap().expect("relay ends cleanly");
    let done = rt.connections();
    let record = done
        .connections
        .iter()
        .find(|conn| conn.id == reply.connection_id.unwrap())
        .unwrap();
    assert_eq!(record.status, ConnectionStatus::Closed);
    assert_eq!(record.upload_bytes, 17);
    assert_eq!(record.download_bytes, 17);
    // 17 echoed bytes are counted once, never once per relay leg.
    assert_eq!(done.stats.upload_bytes, 17);
    assert_eq!(done.stats.download_bytes, 17);

    // Explicit direct policy is carried by the gateway's direct outbound and
    // recorded with the matching identity.
    let (mut direct_client, direct_task) = open_tcp_flow(
        &rt,
        echo_target.clone(),
        identity(&["bundle:com.example.app_c"]),
    )
    .await;
    let reply = read_reply(&mut direct_client).await;
    assert_eq!(reply.decision, TransparentDecisionKind::Tunnel);
    assert_eq!(reply.app_policy_id.as_deref(), Some("app_c"));
    direct_client.write_all(b"direct").await.unwrap();
    let mut buffer = [0u8; 6];
    direct_client.read_exact(&mut buffer).await.unwrap();
    assert_eq!(&buffer, b"direct");
    assert_eq!(h.echo.accepted.load(Ordering::SeqCst), 2);
    direct_client.shutdown().await.unwrap();
    direct_task.await.unwrap().unwrap();
    let record = rt
        .connections()
        .connections
        .into_iter()
        .find(|conn| conn.app_policy_id.as_deref() == Some("app_c"))
        .unwrap();
    assert_eq!(record.outbound_kind.as_deref(), Some("direct"));
    assert_eq!(record.ingress, "transparent");
    // Direct app traffic did not touch either proxy.
    assert_eq!(h.proxy_a.accepted.load(Ordering::SeqCst), 1);
    assert_eq!(h.proxy_b.accepted.load(Ordering::SeqCst), 0);

    rt.stop().await.unwrap();
}

#[tokio::test]
async fn transparent_tcp_rejects_blocked_apps_and_fails_closed_on_node_failure() {
    let h = harness().await;
    let rt = runtime();
    rt.apply(h.config.clone()).await.unwrap();
    let echo_target = target(h.echo.addr);

    // Blocked application: refused before any upstream connection, no direct
    // system pass-through.
    let (mut client, task) = open_tcp_flow(
        &rt,
        echo_target.clone(),
        identity(&["bundle:com.example.app_d"]),
    )
    .await;
    let reply = read_reply(&mut client).await;
    assert!(!reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::Reject);
    assert!(reply.managed);
    assert!(reply
        .error
        .as_deref()
        .is_some_and(|text| text.contains("规则")));
    task.await.unwrap().unwrap();
    assert_eq!(h.echo.accepted.load(Ordering::SeqCst), 0);
    assert_eq!(h.proxy_a.accepted.load(Ordering::SeqCst), 0);
    assert_eq!(h.proxy_b.accepted.load(Ordering::SeqCst), 0);
    let rejected = rt
        .connections()
        .connections
        .into_iter()
        .find(|conn| conn.app_policy_id.as_deref() == Some("app_d"))
        .expect("rejected connection record");
    assert_eq!(rejected.status, ConnectionStatus::Rejected);
    assert_eq!(rejected.ingress, "transparent");
    assert_eq!(
        rejected.failure.as_ref().map(|failure| failure.category),
        Some(meshvia_gateway::connections::FailureCategory::RuleRejected)
    );

    // Configured node is offline: connect fails closed; the app's flow is
    // refused and no direct connection reaches the target.
    let (mut client, task) = open_tcp_flow(
        &rt,
        echo_target.clone(),
        identity(&["bundle:com.example.app_down"]),
    )
    .await;
    let reply = read_reply(&mut client).await;
    assert!(!reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::FailClosed);
    task.await.unwrap().unwrap();
    assert_eq!(h.echo.accepted.load(Ordering::SeqCst), 0);
    let offline = rt
        .connections()
        .connections
        .into_iter()
        .find(|conn| conn.app_policy_id.as_deref() == Some("app_down"))
        .expect("failed connection record");
    assert_eq!(offline.status, ConnectionStatus::Failed);
    assert!(offline.outbound_label.as_deref() == Some("离线节点"));

    // Disabled node: route failure before connect, also closed.
    let (mut client, task) = open_tcp_flow(
        &rt,
        echo_target.clone(),
        identity(&["bundle:com.example.app_disabled"]),
    )
    .await;
    let reply = read_reply(&mut client).await;
    assert!(!reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::FailClosed);
    assert_eq!(reply.error.as_deref(), Some("outbound_unavailable"));
    task.await.unwrap().unwrap();
    assert_eq!(h.echo.accepted.load(Ordering::SeqCst), 0);

    rt.stop().await.unwrap();

    // Stopped gateway: data connection fails closed immediately.
    let (mut client, task) =
        open_tcp_flow(&rt, echo_target, identity(&["bundle:com.example.app_a"])).await;
    let reply = read_reply(&mut client).await;
    assert!(!reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::FailClosed);
    assert_eq!(reply.error.as_deref(), Some("gateway_unavailable"));
    task.await.unwrap().unwrap();
}

#[tokio::test]
async fn transparent_tcp_supports_half_close_and_user_disconnect() {
    let half = spawn_half_close_echo().await;
    let proxy = spawn_http_proxy().await;
    let ob = http_outbound("出口", proxy.addr, true);
    let config = GatewayConfig {
        enabled: true,
        outbounds: vec![ob.clone()],
        rules: vec![],
        default_target: RuleTarget::Outbound { id: ob.id.clone() },
        app_ingresses: vec![app_ingress(
            "app_half",
            "半关闭应用",
            AppIngressPolicy::Target {
                target: RuleTarget::Outbound { id: ob.id.clone() },
            },
        )],
        ..GatewayConfig::default()
    };
    let rt = runtime();
    rt.apply(config).await.unwrap();

    // Client sends data and half-closes its write side; the server only
    // replies after seeing EOF. The downstream half must stay open.
    let (client_socket, server_socket) = tokio::net::UnixStream::pair().unwrap();
    let runtime = rt.clone();
    let task = tokio::spawn(async move {
        runtime
            .serve_transparent_tcp(
                server_socket,
                target(half.addr),
                identity(&["bundle:com.example.app_half"]),
            )
            .await
    });
    let (mut client_read, mut client_write) = tokio::io::split(client_socket);
    let mut reply_line = Vec::new();
    let mut byte = [0u8; 1];
    while !reply_line.ends_with(b"\n") {
        client_read.read_exact(&mut byte).await.unwrap();
        reply_line.push(byte[0]);
    }
    let reply: TransparentFlowReply =
        serde_json::from_slice(&reply_line[..reply_line.len() - 1]).unwrap();
    assert!(reply.ok);
    client_write.write_all(b"half-close").await.unwrap();
    // Half-close: EOF only in the client → gateway direction.
    client_write.shutdown().await.unwrap();
    let mut echoed = Vec::new();
    tokio::time::timeout(Duration::from_secs(3), client_read.read_to_end(&mut echoed))
        .await
        .expect("downstream stays open after upstream EOF")
        .unwrap();
    assert_eq!(echoed, b"half-close");
    task.await.unwrap().unwrap();
    let record = rt
        .connections()
        .connections
        .into_iter()
        .find(|conn| conn.id == reply.connection_id.unwrap())
        .unwrap();
    assert_eq!(record.status, ConnectionStatus::Closed);
    assert_eq!(record.upload_bytes, 10);
    assert_eq!(record.download_bytes, 10);

    // User-initiated disconnect closes an active tunnel.
    let (mut client, task) = open_tcp_flow(
        &rt,
        target(half.addr),
        identity(&["bundle:com.example.app_half"]),
    )
    .await;
    let reply = read_reply(&mut client).await;
    assert!(reply.ok);
    let id = reply.connection_id.unwrap();
    assert!(rt.disconnect_connection(id));
    // The peer only replies after EOF, so the tunnel is still active here.
    let mut sink = [0u8; 8];
    let read = tokio::time::timeout(Duration::from_secs(3), client.read(&mut sink))
        .await
        .expect("disconnect closes the client stream")
        .unwrap_or(0);
    assert_eq!(read, 0);
    task.await.unwrap().unwrap();
    let record = rt
        .connections()
        .connections
        .into_iter()
        .find(|conn| conn.id == id)
        .unwrap();
    assert_eq!(record.status, ConnectionStatus::Closed);
    assert_eq!(record.detail.as_deref(), Some("已由用户断开"));

    rt.stop().await.unwrap();
}

#[tokio::test]
async fn transparent_flows_use_new_policy_for_new_flows_and_keep_old_exit_for_existing() {
    let h = harness().await;
    let rt = runtime();
    rt.apply(h.config.clone()).await.unwrap();
    let echo_target = target(h.echo.addr);

    let (mut first, first_task) = open_tcp_flow(
        &rt,
        echo_target.clone(),
        identity(&["bundle:com.example.app_a"]),
    )
    .await;
    let first_reply = read_reply(&mut first).await;
    assert!(first_reply.ok);
    first.write_all(b"first").await.unwrap();
    let mut buffer = [0u8; 5];
    first.read_exact(&mut buffer).await.unwrap();
    assert_eq!(h.proxy_a.accepted.load(Ordering::SeqCst), 1);

    // Save a new policy for the same app: fixed outbound A → B.
    let mut updated = h.config.clone();
    let ob_b_id = h.ob_b.id.clone();
    for ingress in &mut updated.app_ingresses {
        if ingress.id == "app_a" {
            ingress.policy = AppIngressPolicy::Target {
                target: RuleTarget::Outbound {
                    id: ob_b_id.clone(),
                },
            };
        }
    }
    let status = rt.apply(updated).await.unwrap();
    assert_eq!(status.state, GatewayState::Running);

    // New flow uses the new exit.
    let (mut second, second_task) = open_tcp_flow(
        &rt,
        echo_target.clone(),
        identity(&["bundle:com.example.app_a"]),
    )
    .await;
    let second_reply = read_reply(&mut second).await;
    assert!(second_reply.ok);
    assert_eq!(second_reply.outbound_label.as_deref(), Some("出口 B"));
    assert_eq!(h.proxy_b.accepted.load(Ordering::SeqCst), 1);
    second.write_all(b"second").await.unwrap();
    let mut buffer = [0u8; 6];
    second.read_exact(&mut buffer).await.unwrap();

    // The existing flow keeps its original outbound (A) and still carries
    // data; it is not migrated mid-connection.
    first.write_all(b"again").await.unwrap();
    let mut buffer = [0u8; 5];
    first.read_exact(&mut buffer).await.unwrap();
    assert_eq!(h.proxy_a.accepted.load(Ordering::SeqCst), 1);
    assert_eq!(h.proxy_b.accepted.load(Ordering::SeqCst), 1);

    // Both connection records keep their own historical outbound.
    let snapshot = rt.connections();
    let old = snapshot
        .connections
        .iter()
        .find(|conn| conn.id == first_reply.connection_id.unwrap())
        .unwrap();
    let new = snapshot
        .connections
        .iter()
        .find(|conn| conn.id == second_reply.connection_id.unwrap())
        .unwrap();
    assert_eq!(old.outbound_label.as_deref(), Some("出口 A"));
    assert_eq!(new.outbound_label.as_deref(), Some("出口 B"));

    drop(first);
    drop(second);
    let _ = (first_task.await, second_task.await);
    rt.stop().await.unwrap();
}

#[tokio::test]
async fn transparent_udp_relays_datagrams_and_fails_closed_when_udp_is_unsupported() {
    let h = harness().await;
    let (udp_addr, udp_hits, udp_cancel) = spawn_udp_echo().await;
    let rt = runtime();
    rt.apply(h.config.clone()).await.unwrap();
    let udp_target = target(udp_addr);

    // Explicit direct app: UDP datagram round trip with exact byte counters.
    let (mut client, server) = tokio::io::duplex(256 * 1024);
    let runtime = rt.clone();
    let initial_target = udp_target.clone();
    let task = tokio::spawn(async move {
        runtime
            .serve_transparent_udp(
                server,
                initial_target,
                identity(&["bundle:com.example.app_c"]),
            )
            .await
    });
    let reply = read_reply(&mut client).await;
    assert!(reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::Tunnel);
    assert_eq!(reply.app_policy_id.as_deref(), Some("app_c"));
    let frame = encode_datagram_frame(&udp_target, b"udp-hello").unwrap();
    client.write_all(&frame).await.unwrap();
    let (source, payload) = read_datagram(&mut client).await;
    assert_eq!(source, udp_target);
    assert_eq!(payload, b"udp-hello");
    assert_eq!(udp_hits.load(Ordering::SeqCst), 1);
    let record = rt
        .connections()
        .connections
        .into_iter()
        .find(|conn| conn.app_policy_id.as_deref() == Some("app_c"))
        .expect("udp connection record");
    assert_eq!(record.protocol.as_str(), "transparent_udp");
    assert_eq!(record.network, "udp");
    assert_eq!(record.ingress, "transparent");
    assert!(record.upload_bytes >= 9);
    assert!(record.download_bytes >= 9);
    drop(client);
    task.await.unwrap().unwrap();
    let record = rt
        .connections()
        .connections
        .into_iter()
        .find(|conn| conn.app_policy_id.as_deref() == Some("app_c"))
        .unwrap();
    assert_eq!(record.status, ConnectionStatus::Closed);
    assert_eq!(record.upload_bytes, 9);
    assert_eq!(record.download_bytes, 9);

    // A proxy outbound that cannot carry UDP (HTTP CONNECT) must fail closed:
    // the flow is refused up front, never sent direct.
    let before = udp_hits.load(Ordering::SeqCst);
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let runtime = rt.clone();
    let udp_target_clone = udp_target.clone();
    let task = tokio::spawn(async move {
        runtime
            .serve_transparent_udp(
                server,
                udp_target_clone,
                identity(&["bundle:com.example.app_a"]),
            )
            .await
    });
    let reply = read_reply(&mut client).await;
    assert!(!reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::FailClosed);
    assert!(reply
        .error
        .as_deref()
        .is_some_and(|text| text.contains("UDP")));
    task.await.unwrap().unwrap();
    assert_eq!(udp_hits.load(Ordering::SeqCst), before);
    let failed = rt
        .connections()
        .connections
        .into_iter()
        .find(|conn| conn.app_policy_id.as_deref() == Some("app_a"))
        .expect("udp failure record");
    assert_eq!(failed.status, ConnectionStatus::Failed);
    assert_eq!(
        failed.failure.as_ref().map(|failure| failure.category),
        Some(meshvia_gateway::connections::FailureCategory::Unsupported)
    );

    // Blocked app: refused before any datagram is relayed.
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let runtime = rt.clone();
    let udp_target_clone = udp_target.clone();
    let task = tokio::spawn(async move {
        runtime
            .serve_transparent_udp(
                server,
                udp_target_clone,
                identity(&["bundle:com.example.app_d"]),
            )
            .await
    });
    let reply = read_reply(&mut client).await;
    assert!(!reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::Reject);
    task.await.unwrap().unwrap();
    assert_eq!(udp_hits.load(Ordering::SeqCst), before);

    // Configured node offline for UDP: fail closed, nothing sent direct.
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let runtime = rt.clone();
    let udp_target_clone = udp_target.clone();
    let task = tokio::spawn(async move {
        runtime
            .serve_transparent_udp(
                server,
                udp_target_clone,
                identity(&["bundle:com.example.app_down"]),
            )
            .await
    });
    let reply = read_reply(&mut client).await;
    assert!(!reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::FailClosed);
    task.await.unwrap().unwrap();
    assert_eq!(udp_hits.load(Ordering::SeqCst), before);

    udp_cancel.cancel();
    rt.stop().await.unwrap();
}

#[tokio::test]
async fn transparent_udp_connections_become_active_count_once_and_disconnect() {
    let h = harness().await;
    let (udp_addr, udp_hits, udp_cancel) = spawn_udp_echo().await;
    let rt = runtime();
    rt.apply(h.config.clone()).await.unwrap();
    let udp_target = target(udp_addr);

    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let runtime = rt.clone();
    let initial_target = udp_target.clone();
    let task = tokio::spawn(async move {
        runtime
            .serve_transparent_udp(
                server,
                initial_target,
                identity(&["bundle:com.example.app_c"]),
            )
            .await
    });
    let reply = read_reply(&mut client).await;
    assert!(reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::Tunnel);
    let connection_id = reply.connection_id.unwrap();

    // An accepted UDP flow is an active, user-disconnectable connection, and
    // it is counted exactly once for its application policy.
    let record = rt
        .connections()
        .connections
        .into_iter()
        .find(|conn| conn.id == connection_id)
        .expect("udp connection record");
    assert_eq!(record.status, ConnectionStatus::Active);
    assert!(record.disconnectable);
    let ingress = rt
        .app_ingress_status()
        .into_iter()
        .find(|item| item.id == "app_c")
        .expect("app_c ingress status");
    assert_eq!(ingress.transparent_accepted, 1);
    assert_eq!(ingress.transparent_active, 1);

    let frame = encode_datagram_frame(&udp_target, b"active-udp").unwrap();
    client.write_all(&frame).await.unwrap();
    let (source, payload) = read_datagram(&mut client).await;
    assert_eq!(source, udp_target);
    assert_eq!(payload, b"active-udp");
    assert_eq!(udp_hits.load(Ordering::SeqCst), 1);

    // Disconnecting the tracked connection terminates the live UDP flow.
    assert!(rt.disconnect_connection(connection_id));
    tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .expect("user disconnect closes the udp flow")
        .unwrap()
        .unwrap();
    let record = rt
        .connections()
        .connections
        .into_iter()
        .find(|conn| conn.id == connection_id)
        .unwrap();
    assert_eq!(record.status, ConnectionStatus::Closed);
    assert_eq!(record.detail.as_deref(), Some("已由用户断开"));
    let ingress = rt
        .app_ingress_status()
        .into_iter()
        .find(|item| item.id == "app_c")
        .expect("app_c ingress status");
    assert_eq!(ingress.transparent_active, 0);

    udp_cancel.cancel();
    rt.stop().await.unwrap();
}

#[tokio::test]
async fn transparent_udp_multiple_targets_and_oversized_frame_rejection() {
    let h = harness().await;
    let (udp_a, hits_a, cancel_a) = spawn_udp_echo().await;
    let (udp_b, hits_b, cancel_b) = spawn_udp_echo().await;
    let rt = runtime();
    rt.apply(h.config.clone()).await.unwrap();
    let target_a = target(udp_a);
    let target_b = target(udp_b);

    let (mut client, server) = tokio::io::duplex(512 * 1024);
    let runtime = rt.clone();
    let target_a_clone = target_a.clone();
    let task = tokio::spawn(async move {
        runtime
            .serve_transparent_udp(
                server,
                target_a_clone,
                identity(&["bundle:com.example.app_c"]),
            )
            .await
    });
    let reply = read_reply(&mut client).await;
    assert!(reply.ok);

    // One UDP flow carries datagrams for two destinations: each target gets
    // its own connection record and its own response endpoint.
    let frame_a = encode_datagram_frame(&target_a, b"to-a").unwrap();
    let frame_b = encode_datagram_frame(&target_b, b"to-b").unwrap();
    client.write_all(&frame_a).await.unwrap();
    client.write_all(&frame_b).await.unwrap();

    let mut received = Vec::new();
    for _ in 0..2 {
        let (source, payload) = read_datagram(&mut client).await;
        received.push((source, payload));
    }
    received.sort_by(|left, right| left.1.cmp(&right.1));
    assert_eq!(received[0], (target_a.clone(), b"to-a".to_vec()));
    assert_eq!(received[1], (target_b.clone(), b"to-b".to_vec()));
    assert_eq!(hits_a.load(Ordering::SeqCst), 1);
    assert_eq!(hits_b.load(Ordering::SeqCst), 1);

    let records: Vec<_> = rt
        .connections()
        .connections
        .into_iter()
        .filter(|conn| conn.protocol.as_str() == "transparent_udp")
        .collect();
    assert_eq!(records.len(), 2);

    // A malformed/oversized frame closes the flow cleanly instead of
    // allocating unbounded memory.
    client.write_all(&[0xff, 0xff, 0xff, 0xff]).await.unwrap();
    let outcome = tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .expect("oversized frame closes the flow")
        .unwrap();
    assert!(outcome.is_err());
    assert!(rt
        .connections()
        .connections
        .iter()
        .all(|conn| { conn.protocol.as_str() != "transparent_udp" || !conn.disconnectable }));

    cancel_a.cancel();
    cancel_b.cancel();
    rt.stop().await.unwrap();
}

async fn read_datagram(stream: &mut DuplexStream) -> (ProxyTarget, Vec<u8>) {
    let mut length = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut length))
        .await
        .expect("datagram frame in time")
        .unwrap();
    let length = u32::from_be_bytes(length) as usize;
    let mut body = vec![0u8; length];
    stream.read_exact(&mut body).await.unwrap();
    decode_datagram_frame(&body).unwrap()
}

#[test]
fn datagram_frame_codec_handles_ipv4_and_ipv6_and_rejects_bad_input() {
    let v4 = ProxyTarget::new("93.184.216.34", 53).unwrap();
    let encoded = encode_datagram_frame(&v4, b"dns").unwrap();
    let (decoded, payload) = decode_datagram_frame(&encoded[4..]).unwrap();
    assert_eq!(decoded, v4);
    assert_eq!(payload, b"dns");

    let v6 = ProxyTarget::new("2001:db8::1", 443).unwrap();
    let encoded = encode_datagram_frame(&v6, b"quic").unwrap();
    let (decoded, payload) = decode_datagram_frame(&encoded[4..]).unwrap();
    assert_eq!(decoded, v6);
    assert_eq!(payload, b"quic");

    // Domain names are not valid wire endpoints; the extension always sends
    // an address for each datagram.
    assert!(encode_datagram_frame(&ProxyTarget::new("example.com", 443).unwrap(), b"x").is_err());
    // Truncated bodies and oversized payloads are rejected.
    assert!(decode_datagram_frame(&[]).is_err());
    assert!(decode_datagram_frame(&[4, 127, 0, 0]).is_err());
    assert!(decode_datagram_frame(&[4, 127, 0, 0, 1, 0]).is_err());
    let huge = vec![0u8; 70_000];
    assert!(decode_datagram_frame(&huge).is_err());
}

#[test]
fn flow_reply_round_trips_through_json_line_and_rejects_oversized_lines() {
    let reply = TransparentFlowReply {
        ok: true,
        decision: TransparentDecisionKind::Tunnel,
        connection_id: Some(7),
        managed: true,
        app_policy_id: Some("app_a".to_owned()),
        app_key: Some("bundle:com.example.app_a".to_owned()),
        rule_id: Some("r1".to_owned()),
        outbound_label: Some("出口 A".to_owned()),
        error: None,
        detail: None,
    };
    let encoded = serde_json::to_vec(&reply).unwrap();
    assert!(encoded.len() < 1024);

    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    runtime.block_on(async {
        let (mut client, mut server) = tokio::io::duplex(4096);
        write_json_line(&mut server, &reply).await.unwrap();
        let line = read_json_line(&mut client).await.unwrap().unwrap();
        let decoded: TransparentFlowReply = serde_json::from_slice(&line).unwrap();
        assert_eq!(decoded, reply);

        // A peer that writes an unterminated line larger than the bound is
        // rejected rather than buffered forever.
        let (mut writer, mut reader) = tokio::io::duplex(64 * 1024);
        let writer_task = tokio::spawn(async move {
            let chunk = vec![b'a'; 4096];
            for _ in 0..8 {
                if writer.write_all(&chunk).await.is_err() {
                    break;
                }
            }
            let _ = writer.write_all(b"\n").await;
        });
        let error = read_json_line(&mut reader).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::FrameTooLarge);
        let _ = writer_task.await;
    });
}

#[tokio::test]
async fn transparent_unmanaged_lan_destinations_bypass_tcp_only_default_proxy() {
    // Discover the machine's non-loopback IPv4 so the real echo servers are
    // reached on a LAN-style private address, exactly like LAN/Tailscale peers.
    let probe = UdpSocket::bind("0.0.0.0:0").await.unwrap();
    probe.connect("192.0.2.1:9").await.unwrap();
    let local_ip = match probe.local_addr().unwrap().ip() {
        std::net::IpAddr::V4(v4) if v4.is_private() => std::net::IpAddr::V4(v4),
        _ => return,
    };
    let tcp_listener = TcpListener::bind(SocketAddr::new(local_ip, 0))
        .await
        .unwrap();
    let tcp_addr = tcp_listener.local_addr().unwrap();
    let tcp_task = tokio::spawn(async move {
        if let Ok((mut stream, _)) = tcp_listener.accept().await {
            let mut buf = [0u8; 16];
            if let Ok(read) = stream.read(&mut buf).await {
                let _ = stream.write_all(&buf[..read]).await;
            }
        }
    });
    let udp_socket = UdpSocket::bind(SocketAddr::new(local_ip, 0)).await.unwrap();
    let udp_addr = udp_socket.local_addr().unwrap();
    let udp_hits = Arc::new(AtomicUsize::new(0));
    let udp_hits_task = udp_hits.clone();
    let udp_task = tokio::spawn(async move {
        let mut buffer = [0u8; 1024];
        if let Ok((read, source)) = udp_socket.recv_from(&mut buffer).await {
            udp_hits_task.fetch_add(1, Ordering::SeqCst);
            let _ = udp_socket.send_to(&buffer[..read], source).await;
        }
    });

    let proxy = spawn_http_proxy().await;
    let outbound = http_outbound("默认代理", proxy.addr, true);
    let default_id = outbound.id.clone();
    let app_outbound_id = default_id.clone();
    let config = GatewayConfig {
        enabled: true,
        mode: GatewayMode::Rule,
        outbounds: vec![outbound],
        rules: vec![],
        default_target: RuleTarget::Outbound { id: default_id },
        app_ingresses: vec![app_ingress(
            "app_lan_proxy",
            "局域网代理应用",
            AppIngressPolicy::Target {
                target: RuleTarget::Outbound {
                    id: app_outbound_id,
                },
            },
        )],
        ..GatewayConfig::default()
    };
    let rt = runtime();
    rt.apply(config).await.unwrap();

    // Unmanaged LAN/local traffic must stay direct even when the default
    // outbound is a TCP-only proxy. TUN mode bypasses these destinations at
    // the route layer; transparent mode needs the same safety for local UDP
    // services instead of failing closed and breaking LAN/Tailscale traffic.
    let tcp_target = target(tcp_addr);
    let evaluation = rt
        .evaluate_transparent_flow(&tcp_target, &identity(&[]))
        .await;
    assert_eq!(evaluation.kind, TransparentDecisionKind::PassThrough);
    // Managed apps with an explicit proxy policy still follow that policy;
    // the LAN bypass only protects unmanaged traffic from a proxy default.
    let managed_evaluation = rt
        .evaluate_transparent_flow(
            &tcp_target,
            &identity(&["bundle:com.example.app_lan_proxy"]),
        )
        .await;
    assert_eq!(managed_evaluation.kind, TransparentDecisionKind::Tunnel);
    assert_eq!(
        managed_evaluation.outbound_label.as_deref(),
        Some("默认代理")
    );

    let (mut tcp_client, tcp_flow) = {
        let (client, server) = tokio::io::duplex(64 * 1024);
        let runtime = rt.clone();
        let target = tcp_target.clone();
        let task = tokio::spawn(async move {
            runtime
                .serve_transparent_tcp(server, target, identity(&[]))
                .await
        });
        (client, task)
    };
    let reply = read_reply(&mut tcp_client).await;
    assert!(reply.ok, "private TCP must be relayed: {reply:?}");
    assert_eq!(reply.decision, TransparentDecisionKind::Tunnel);
    assert_eq!(reply.outbound_label.as_deref(), Some("DIRECT"));
    assert_eq!(reply.rule_id.as_deref(), Some("private_direct"));
    tcp_client.write_all(b"lan-tcp").await.unwrap();
    let mut tcp_buf = [0u8; 7];
    tcp_client.read_exact(&mut tcp_buf).await.unwrap();
    assert_eq!(&tcp_buf, b"lan-tcp");
    assert_eq!(proxy.accepted.load(Ordering::SeqCst), 0);
    drop(tcp_client);
    let _ = tcp_flow.await;
    let _ = tcp_task.await;

    let udp_target = target(udp_addr);
    let (mut udp_client, server) = tokio::io::duplex(64 * 1024);
    let runtime = rt.clone();
    let initial_target = udp_target.clone();
    let udp_flow = tokio::spawn(async move {
        runtime
            .serve_transparent_udp(server, initial_target, identity(&[]))
            .await
    });
    let reply = read_reply(&mut udp_client).await;
    assert!(reply.ok, "private UDP must be relayed: {reply:?}");
    assert_eq!(reply.decision, TransparentDecisionKind::Tunnel);
    assert_eq!(reply.outbound_label.as_deref(), Some("DIRECT"));
    assert_eq!(reply.rule_id.as_deref(), Some("private_direct"));
    let frame = encode_datagram_frame(&udp_target, b"lan-udp").unwrap();
    udp_client.write_all(&frame).await.unwrap();
    let (source, payload) = read_datagram(&mut udp_client).await;
    assert_eq!(source, udp_target);
    assert_eq!(payload, b"lan-udp");
    assert_eq!(udp_hits.load(Ordering::SeqCst), 1);
    assert_eq!(proxy.accepted.load(Ordering::SeqCst), 0);
    drop(udp_client);
    let _ = udp_flow.await;
    let _ = udp_task.await;
    rt.stop().await.unwrap();
}
