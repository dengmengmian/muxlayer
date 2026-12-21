//! Red/Green acceptance for the control-plane proxy policy.
//!
//! The historical failure: the desktop app was launched with
//! `http_proxy=https_proxy=all_proxy=127.0.0.1:7898`; when that proxy stopped,
//! Controller member requests and lease renewal failed even though the
//! Controller was directly reachable. These tests keep a fake proxy listener
//! and a fake Controller in the same process and assert which egress path is
//! actually used.
//!
//! Proxy environment variables are process-global. This file contains exactly
//! one test so the test harness cannot run two environment mutations in
//! parallel.

use std::net::SocketAddr;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use meshvia_connect::control::ControllerClient;
use meshvia_connect::control_plane::ControlPlaneNetworkPolicy;
use meshvia_connect::identity::DeviceIdentity;
use meshvia_types::ErrorCode;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

const CONTROLLER_JSON: &str = r#"{"protocol":"CTRL/1-P1","controller_public":"0000000000000000000000000000000000000000000000000000000000000000","version":"test"}"#;

fn ok_response() -> Vec<u8> {
    format!(
        "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
        CONTROLLER_JSON.len(),
        CONTROLLER_JSON
    )
    .into_bytes()
}

async fn read_headers(stream: &mut TcpStream) -> Vec<u8> {
    let mut buffer = Vec::new();
    let mut byte = [0u8; 1];
    while buffer.len() < 16 * 1024 {
        match stream.read_exact(&mut byte).await {
            Ok(_) => {
                buffer.push(byte[0]);
                if buffer.ends_with(b"\r\n\r\n") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    buffer
}

/// A minimal HTTP forward proxy. It answers any request (absolute-form or
/// CONNECT) itself with the fake Controller JSON and counts connections. That
/// is enough to prove whether reqwest chose the proxy; it never contacts the
/// origin, which also lets us use an unresolvable controller hostname for the
/// "proxy is the only route" case.
async fn spawn_http_proxy() -> (SocketAddr, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    spawn_http_proxy_on(listener, address).await
}

async fn spawn_http_proxy_on(
    listener: TcpListener,
    address: SocketAddr,
) -> (SocketAddr, Arc<AtomicUsize>, tokio::task::JoinHandle<()>) {
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            counter.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let request = read_headers(&mut stream).await;
                if request.starts_with(b"CONNECT ") {
                    let _ = stream
                        .write_all(
                            b"HTTP/1.1 502 Bad Gateway\r\ncontent-length: 0\r\nconnection: close\r\n\r\n",
                        )
                        .await;
                } else {
                    let _ = stream.write_all(&ok_response()).await;
                }
                let _ = stream.shutdown().await;
            });
        }
    });
    (address, hits, task)
}

/// Minimal SOCKS5 server (no auth) that tunnels to the requested target.
async fn spawn_socks5_proxy() -> (SocketAddr, Arc<AtomicUsize>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            counter.fetch_add(1, Ordering::SeqCst);
            tokio::spawn(async move {
                let mut header = [0u8; 2];
                if stream.read_exact(&mut header).await.is_err() || header[0] != 5 {
                    return;
                }
                let mut methods = vec![0u8; usize::from(header[1])];
                if stream.read_exact(&mut methods).await.is_err() {
                    return;
                }
                let _ = stream.write_all(&[5, 0]).await;
                let mut request = [0u8; 4];
                if stream.read_exact(&mut request).await.is_err() || request[1] != 1 {
                    return;
                }
                if request[3] != 1 {
                    // Tests use a literal proxy address, so reqwest sends an
                    // IPv4 target. Anything else is refused, not guessed.
                    let _ = stream.write_all(&[5, 8, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                    return;
                }
                let mut address = [0u8; 4];
                if stream.read_exact(&mut address).await.is_err() {
                    return;
                }
                let mut port = [0u8; 2];
                if stream.read_exact(&mut port).await.is_err() {
                    return;
                }
                let target =
                    SocketAddr::from((std::net::Ipv4Addr::from(address), u16::from_be_bytes(port)));
                let Ok(mut upstream) = TcpStream::connect(target).await else {
                    let _ = stream.write_all(&[5, 5, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                    return;
                };
                let _ = stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
            });
        }
    });
    (address, hits)
}

async fn spawn_controller() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let _ = read_headers(&mut stream).await;
                let _ = stream.write_all(&ok_response()).await;
                let _ = stream.shutdown().await;
            });
        }
    });
    address
}

fn clear_proxy_env() {
    for key in [
        "HTTP_PROXY",
        "http_proxy",
        "HTTPS_PROXY",
        "https_proxy",
        "ALL_PROXY",
        "all_proxy",
        "NO_PROXY",
        "no_proxy",
    ] {
        std::env::remove_var(key);
    }
}

fn client(
    base: &str,
    policy: ControlPlaneNetworkPolicy,
) -> Result<ControllerClient, meshvia_types::MeshError> {
    ControllerClient::with_network_policy(base, Arc::new(DeviceIdentity::generate()), None, policy)
}

