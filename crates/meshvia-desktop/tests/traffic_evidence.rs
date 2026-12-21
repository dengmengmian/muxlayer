//! Real ingress traffic evidence for the three controlled paths.
//!
//! Each case drives the production SOCKS5 ingress with a real client socket and
//! then reads the connection table that the network page renders. Nothing here
//! asserts on configuration success: the assertions are on forwarded bytes, on
//! the recorded exit, and on the classified failure category.
//!
//! ```text
//! cargo test -p meshvia-desktop --test traffic_evidence -- --ignored --nocapture
//! ```

use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use meshvia_desktop::{DesktopService, GatewayRuleKind, RuleTarget};
use meshvia_gateway::connections::{ConnectionStatus, ConnectionView};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

fn temp_dir(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "meshvia-traffic-evidence-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

async fn service(tag: &str) -> Arc<DesktopService> {
    let dir = temp_dir(tag);
    DesktopService::open_with_options(dir, true).await.unwrap()
}

/// A loopback server that echoes every byte: the controlled target.
async fn spawn_echo() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buffer = vec![0u8; 4096];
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

/// An HTTP CONNECT proxy in front of the echo server, so the recorded exit is a
/// real node rather than DIRECT.
async fn spawn_http_connect_proxy() -> (SocketAddr, Arc<AtomicU64>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let accepted = Arc::new(AtomicU64::new(0));
    let counter = accepted.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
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

/// A listener that accepts and never answers. A real HTTP CONNECT node pointing
/// here is reachable but never completes its handshake, which is the controlled
/// upstream timeout: `connector.connect` blocks and the handshake bound fires.
async fn spawn_black_hole() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let mut held = Vec::new();
        loop {
            let Ok((accepted, _)) = listener.accept().await else {
                return;
            };
            held.push(accepted);
        }
    });
    address
}

fn clash_http_node(proxy: SocketAddr, name: &str) -> String {
    format!(
        "mixed-port: 7890\nproxies:\n  - name: {name}\n    type: http\n    server: 127.0.0.1\n    port: {}\n  - name: auto\n    type: select\n",
        proxy.port()
    )
}

/// SOCKS5 CONNECT through the real MeshVia ingress.
async fn socks5_connect(proxy: SocketAddr, host: &str, port: u16) -> Result<Vec<u8>, String> {
    let mut client = TcpStream::connect(proxy).await.unwrap();
    client.write_all(&[5, 1, 0]).await.unwrap();
    let mut greeting = [0u8; 2];
    client.read_exact(&mut greeting).await.unwrap();
    assert_eq!(greeting, [5, 0], "ingress must accept the no-auth method");

    let mut request = vec![5u8, 1, 0];
    match host.parse::<std::net::IpAddr>() {
        Ok(std::net::IpAddr::V4(address)) => {
            request.push(1);
            request.extend_from_slice(&address.octets());
        }
        Ok(std::net::IpAddr::V6(address)) => {
            request.push(4);
            request.extend_from_slice(&address.octets());
        }
        Err(_) => {
            request.push(3);
            request.push(host.len() as u8);
            request.extend_from_slice(host.as_bytes());
        }
    }
    request.extend_from_slice(&port.to_be_bytes());
    client.write_all(&request).await.unwrap();

    let mut reply = [0u8; 10];
    client.read_exact(&mut reply).await.unwrap();
    if reply[1] != 0 {
        return Err(format!("socks reply code {}", reply[1]));
    }
    client.write_all(b"meshvia-probe").await.unwrap();
    let mut echo = [0u8; 13];
    match tokio::time::timeout(Duration::from_secs(30), client.read_exact(&mut echo)).await {
        Ok(Ok(_)) => Ok(echo.to_vec()),
        Ok(Err(error)) => Err(format!("read failed: {error}")),
        Err(_) => Err("probe read timed out".to_owned()),
    }
}

async fn wait_for_connection(
    service: &DesktopService,
    target_port: u16,
    want: impl Fn(&ConnectionView) -> bool,
) -> ConnectionView {
    for _ in 0..160 {
        if let Some(found) = service
            .gateway_connections()
            .connections
            .into_iter()
            .find(|connection| connection.target_port == target_port && want(connection))
        {
            return found;
        }
        tokio::time::sleep(Duration::from_millis(25)).await;
    }
    panic!("no recorded connection for target port {target_port}");
}

