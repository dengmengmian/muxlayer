//! Integration tests for application-scoped ingress listeners, policy
//! groups, rule kinds and traffic shaping. Every test uses real local TCP
//! servers as independent oracles: echo origins and HTTP CONNECT proxies
//! that count the tunnels they actually carried.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use meshvia_gateway::policy::{
    GatewayGroupConfig, GatewayGroupKind, GatewayMode, GatewayRuleConfig, GatewayRuleKind,
    GatewayRuleSetConfig, RuleTarget,
};
use meshvia_gateway::proxy::ProxyTarget;
use meshvia_gateway::runtime::{
    AppIngressPolicy, GatewayAppIngressConfig, GatewayConfig, GatewayOutboundConfig,
    GatewayOutboundKind, GatewayRuntime, GatewayState, SecretResolver,
};
use meshvia_gateway::snapshot::ProxyEndpoint;
use meshvia_types::{ErrorCode, MeshError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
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

struct CountingProxy {
    addr: SocketAddr,
    hits: Arc<AtomicUsize>,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for CountingProxy {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

async fn spawn_http_proxy() -> CountingProxy {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let hits_for_task = hits.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                accepted = listener.accept() => {
                    let Ok((mut stream, _)) = accepted else { break };
                    let hits = hits_for_task.clone();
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
                        hits.fetch_add(1, Ordering::SeqCst);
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
    CountingProxy {
        addr,
        hits,
        cancel,
        task,
    }
}

fn http_outbound(label: &str, addr: SocketAddr) -> GatewayOutboundConfig {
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
        enabled: true,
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

fn target_outbound(id: &str) -> RuleTarget {
    RuleTarget::Outbound { id: id.to_owned() }
}

/// Open a CONNECT tunnel through an ingress, send `payload`, and read the
/// same number of bytes back from the echo origin.
async fn echo_through(
    ingress: SocketAddr,
    target: SocketAddr,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    let mut stream = TcpStream::connect(ingress)
        .await
        .map_err(|e| e.to_string())?;
    let authority = format!("{}:{}", target.ip(), target.port());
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

fn runtime() -> Arc<GatewayRuntime> {
    GatewayRuntime::new(
        Arc::new(NoSecrets),
        meshvia_gateway::runtime::GatewayOptions::default(),
    )
}

#[tokio::test]
async fn app_ingresses_apply_fixed_direct_block_custom_and_inherited_policies() {
    let echo = spawn_echo().await;
    let proxy_a = spawn_http_proxy().await;
    let proxy_b = spawn_http_proxy().await;
    let ob_a = http_outbound("出口 A", proxy_a.addr);
    let ob_b = http_outbound("出口 B", proxy_b.addr);
    let echo_target = ProxyTarget::new("127.0.0.1", echo.addr.port()).unwrap();

    let config = GatewayConfig {
        enabled: true,
        outbounds: vec![ob_a.clone(), ob_b.clone()],
        rules: vec![GatewayRuleConfig {
            id: "echo_port".to_owned(),
            kind: GatewayRuleKind::Port,
            value: echo.addr.port().to_string(),
            target: target_outbound(&ob_a.id),
            no_resolve: false,
        }],
        default_target: RuleTarget::Direct,
        app_ingresses: vec![
            app_ingress(
                "app_a",
                "应用 A",
                AppIngressPolicy::Target {
                    target: target_outbound(&ob_a.id),
                },
            ),
            app_ingress(
                "app_b",
                "应用 B",
                AppIngressPolicy::Target {
                    target: target_outbound(&ob_b.id),
                },
            ),
            app_ingress("app_c", "应用 C", AppIngressPolicy::Direct),
            app_ingress("app_d", "应用 D", AppIngressPolicy::Reject),
            app_ingress(
                "app_e",
                "应用 E",
                AppIngressPolicy::Custom {
                    rules: vec![GatewayRuleConfig {
                        id: "e_port".to_owned(),
                        kind: GatewayRuleKind::Port,
                        value: echo.addr.port().to_string(),
                        target: target_outbound(&ob_b.id),
                        no_resolve: false,
                    }],
                    fallback: None,
                },
            ),
            app_ingress(
                "app_f",
                "应用 F",
                AppIngressPolicy::Custom {
                    rules: Vec::new(),
                    fallback: Some(target_outbound(&ob_a.id)),
                },
            ),
            app_ingress(
                "app_g",
                "应用 G",
                AppIngressPolicy::Custom {
                    rules: vec![GatewayRuleConfig {
                        id: "g_other_port".to_owned(),
                        kind: GatewayRuleKind::Port,
                        value: "1".to_owned(),
                        target: target_outbound(&ob_b.id),
                        no_resolve: false,
                    }],
                    fallback: None,
                },
            ),
            app_ingress("app_h", "应用 H", AppIngressPolicy::Inherit),
        ],
        ..GatewayConfig::default()
    };
    let runtime = runtime();
    let status = runtime.apply(config.clone()).await.expect("apply");
    assert_eq!(status.state, GatewayState::Running);
    let views = runtime.app_ingress_status();
    assert_eq!(views.len(), 8);
    let listen_of = |id: &str| -> SocketAddr {
        views
            .iter()
            .find(|view| view.id == id)
            .and_then(|view| view.listen)
            .unwrap_or_else(|| panic!("missing app ingress {id}"))
    };

    let payload = b"per-app routing";
    // A → fixed outbound A.
    assert_eq!(
        echo_through(listen_of("app_a"), echo.addr, payload)
            .await
            .unwrap(),
        payload
    );
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 1);
    assert_eq!(proxy_b.hits.load(Ordering::SeqCst), 0);
    // B → fixed outbound B.
    assert_eq!(
        echo_through(listen_of("app_b"), echo.addr, payload)
            .await
            .unwrap(),
        payload
    );
    assert_eq!(proxy_b.hits.load(Ordering::SeqCst), 1);
    // C → always direct, no proxy involved.
    assert_eq!(
        echo_through(listen_of("app_c"), echo.addr, payload)
            .await
            .unwrap(),
        payload
    );
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 1);
    assert_eq!(proxy_b.hits.load(Ordering::SeqCst), 1);
    // D → blocked with 403.
    let blocked = echo_through(listen_of("app_d"), echo.addr, payload)
        .await
        .unwrap_err();
    assert!(blocked.contains("403"), "{blocked}");
    // E → custom port rule selects outbound B.
    assert_eq!(
        echo_through(listen_of("app_e"), echo.addr, payload)
            .await
            .unwrap(),
        payload
    );
    assert_eq!(proxy_b.hits.load(Ordering::SeqCst), 2);
    // F → no matching rule, explicit fallback outbound A.
    assert_eq!(
        echo_through(listen_of("app_f"), echo.addr, payload)
            .await
            .unwrap(),
        payload
    );
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 2);
    // G → custom rule misses, falls back to global rule (port → outbound A).
    assert_eq!(
        echo_through(listen_of("app_g"), echo.addr, payload)
            .await
            .unwrap(),
        payload
    );
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 3);
    // H → inherits global rules (port rule → outbound A).
    assert_eq!(
        echo_through(listen_of("app_h"), echo.addr, payload)
            .await
            .unwrap(),
        payload
    );
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 4);
    assert_eq!(proxy_b.hits.load(Ordering::SeqCst), 2);

    // Connection records carry the application policy identity and ingress.
    let snapshot = runtime.connections();
    let app_a_conn = snapshot
        .connections
        .iter()
        .find(|conn| conn.app_policy_id.as_deref() == Some("app_a"))
        .expect("connection for app_a");
    assert_eq!(app_a_conn.ingress, "app");
    assert_eq!(app_a_conn.app_policy_label.as_deref(), Some("应用 A"));
    assert_eq!(
        app_a_conn.app_key.as_deref(),
        Some("bundle:com.example.app_a")
    );
    assert_eq!(app_a_conn.outbound_label.as_deref(), Some("出口 A"));
    let app_c_conn = snapshot
        .connections
        .iter()
        .find(|conn| conn.app_policy_id.as_deref() == Some("app_c"))
        .expect("connection for app_c");
    assert_eq!(app_c_conn.outbound_kind.as_deref(), Some("direct"));
    let rejected = snapshot
        .connections
        .iter()
        .find(|conn| conn.app_policy_id.as_deref() == Some("app_d"))
        .expect("connection for app_d");
    assert!(rejected.failure.is_some());
    assert_eq!(
        rejected.status,
        meshvia_gateway::connections::ConnectionStatus::Rejected
    );
    // Every connection is from an app ingress, none from the mixed ingress.
    assert!(snapshot
        .connections
        .iter()
        .all(|conn| conn.app_policy_id.is_some()));
    let _ = echo_target;
    runtime.stop().await.unwrap();
    assert!(runtime.app_ingress_status().is_empty());
}

#[tokio::test]
async fn policy_groups_select_fallback_url_test_and_load_balance() {
    let echo = spawn_echo().await;
    let proxy_a = spawn_http_proxy().await;
    let proxy_b = spawn_http_proxy().await;
    let ob_a = http_outbound("A", proxy_a.addr);
    let ob_b = http_outbound("B", proxy_b.addr);
    // A proxy endpoint that is guaranteed closed (connection refused).
    let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = closed_listener.local_addr().unwrap();
    drop(closed_listener);
    let ob_down = http_outbound("Down", closed_addr);
    let probe_target = ProxyTarget::new("127.0.0.1", echo.addr.port()).unwrap();

    // 1. Select group uses the configured member.
    let select_config = GatewayConfig {
        enabled: true,
        outbounds: vec![ob_a.clone(), ob_b.clone()],
        rule_sets: Vec::new(),
        groups: vec![GatewayGroupConfig {
            id: "grp_select".to_owned(),
            name: "手动".to_owned(),
            kind: GatewayGroupKind::Select,
            members: vec![ob_a.id.clone(), ob_b.id.clone()],
            selected: Some(ob_b.id.clone()),
            interval_seconds: 300,
            timeout_ms: 4000,
            tolerance_ms: 50,
            cooldown_seconds: 60,
        }],
        rules: vec![GatewayRuleConfig {
            id: "to_group".to_owned(),
            kind: GatewayRuleKind::Port,
            value: echo.addr.port().to_string(),
            target: RuleTarget::Group {
                id: "grp_select".to_owned(),
            },
            no_resolve: false,
        }],
        ..GatewayConfig::default()
    };
    let rt = runtime();
    let status = rt.apply(select_config.clone()).await.unwrap();
    assert_eq!(status.state, GatewayState::Running);
    let listen = status.listen.unwrap();
    assert_eq!(
        echo_through(listen, echo.addr, b"select").await.unwrap(),
        b"select"
    );
    assert_eq!(proxy_b.hits.load(Ordering::SeqCst), 1);
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 0);
    rt.stop().await.unwrap();

    // 2. Fallback skips an unavailable first member once health is known.
    let fallback_config = GatewayConfig {
        enabled: true,
        outbounds: vec![ob_down.clone(), ob_b.clone()],
        groups: vec![GatewayGroupConfig {
            id: "grp_fallback".to_owned(),
            name: "故障转移".to_owned(),
            kind: GatewayGroupKind::Fallback,
            members: vec![ob_down.id.clone(), ob_b.id.clone()],
            selected: None,
            interval_seconds: 300,
            timeout_ms: 4000,
            tolerance_ms: 50,
            cooldown_seconds: 60,
        }],
        rules: vec![GatewayRuleConfig {
            id: "to_fallback".to_owned(),
            kind: GatewayRuleKind::Port,
            value: echo.addr.port().to_string(),
            target: RuleTarget::Group {
                id: "grp_fallback".to_owned(),
            },
            no_resolve: false,
        }],
        ..GatewayConfig::default()
    };
    let rt = runtime();
    rt.apply(fallback_config.clone()).await.unwrap();
    // Before probing, all members are unknown and the first is attempted.
    let probe = rt
        .probe_outbound(&fallback_config, Some(&ob_down.id), &probe_target)
        .await
        .unwrap();
    assert!(!probe.available);
    let probe_b = rt
        .probe_outbound(&fallback_config, Some(&ob_b.id), &probe_target)
        .await
        .unwrap();
    assert!(probe_b.available);
    let listen = rt.status().await.listen.unwrap();
    assert_eq!(
        echo_through(listen, echo.addr, b"fallback").await.unwrap(),
        b"fallback"
    );
    let snapshot = rt.connections();
    let last = snapshot.connections.first().unwrap();
    assert_eq!(last.outbound_label.as_deref(), Some("B"));
    rt.stop().await.unwrap();

    // 3. URL-test skips the unavailable member and chooses the healthy one.
    let urltest_config = GatewayConfig {
        enabled: true,
        outbounds: vec![ob_down.clone(), ob_b.clone()],
        groups: vec![GatewayGroupConfig {
            id: "grp_url".to_owned(),
            name: "延迟优选".to_owned(),
            kind: GatewayGroupKind::UrlTest,
            members: vec![ob_down.id.clone(), ob_b.id.clone()],
            selected: None,
            interval_seconds: 300,
            timeout_ms: 4000,
            tolerance_ms: 50,
            cooldown_seconds: 60,
        }],
        default_target: RuleTarget::Group {
            id: "grp_url".to_owned(),
        },
        ..GatewayConfig::default()
    };
    let rt = runtime();
    rt.apply(urltest_config.clone()).await.unwrap();
    rt.probe_outbound(&urltest_config, Some(&ob_down.id), &probe_target)
        .await
        .unwrap();
    rt.probe_outbound(&urltest_config, Some(&ob_b.id), &probe_target)
        .await
        .unwrap();
    let listen = rt.status().await.listen.unwrap();
    assert_eq!(
        echo_through(listen, echo.addr, b"urltest").await.unwrap(),
        b"urltest"
    );
    assert_eq!(
        rt.connections().connections[0].outbound_label.as_deref(),
        Some("B")
    );
    rt.stop().await.unwrap();

    // 4. Load balance alternates members per new connection.
    let before_a = proxy_a.hits.load(Ordering::SeqCst);
    let before_b = proxy_b.hits.load(Ordering::SeqCst);
    let balance_config = GatewayConfig {
        enabled: true,
        outbounds: vec![ob_a.clone(), ob_b.clone()],
        groups: vec![GatewayGroupConfig {
            id: "grp_lb".to_owned(),
            name: "负载均衡".to_owned(),
            kind: GatewayGroupKind::LoadBalance,
            members: vec![ob_a.id.clone(), ob_b.id.clone()],
            selected: None,
            interval_seconds: 300,
            timeout_ms: 4000,
            tolerance_ms: 50,
            cooldown_seconds: 60,
        }],
        default_target: RuleTarget::Group {
            id: "grp_lb".to_owned(),
        },
        ..GatewayConfig::default()
    };
    let rt = runtime();
    rt.apply(balance_config).await.unwrap();
    let listen = rt.status().await.listen.unwrap();
    assert_eq!(
        echo_through(listen, echo.addr, b"one").await.unwrap(),
        b"one"
    );
    assert_eq!(
        echo_through(listen, echo.addr, b"two").await.unwrap(),
        b"two"
    );
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst) - before_a, 1);
    assert_eq!(proxy_b.hits.load(Ordering::SeqCst) - before_b, 1);
    rt.stop().await.unwrap();
}

