//! Desktop-level traffic policy, authenticated node and subscription tests.
//!
//! These tests use real loopback proxy servers and a real subscription HTTP
//! server. They assert actual forwarded traffic, not configuration success.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Duration;

use meshvia_desktop::{DesktopService, GatewayMode, GatewayRuleKind, GatewayState, RuleTarget};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

fn temp_dir(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "meshvia-desktop-policy-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

async fn spawn_echo(ip: &str) -> SocketAddr {
    let listener = TcpListener::bind((ip, 0)).await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                loop {
                    let Ok(read) = stream.read(&mut buffer).await else {
                        return;
                    };
                    if read == 0 {
                        return;
                    }
                    if stream.write_all(&buffer[..read]).await.is_err() {
                        return;
                    }
                }
            });
        }
    });
    address
}

async fn socks5_round_trip(proxy: SocketAddr, target: SocketAddr) -> Vec<u8> {
    let mut client = TcpStream::connect(proxy).await.unwrap();
    client.write_all(&[5, 1, 0]).await.unwrap();
    let mut greeting = [0u8; 2];
    client.read_exact(&mut greeting).await.unwrap();
    assert_eq!(greeting, [5, 0]);
    let mut request = vec![5, 1, 0];
    match target.ip() {
        std::net::IpAddr::V4(address) => {
            request.push(1);
            request.extend_from_slice(&address.octets());
        }
        std::net::IpAddr::V6(address) => {
            request.push(4);
            request.extend_from_slice(&address.octets());
        }
    }
    request.extend_from_slice(&target.port().to_be_bytes());
    client.write_all(&request).await.unwrap();
    let mut reply = [0u8; 10];
    client.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0);
    client.write_all(b"ping").await.unwrap();
    let mut echo = [0u8; 4];
    client.read_exact(&mut echo).await.unwrap();
    echo.to_vec()
}

async fn spawn_http_connect_proxy(
    credentials: Option<(&'static str, &'static str)>,
) -> (SocketAddr, Arc<AtomicU64>) {
    use base64::Engine;
    let expected = credentials.map(|(username, password)| {
        format!(
            "Proxy-Authorization: Basic {}",
            base64::engine::general_purpose::STANDARD.encode(format!("{username}:{password}"))
        )
    });
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let accepted = Arc::new(AtomicU64::new(0));
    let counter = accepted.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            let expected = expected.clone();
            let counter = counter.clone();
            tokio::spawn(async move {
                let mut buffer = Vec::new();
                let mut byte = [0u8; 1];
                while buffer.len() < 8192 {
                    if stream.read_exact(&mut byte).await.is_err() {
                        return;
                    }
                    buffer.push(byte[0]);
                    if buffer.ends_with(b"\r\n\r\n") {
                        break;
                    }
                }
                let request = String::from_utf8_lossy(&buffer).into_owned();
                let Some(target) = request.lines().next().and_then(|line| {
                    let mut parts = line.split_whitespace();
                    (parts.next() == Some("CONNECT"))
                        .then(|| parts.next())
                        .flatten()
                }) else {
                    let _ = stream
                        .write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\n\r\n")
                        .await;
                    return;
                };
                if let Some(expected) = expected {
                    if !request
                        .lines()
                        .any(|line| line.eq_ignore_ascii_case(&expected))
                    {
                        let _ = stream
                            .write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\ncontent-length: 0\r\n\r\n")
                            .await;
                        return;
                    }
                }
                let Ok(target) = target.parse::<SocketAddr>() else {
                    let _ = stream
                        .write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\n\r\n")
                        .await;
                    return;
                };
                let Ok(mut upstream) = TcpStream::connect(target).await else {
                    let _ = stream
                        .write_all(b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\n\r\n")
                        .await;
                    return;
                };
                counter.fetch_add(1, Ordering::Relaxed);
                let _ = stream
                    .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                    .await;
                let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
            });
        }
    });
    (address, accepted)
}

struct SubscriptionServer {
    address: SocketAddr,
    response: Arc<StdMutex<(u16, String)>>,
}

impl SubscriptionServer {
    async fn start(body: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        let response = Arc::new(StdMutex::new((200, body)));
        let current = response.clone();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                let current = current.clone();
                tokio::spawn(async move {
                    let mut buffer = [0u8; 8192];
                    let _ = stream.read(&mut buffer).await;
                    let (status, body) = current
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .clone();
                    let reason = if status == 200 { "OK" } else { "Error" };
                    let response = format!(
                        "HTTP/1.1 {status} {reason}\r\ncontent-type: text/plain; charset=utf-8\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(response.as_bytes()).await;
                });
            }
        });
        Self { address, response }
    }

    fn set(&self, status: u16, body: String) {
        *self
            .response
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = (status, body);
    }

    fn url(&self) -> String {
        format!("http://{}/subscribe?token=secret-token", self.address)
    }
}