#[tokio::test(flavor = "current_thread")]
async fn control_plane_never_silently_inherits_a_dead_or_live_proxy() {
    clear_proxy_env();
    let controller = spawn_controller().await;
    let controller_base = format!("http://{controller}");
    let (proxy, proxy_hits, proxy_task) = spawn_http_proxy().await;
    let proxy_url = format!("http://{proxy}");
    let dead = {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        listener.local_addr().unwrap()
    };
    let dead_url = format!("http://{dead}");

    // 1. Regression: a dead proxy in the environment must not affect the
    //    default controller client. This is the exact historical incident.
    std::env::set_var("http_proxy", &dead_url);
    std::env::set_var("HTTP_PROXY", &dead_url);
    std::env::set_var("https_proxy", &dead_url);
    std::env::set_var("all_proxy", &dead_url);
    let direct =
        ControllerClient::new(&controller_base, Arc::new(DeviceIdentity::generate()), None)
            .unwrap();
    assert_eq!(direct.network_policy(), &ControlPlaneNetworkPolicy::Direct);
    assert!(direct.controller_info().await.is_ok());
    assert_eq!(proxy_hits.load(Ordering::SeqCst), 0);

    // 1b. Red side of the same experiment: reqwest's default builder (what
    //     the old ControllerClient used) really does route through the dead
    //     proxy. This keeps the regression test from passing vacuously.
    let legacy = reqwest::Client::builder()
        .timeout(std::time::Duration::from_secs(2))
        .build()
        .unwrap();
    let legacy_error = legacy
        .get(format!("{controller_base}/p1/controller"))
        .send()
        .await
        .unwrap_err();
    assert!(
        legacy_error.is_connect() || legacy_error.is_timeout(),
        "legacy client unexpectedly succeeded: {legacy_error}"
    );

    // 2. The environment policy is an explicit opt-in and really uses the
    //    proxy; with a dead proxy it fails closed with a typed error and does
    //    not fall back to a direct connection.
    let environment = client(&controller_base, ControlPlaneNetworkPolicy::Environment).unwrap();
    let error = environment.controller_info().await.unwrap_err();
    assert_eq!(error.code, ErrorCode::ControllerUnavailable);
    assert_eq!(proxy_hits.load(Ordering::SeqCst), 0);

    // 3. A live proxy makes the environment policy work.
    std::env::set_var("http_proxy", &proxy_url);
    std::env::set_var("HTTP_PROXY", &proxy_url);
    let environment = client(&controller_base, ControlPlaneNetworkPolicy::Environment).unwrap();
    assert!(environment.controller_info().await.is_ok());
    assert!(proxy_hits.load(Ordering::SeqCst) > 0);

    // 4. An explicit proxy wins over a dead environment and can be the only
    //    route to the controller (unresolvable origin hostname).
    std::env::set_var("http_proxy", &dead_url);
    let explicit = client(
        "http://controller.invalid:8080",
        ControlPlaneNetworkPolicy::Explicit {
            url: proxy_url.clone(),
            no_proxy: None,
        },
    )
    .unwrap();
    assert!(explicit.controller_info().await.is_ok());

    // 5. An explicit no-proxy entry bypasses the proxy for the controller
    //    host; this is a user instruction, not a silent direct fallback.
    let before = proxy_hits.load(Ordering::SeqCst);
    let bypass = client(
        &controller_base,
        ControlPlaneNetworkPolicy::Explicit {
            url: proxy_url.clone(),
            no_proxy: Some("127.0.0.1".to_owned()),
        },
    )
    .unwrap();
    assert!(bypass.controller_info().await.is_ok());
    assert_eq!(proxy_hits.load(Ordering::SeqCst), before);

    // 6. SOCKS5 is a first-class explicit proxy scheme.
    let (socks, socks_hits) = spawn_socks5_proxy().await;
    let socks_client = client(
        &controller_base,
        ControlPlaneNetworkPolicy::Explicit {
            url: format!("socks5://{socks}"),
            no_proxy: None,
        },
    )
    .unwrap();
    assert!(socks_client.controller_info().await.is_ok());
    assert!(socks_hits.load(Ordering::SeqCst) > 0);

    // 7. A proxy that stops and restarts is revisited on the next request;
    //    the client does not permanently fall back to direct. While it is
    //    down, environment policy fails closed.
    proxy_task.abort();
    let _ = proxy_task.await;
    let environment = client(&controller_base, ControlPlaneNetworkPolicy::Environment).unwrap();
    let error = environment.controller_info().await.unwrap_err();
    assert_eq!(error.code, ErrorCode::ControllerUnavailable);
    let mut restarted = None;
    for _ in 0..50 {
        if let Ok(listener) = TcpListener::bind(proxy).await {
            restarted = Some(listener);
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
    let listener = restarted.expect("proxy port must become available again");
    let (_, restarted_hits, _restarted_task) = spawn_http_proxy_on(listener, proxy).await;
    let environment = client(&controller_base, ControlPlaneNetworkPolicy::Environment).unwrap();
    assert!(environment.controller_info().await.is_ok());
    assert!(restarted_hits.load(Ordering::SeqCst) > 0);

    // 8. Invalid explicit configuration is rejected at construction time.
    let invalid = client(
        &controller_base,
        ControlPlaneNetworkPolicy::Explicit {
            url: "ftp://127.0.0.1:21".to_owned(),
            no_proxy: None,
        },
    );
    assert!(invalid.is_err());

    // 9. Uppercase environment variables are observed too. (HTTP_PROXY is
    //    ignored when REQUEST_METHOD is set, because that indicates CGI; we
    //    only assert the ambient test process environment.)
    std::env::remove_var("REQUEST_METHOD");
    std::env::remove_var("http_proxy");
    std::env::set_var("HTTP_PROXY", &proxy_url);
    let environment = client(&controller_base, ControlPlaneNetworkPolicy::Environment).unwrap();
    assert!(environment.controller_info().await.is_ok());
    std::env::remove_var("HTTP_PROXY");

    // 10. ALL_PROXY is honored by the environment policy as well.
    std::env::set_var("ALL_PROXY", &proxy_url);
    let environment = client(&controller_base, ControlPlaneNetworkPolicy::Environment).unwrap();
    assert!(environment.controller_info().await.is_ok());
    std::env::remove_var("ALL_PROXY");

    clear_proxy_env();
}