#[tokio::test]
async fn app_rate_limits_are_enforced_per_direction_and_connection_limit_applies() {
    let echo = spawn_echo().await;
    let make = |upload: Option<u64>, download: Option<u64>, max_conn: Option<u32>| {
        let mut ingress = app_ingress("app_rl", "限速应用", AppIngressPolicy::Direct);
        ingress.upload_limit_bps = upload;
        ingress.download_limit_bps = download;
        ingress.max_connections = max_conn;
        GatewayConfig {
            enabled: true,
            app_ingresses: vec![ingress],
            ..GatewayConfig::default()
        }
    };
    let payload = vec![0x5au8; 64 * 1024];

    // Upload limited to 32 KiB/s: 64 KiB (minus small burst) takes > 1s.
    let rt = runtime();
    rt.apply(make(Some(32 * 1024), None, None)).await.unwrap();
    let listen = rt.app_ingress_status()[0].listen.unwrap();
    let started = Instant::now();
    let echoed = echo_through(listen, echo.addr, &payload).await.unwrap();
    let upload_elapsed = started.elapsed();
    assert_eq!(echoed.len(), payload.len());
    assert!(
        upload_elapsed >= Duration::from_millis(1000),
        "upload limit too permissive: {upload_elapsed:?}"
    );
    assert!(
        upload_elapsed < Duration::from_secs(5),
        "upload limit stalled: {upload_elapsed:?}"
    );
    rt.stop().await.unwrap();

    // Download limited to 32 KiB/s while upload is unlimited.
    let rt = runtime();
    rt.apply(make(None, Some(32 * 1024), None)).await.unwrap();
    let listen = rt.app_ingress_status()[0].listen.unwrap();
    let started = Instant::now();
    let echoed = echo_through(listen, echo.addr, &payload).await.unwrap();
    let download_elapsed = started.elapsed();
    assert_eq!(echoed.len(), payload.len());
    assert!(
        download_elapsed >= Duration::from_millis(1000),
        "download limit too permissive: {download_elapsed:?}"
    );
    assert!(download_elapsed < Duration::from_secs(5));
    rt.stop().await.unwrap();

    // Unlimited completes quickly.
    let rt = runtime();
    rt.apply(make(None, None, None)).await.unwrap();
    let listen = rt.app_ingress_status()[0].listen.unwrap();
    let started = Instant::now();
    echo_through(listen, echo.addr, &payload).await.unwrap();
    assert!(
        started.elapsed() < Duration::from_secs(2),
        "unlimited ingress should not be delayed"
    );
    rt.stop().await.unwrap();

    // max_connections = 1 rejects a second concurrent connection.
    let rt = runtime();
    rt.apply(make(None, None, Some(1))).await.unwrap();
    let listen = rt.app_ingress_status()[0].listen.unwrap();
    let mut first = TcpStream::connect(listen).await.unwrap();
    let authority = format!("127.0.0.1:{}", echo.addr.port());
    first
        .write_all(format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut head = [0u8; 39];
    first.read_exact(&mut head).await.unwrap();
    assert!(String::from_utf8_lossy(&head).starts_with("HTTP/1.1 200"));

    let mut second = TcpStream::connect(listen).await.unwrap();
    let _ = second
        .write_all(format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n").as_bytes())
        .await;
    let mut probe = [0u8; 1];
    let closed = tokio::time::timeout(Duration::from_millis(500), second.read(&mut probe))
        .await
        .map(|result| matches!(result, Ok(0) | Err(_)));
    assert_eq!(
        closed,
        Ok(true),
        "second connection must be rejected while the first is active"
    );
    let view = &rt.app_ingress_status()[0];
    assert!(view.rejected >= 1);
    drop(first);
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert_eq!(
        echo_through(listen, echo.addr, b"after").await.unwrap(),
        b"after"
    );
    rt.stop().await.unwrap();
}

#[tokio::test]
async fn hot_update_swaps_app_policy_without_dropping_existing_tunnels() {
    let echo = spawn_echo().await;
    let proxy_a = spawn_http_proxy().await;
    let proxy_b = spawn_http_proxy().await;
    let ob_a = http_outbound("A", proxy_a.addr);
    let ob_b = http_outbound("B", proxy_b.addr);
    let base = GatewayConfig {
        enabled: true,
        outbounds: vec![ob_a.clone(), ob_b.clone()],
        app_ingresses: vec![app_ingress(
            "app_hot",
            "热更新应用",
            AppIngressPolicy::Target {
                target: target_outbound(&ob_a.id),
            },
        )],
        ..GatewayConfig::default()
    };
    let rt = runtime();
    rt.apply(base.clone()).await.unwrap();
    let listen = rt.app_ingress_status()[0].listen.unwrap();

    // Open a tunnel through A and keep it alive across the update.
    let mut long_lived = TcpStream::connect(listen).await.unwrap();
    let authority = format!("127.0.0.1:{}", echo.addr.port());
    long_lived
        .write_all(format!("CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n\r\n").as_bytes())
        .await
        .unwrap();
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") {
        long_lived.read_exact(&mut byte).await.unwrap();
        head.push(byte[0]);
    }
    assert!(String::from_utf8_lossy(&head).starts_with("HTTP/1.1 200"));
    long_lived.write_all(b"before").await.unwrap();
    let mut buf = [0u8; 6];
    long_lived.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"before");
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 1);

    let mut updated = base.clone();
    updated.app_ingresses[0].policy = AppIngressPolicy::Target {
        target: target_outbound(&ob_b.id),
    };
    rt.apply(updated).await.unwrap();
    // Same listener stays bound (restart key unchanged).
    assert_eq!(rt.app_ingress_status()[0].listen.unwrap(), listen);

    // Existing tunnel keeps its pinned outbound A and stays usable.
    long_lived.write_all(b"still").await.unwrap();
    let mut buf = [0u8; 5];
    long_lived.read_exact(&mut buf).await.unwrap();
    assert_eq!(&buf, b"still");
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 1);

    // New connections use outbound B.
    assert_eq!(
        echo_through(listen, echo.addr, b"after").await.unwrap(),
        b"after"
    );
    assert_eq!(proxy_b.hits.load(Ordering::SeqCst), 1);
    assert_eq!(proxy_a.hits.load(Ordering::SeqCst), 1);
    drop(long_lived);
    rt.stop().await.unwrap();
}