fn clash_http_node(proxy: SocketAddr, name: &str) -> String {
    format!(
        "mixed-port: 7890\nproxies:\n  - name: {name}\n    type: http\n    server: 127.0.0.1\n    port: {}\n    username: static-user\n    password: super-secret\nproxy-groups:\n  - name: auto\n    type: select\n",
        proxy.port()
    )
}

async fn wait_for_closed(service: &DesktopService, id: u64) {
    for _ in 0..80 {
        if service
            .gateway_connections()
            .connections
            .iter()
            .any(|connection| {
                connection.id == id
                    && connection.status == meshvia_gateway::connections::ConnectionStatus::Closed
            })
        {
            return;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("connection {id} did not close");
}

#[tokio::test]
async fn subscription_preview_apply_refresh_failure_and_rollback_are_real() {
    let dir = temp_dir("subscription");
    let service = DesktopService::open_with_options(&dir, true).await.unwrap();
    let echo = spawn_echo("127.0.0.1").await;
    let (proxy, proxy_connections) =
        spawn_http_connect_proxy(Some(("static-user", "super-secret"))).await;
    let subscription = SubscriptionServer::start(clash_http_node(proxy, "Sub HTTP")).await;

    let preview = service
        .gateway_preview_subscription(Some(subscription.url()), None)
        .await
        .unwrap();
    assert_eq!(preview.nodes.len(), 1);
    assert!(preview.nodes[0].has_credentials);
    let serialized = serde_json::to_string(&preview).unwrap();
    assert!(!serialized.contains("super-secret"));
    assert!(!serialized.contains("secret-token"));

    let applied = service
        .gateway_apply_subscription(&preview.preview_id, "Test subscription".to_owned(), None)
        .await
        .unwrap();
    assert!(applied.view.status.state == GatewayState::Disabled);
    assert_eq!(applied.view.outbounds.len(), 1);
    assert_eq!(applied.view.subscriptions.len(), 1);
    let subscription_id = applied.view.subscriptions[0].id.clone();
    assert!(applied.view.subscriptions[0].refreshable);
    let node_id = applied.view.outbounds[0].id.clone();
    assert!(applied.view.outbounds[0].has_credentials);

    let saved = std::fs::read_to_string(dir.join("desktop.json")).unwrap();
    assert!(!saved.contains("super-secret"));
    assert!(!saved.contains("secret-token"));

    service
        .set_gateway_default(Some(node_id.clone()))
        .await
        .unwrap();
    let view = service.set_gateway_enabled(true).await.unwrap();
    let listen = view.status.listen.unwrap();
    assert_eq!(socks5_round_trip(listen, echo).await, b"ping");
    assert!(proxy_connections.load(Ordering::Relaxed) >= 1);
    let snapshot = service.gateway_connections();
    let connection = snapshot
        .connections
        .iter()
        .find(|connection| {
            connection.status == meshvia_gateway::connections::ConnectionStatus::Active
        })
        .expect("the proxied connection is recorded");
    assert_eq!(connection.outbound_label.as_deref(), Some("Sub HTTP"));
    assert!(connection.upload_bytes >= 4);
    assert!(connection.download_bytes >= 4);
    service.gateway_disconnect_connection(connection.id);
    wait_for_closed(&service, connection.id).await;

    // A broken update must retain the previous node, default and traffic path.
    subscription.set(200, "not a subscription".to_owned());
    let error = service
        .gateway_refresh_subscription(&subscription_id)
        .await
        .unwrap_err();
    assert!(error.context.is_some());
    let after = service.gateway_view().await;
    assert_eq!(after.outbounds.len(), 1);
    assert_eq!(
        after.config.default_outbound.as_deref(),
        Some(node_id.as_str())
    );
    assert_eq!(after.subscriptions.len(), 1);
    assert_eq!(socks5_round_trip(listen, echo).await, b"ping");

    subscription.set(500, String::new());
    assert!(service
        .gateway_refresh_subscription(&subscription_id)
        .await
        .is_err());
    assert_eq!(service.gateway_view().await.outbounds.len(), 1);

    // A valid update with one unsupported protocol applies the valid node and
    // reports the skipped one; the default node remains present.
    let body = clash_http_node(proxy, "Sub HTTP").replace(
        "proxy-groups:",
        "  - name: Broken\n    type: vmess\n    server: 198.51.100.9\n    port: 443\nproxy-groups:",
    );
    subscription.set(200, body);
    let refreshed = service
        .gateway_refresh_subscription(&subscription_id)
        .await
        .unwrap();
    assert_eq!(refreshed.valid, 1);
    assert_eq!(refreshed.unsupported, 1);
    assert_eq!(refreshed.view.outbounds.len(), 1);
    assert_eq!(socks5_round_trip(listen, echo).await, b"ping");

    // Removing the node that is still the default exit must be refused and
    // must keep the last usable configuration.
    subscription.set(
        200,
        "proxies:\n  - name: Other\n    type: http\n    server: 198.51.100.20\n    port: 8080\n"
            .to_owned(),
    );
    assert!(service
        .gateway_refresh_subscription(&subscription_id)
        .await
        .is_err());
    let retained = service.gateway_view().await;
    assert_eq!(retained.outbounds.len(), 1);
    assert_eq!(
        retained.config.default_outbound.as_deref(),
        Some(node_id.as_str())
    );
    assert_eq!(retained.outbounds[0].endpoint.port, proxy.port());
    assert_eq!(socks5_round_trip(listen, echo).await, b"ping");

    service.set_gateway_enabled(false).await.unwrap();
}

#[tokio::test]
async fn rules_modes_reorder_and_referenced_node_removal_are_typed() {
    let dir = temp_dir("rules");
    let service = DesktopService::open_with_options(&dir, true).await.unwrap();
    let local_echo = spawn_echo("127.0.0.1").await;
    let proxy_echo = spawn_echo("::1").await;
    let (proxy, _) = spawn_http_connect_proxy(None).await;
    let view = service
        .gateway_add_proxy(
            "Local HTTP".to_owned(),
            "http_connect".to_owned(),
            "127.0.0.1".to_owned(),
            proxy.port(),
        )
        .await
        .unwrap();
    let node_id = view.outbounds[0].id.clone();

    let view = service
        .gateway_add_rule(
            GatewayRuleKind::IpCidr,
            "127.0.0.1/32".to_owned(),
            RuleTarget::Direct,
        )
        .await
        .unwrap();
    let direct_rule = view.rules[0].id.clone();
    let view = service
        .gateway_add_rule(
            GatewayRuleKind::IpCidr,
            "::1/128".to_owned(),
            RuleTarget::Outbound {
                id: node_id.clone(),
            },
        )
        .await
        .unwrap();
    let proxy_rule = view.rules[1].id.clone();
    let view = service
        .gateway_add_rule(
            GatewayRuleKind::IpCidr,
            "203.0.113.0/24".to_owned(),
            RuleTarget::Reject,
        )
        .await
        .unwrap();
    assert_eq!(view.rules.len(), 3);
    assert_eq!(view.default_rule.hits, 0);

    // Reorder: moving the proxy rule to the top must be persisted.
    let view = service.gateway_move_rule(&proxy_rule, true).await.unwrap();
    assert_eq!(view.rules[0].id, proxy_rule);
    assert_eq!(view.rules[1].id, direct_rule);
    let mode = service.set_gateway_mode(GatewayMode::Rule).await.unwrap();
    assert_eq!(mode.config.mode, GatewayMode::Rule);

    let view = service.set_gateway_enabled(true).await.unwrap();
    let listen = view.status.listen.unwrap();
    assert_eq!(socks5_round_trip(listen, local_echo).await, b"ping");
    assert_eq!(socks5_round_trip(listen, proxy_echo).await, b"ping");

    // A rejected target is rejected before any upstream connection.
    let mut client = TcpStream::connect(listen).await.unwrap();
    client.write_all(&[5, 1, 0]).await.unwrap();
    let mut greeting = [0u8; 2];
    client.read_exact(&mut greeting).await.unwrap();
    let mut request = vec![5, 1, 0, 1, 203, 0, 113, 9];
    request.extend_from_slice(&443u16.to_be_bytes());
    client.write_all(&request).await.unwrap();
    let mut reply = [0u8; 10];
    client.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0x02);

    let view = service.gateway_view().await;
    let hits = |id: &str| {
        view.rules
            .iter()
            .find(|rule| rule.id == id)
            .map(|rule| rule.hits)
            .unwrap_or(0)
    };
    assert_eq!(hits(&direct_rule), 1);
    assert_eq!(hits(&proxy_rule), 1);
    let rejected_rule = view.rules[2].id.clone();
    assert_eq!(hits(&rejected_rule), 1);

    // A rule still references the node, so removal must be refused.
    let error = service.gateway_remove_outbound(&node_id).await.unwrap_err();
    assert_eq!(error.code, meshvia_types::ErrorCode::InvalidConfiguration);
    assert!(error.context.unwrap_or_default().contains("规则"));

    // Global mode ignores rules and uses the default exit (DIRECT here).
    service.set_gateway_mode(GatewayMode::Global).await.unwrap();
    assert_eq!(socks5_round_trip(listen, local_echo).await, b"ping");
    // Direct mode also ignores the reject rule.
    service.set_gateway_mode(GatewayMode::Direct).await.unwrap();
    service.set_gateway_enabled(false).await.unwrap();
}