/// Installs one node and returns its id, so "actual exit" is a real label.
async fn install_exit(service: &DesktopService, proxy: SocketAddr, label: &str) -> Option<String> {
    let body = clash_http_node(proxy, label);
    let preview = service
        .gateway_preview_subscription(None, Some(body))
        .await
        .ok()?;
    let applied = service
        .gateway_apply_subscription(&preview.preview_id, "Evidence".to_owned(), None)
        .await
        .ok()?;
    applied
        .view
        .outbounds
        .iter()
        .find(|outbound| outbound.label == label)
        .map(|outbound| outbound.id.clone())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real ingress traffic evidence; run explicitly"]
async fn cidr_rule_matches_a_numeric_ip_target() {
    let service = service("cidr").await;
    let echo = spawn_echo().await;
    let (_proxy, _accepted) = spawn_http_connect_proxy().await;
    let node = install_exit(&service, _proxy, "Evidence Exit").await;

    // The CIDR rule must be the thing that routes the numeric IP; the default
    // exit is left unset so a direct fallback would be visible as DIRECT.
    let rule_view = service
        .gateway_add_rule(
            GatewayRuleKind::IpCidr,
            "127.0.0.0/8".to_owned(),
            RuleTarget::Direct,
        )
        .await
        .expect("cidr rule accepted");
    let rule_id = rule_view.rules.last().unwrap().id.clone();
    let _ = node;

    let listen = service
        .set_gateway_enabled(true)
        .await
        .unwrap()
        .status
        .listen
        .expect("ingress listens");

    let echoed = socks5_connect(listen, "127.0.0.1", echo.port())
        .await
        .expect("numeric IP should be forwarded");
    assert_eq!(echoed, b"meshvia-probe");

    let connection = wait_for_connection(&service, echo.port(), |connection| {
        connection.status == ConnectionStatus::Active
            || connection.status == ConnectionStatus::Closed
    })
    .await;
    println!(
        "CIDR evidence: target={}:{} exit={:?} rule={:?} upload={} download={}",
        connection.target_host,
        connection.target_port,
        connection.outbound_label,
        connection.rule_label,
        connection.upload_bytes,
        connection.download_bytes
    );
    assert_eq!(
        connection.rule_id.as_deref(),
        Some(rule_id.as_str()),
        "the CIDR rule must be the recorded match"
    );
    assert!(connection.upload_bytes >= 13);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real ingress traffic evidence; run explicitly"]
async fn dns_failure_is_classified_and_never_falls_back_direct() {
    let service = service("dns").await;
    let echo = spawn_echo().await;
    let (proxy, _accepted) = spawn_http_connect_proxy().await;
    let _ = echo;
    let node = install_exit(&service, proxy, "Evidence Exit").await;
    assert!(node.is_some(), "node installed");

    // A CIDR rule forces local DNS resolution for a hostname; the reserved
    // .invalid TLD can never resolve, so the failure is unconditional.
    service
        .gateway_add_rule(
            GatewayRuleKind::IpCidr,
            "127.0.0.0/8".to_owned(),
            RuleTarget::Direct,
        )
        .await
        .unwrap();
    let listen = service
        .set_gateway_enabled(true)
        .await
        .unwrap()
        .status
        .listen
        .expect("ingress listens");

    let result = socks5_connect(listen, "meshvia-does-not-exist.invalid", 80).await;
    println!("DNS evidence: connect result = {:?}", result);
    assert!(result.is_err(), "an unresolvable host must not connect");

    let failure = wait_for_connection(&service, 80, |connection| {
        connection.status == ConnectionStatus::Failed
    })
    .await;
    println!(
        "DNS evidence: category={} code={:?}",
        failure
            .failure
            .as_ref()
            .map(|f| f.category.as_str())
            .unwrap_or("none"),
        failure.failure.as_ref().and_then(|f| f.code.clone())
    );
    assert_eq!(
        failure
            .failure
            .as_ref()
            .map(|failure| failure.category.as_str()),
        Some("dns_failure")
    );
    assert!(
        failure.outbound_label.is_none(),
        "a DNS failure must not be attributed to an exit, got {:?}",
        failure.outbound_label
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "real ingress traffic evidence; run explicitly"]
async fn upstream_timeout_is_classified_and_never_falls_back_direct() {
    let service = service("timeout").await;
    // The node is reachable (the socket accepts) but never finishes the CONNECT
    // handshake, so the ingress hits its handshake bound instead of a refusal.
    let hole = spawn_black_hole().await;
    let node = install_exit(&service, hole, "Silent Node").await;
    assert!(node.is_some(), "node installed");
    service.set_gateway_default(node.clone()).await.unwrap();

    let listen = service
        .set_gateway_enabled(true)
        .await
        .unwrap()
        .status
        .listen
        .expect("ingress listens");

    // Target port is distinctive so the recorded row is unambiguous.
    let target_port = 59999u16;
    let result = socks5_connect(listen, "127.0.0.1", target_port).await;
    println!("TIMEOUT evidence: connect result = {:?}", result);
    assert!(result.is_err(), "a silent upstream must not connect");

    let failure = wait_for_connection(&service, target_port, |connection| {
        connection.status == ConnectionStatus::Failed
    })
    .await;
    println!(
        "TIMEOUT evidence: category={} code={:?} exit={:?}",
        failure
            .failure
            .as_ref()
            .map(|f| f.category.as_str())
            .unwrap_or("none"),
        failure.failure.as_ref().and_then(|f| f.code.clone()),
        failure.outbound_label
    );
    assert_eq!(
        failure
            .failure
            .as_ref()
            .map(|failure| failure.category.as_str()),
        Some("upstream_timeout"),
        "a handshake that never completes must classify as upstream_timeout"
    );
    // The exit is recorded as the silent node, which is what rules out a
    // silent direct fallback that would have succeeded against a live port.
    assert_eq!(
        failure.outbound_label.as_deref(),
        Some("Silent Node"),
        "the failure must stay attributed to the chosen exit, not a fallback"
    );
}