#[tokio::test]
async fn rule_sets_work_end_to_end_and_invalid_ingress_config_is_rejected() {
    let echo = spawn_echo().await;
    let proxy = spawn_http_proxy().await;
    let ob = http_outbound("A", proxy.addr);
    let config = GatewayConfig {
        enabled: true,
        outbounds: vec![ob.clone()],
        rule_sets: vec![GatewayRuleSetConfig {
            id: "local_net".to_owned(),
            kind: meshvia_gateway::policy::GatewayRuleSetKind::IpCidr,
            entries: vec!["127.0.0.0/8".to_owned()],
        }],
        rules: vec![GatewayRuleConfig {
            id: "rs_rule".to_owned(),
            kind: GatewayRuleKind::RuleSet,
            value: "local_net".to_owned(),
            target: target_outbound(&ob.id),
            no_resolve: false,
        }],
        default_target: RuleTarget::Direct,
        ..GatewayConfig::default()
    };
    let rt = runtime();
    let status = rt.apply(config).await.unwrap();
    let listen = status.listen.unwrap();
    assert_eq!(
        echo_through(listen, echo.addr, b"ruleset").await.unwrap(),
        b"ruleset"
    );
    assert_eq!(proxy.hits.load(Ordering::SeqCst), 1);
    rt.stop().await.unwrap();

    // Invalid ingress references are rejected before anything starts.
    let bad = GatewayConfig {
        enabled: true,
        app_ingresses: vec![app_ingress(
            "bad_app",
            "Bad",
            AppIngressPolicy::Target {
                target: RuleTarget::Outbound {
                    id: "missing".to_owned(),
                },
            },
        )],
        ..GatewayConfig::default()
    };
    let rt = runtime();
    assert!(rt.apply(bad).await.is_err());
    assert_ne!(rt.status().await.state, GatewayState::Running);
    let _ = GatewayMode::Rule;
    let _ = GatewayGroupKind::Select;
}
