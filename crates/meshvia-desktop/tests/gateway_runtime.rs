//! Desktop-level gateway integration: persisted intent, loopback ingress and
//! the platform secret store, without a GUI.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::time::Duration;

use base64::Engine as _;
use meshvia_desktop::{DesktopService, GatewaySecrets, GatewayState};
use meshvia_gateway::runtime::SecretResolver;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

fn temp_dir(tag: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!(
        "meshvia-desktop-gateway-{tag}-{}",
        std::process::id()
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

async fn spawn_echo() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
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
    let mut request = vec![5, 1, 0, 1];
    request.extend_from_slice(&[127, 0, 0, 1]);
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

#[tokio::test]
async fn gateway_is_off_until_enabled_and_serves_real_traffic() {
    let dir = temp_dir("direct");
    let service = DesktopService::open_with_options(&dir, true).await.unwrap();
    let initial = service.gateway_view().await;
    assert_eq!(initial.status.state, GatewayState::Disabled);
    assert!(initial.status.listen.is_none());

    let view = service.set_gateway_enabled(true).await.unwrap();
    assert_eq!(view.status.state, GatewayState::Running);
    let listen = view.status.listen.unwrap();
    assert!(listen.ip().is_loopback());

    let echo = spawn_echo().await;
    assert_eq!(socks5_round_trip(listen, echo).await, b"ping");

    let stopped = service.set_gateway_enabled(false).await.unwrap();
    assert_eq!(stopped.status.state, GatewayState::Disabled);
    assert!(stopped.status.listen.is_none());

    let config = std::fs::read(dir.join("desktop.json")).unwrap();
    let config: serde_json::Value = serde_json::from_slice(&config).unwrap();
    assert_eq!(config["gateway"]["enabled"], false);
    assert_eq!(config["gateway"]["listen_port"], 0);
}

async fn spawn_http_target() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut buffer = [0u8; 4096];
                let _ = stream.read(&mut buffer).await;
                let _ = stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-length: 7\r\nconnection: close\r\n\r\nmeshvia",
                    )
                    .await;
            });
        }
    });
    address
}

fn curl_through_gateway(listen: SocketAddr, target: SocketAddr, socks: bool) -> String {
    let proxy = if socks {
        format!("socks5h://{listen}")
    } else {
        format!("http://{listen}")
    };
    let output = std::process::Command::new("curl")
        .args([
            "-sS",
            "--max-time",
            "5",
            "--noproxy",
            "",
            "--proxy",
            &proxy,
            &format!("http://{target}/"),
        ])
        .env_remove("ALL_PROXY")
        .env_remove("all_proxy")
        .env_remove("NO_PROXY")
        .env_remove("no_proxy")
        .output()
        .expect("curl is available in the gate environment");
    assert!(
        output.status.success(),
        "curl failed (proxy {proxy}): {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn curl_uses_the_http_and_socks5_ingress_as_a_real_client() {
    let dir = temp_dir("curl");
    let service = DesktopService::open_with_options(&dir, true).await.unwrap();
    let view = service.set_gateway_enabled(true).await.unwrap();
    let listen = view.status.listen.unwrap();
    let target = spawn_http_target().await;
    assert_eq!(curl_through_gateway(listen, target, false), "meshvia");
    assert_eq!(curl_through_gateway(listen, target, true), "meshvia");
    service.set_gateway_enabled(false).await.unwrap();
}

#[tokio::test]
async fn shadowsocks_nodes_keep_the_password_out_of_config_and_in_the_secret_store() {
    let dir = temp_dir("shadowsocks");
    let service = DesktopService::open_with_options(&dir, true).await.unwrap();
    let view = service
        .gateway_add_shadowsocks(
            "Home SS".to_owned(),
            "127.0.0.1".to_owned(),
            8388,
            "aes-256-gcm".to_owned(),
            "test-password".to_owned(),
        )
        .await
        .unwrap();
    assert_eq!(view.outbounds.len(), 1);
    assert_eq!(view.outbounds[0].label, "Home SS");
    let reference = view.config.outbounds[0]
        .secret_reference
        .clone()
        .expect("a Shadowsocks node has a secret reference");
    assert!(!reference.contains("test-password"));

    let raw = std::fs::read_to_string(dir.join("desktop.json")).unwrap();
    assert!(!raw.contains("test-password"));
    let secrets = GatewaySecrets::open(&dir, true).unwrap();
    assert_eq!(
        &*secrets.resolve(&reference).await.unwrap(),
        "test-password"
    );

    let credentials = base64::engine::general_purpose::STANDARD
        .encode("aes-128-gcm:link-password@outline.example:8388");
    let view = service
        .gateway_import_access_key(
            format!("ss://{credentials}#Imported"),
            Some("Imported".to_owned()),
        )
        .await
        .unwrap();
    assert_eq!(view.outbounds.len(), 2);
    let raw = std::fs::read_to_string(dir.join("desktop.json")).unwrap();
    assert!(!raw.contains("link-password"));

    let id = view.outbounds[0].id.clone();
    let reference = view
        .config
        .outbounds
        .iter()
        .find(|outbound| outbound.id == id)
        .and_then(|outbound| outbound.secret_reference.clone())
        .expect("secret reference");
    let view = service.gateway_remove_outbound(&id).await.unwrap();
    assert_eq!(view.outbounds.len(), 1);
    assert!(secrets.resolve(&reference).await.is_err());
}

#[tokio::test]
async fn enabled_direct_gateway_is_restored_after_a_service_restart() {
    let dir = temp_dir("restore");
    {
        let service = DesktopService::open_with_options(&dir, true).await.unwrap();
        let view = service.set_gateway_enabled(true).await.unwrap();
        assert_eq!(view.status.state, GatewayState::Running);
    }
    let service = DesktopService::open_with_options(&dir, true).await.unwrap();
    let restored = service.gateway_view().await;
    assert_eq!(restored.status.state, GatewayState::Running);
    assert!(restored.status.listen.is_some());
    let stopped = service.set_gateway_enabled(false).await.unwrap();
    assert_eq!(stopped.status.state, GatewayState::Disabled);
    tokio::time::sleep(Duration::from_millis(50)).await;
}

/// A loopback proxy that accepts HTTP CONNECT and SOCKS5 CONNECT. It only
/// performs the handshake the discovery probe needs; the data path is covered
/// by the gateway tests.
async fn spawn_handshake_proxy() -> SocketAddr {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                return;
            };
            tokio::spawn(async move {
                let mut first = [0u8; 1];
                if stream.peek(&mut first).await.is_err() {
                    return;
                }
                if first[0] == 0x05 {
                    let mut greeting = [0u8; 2];
                    if stream.read_exact(&mut greeting).await.is_err() {
                        return;
                    }
                    let mut methods = vec![0u8; usize::from(greeting[1])];
                    if stream.read_exact(&mut methods).await.is_err() {
                        return;
                    }
                    if stream.write_all(&[5, 0]).await.is_err() {
                        return;
                    }
                    let mut header = [0u8; 4];
                    if stream.read_exact(&mut header).await.is_err() {
                        return;
                    }
                    let address_len = match header[3] {
                        1 => 4,
                        4 => 16,
                        3 => {
                            let mut length = [0u8; 1];
                            if stream.read_exact(&mut length).await.is_err() {
                                return;
                            }
                            usize::from(length[0])
                        }
                        _ => return,
                    };
                    let mut discard = vec![0u8; address_len + 2];
                    if stream.read_exact(&mut discard).await.is_err() {
                        return;
                    }
                    if header[1] == 0x01 {
                        let _ = stream.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                    } else {
                        // UDP ASSOCIATE is refused by this test proxy; the
                        // discovery probe must not turn that into UDP success.
                        let _ = stream.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await;
                    }
                } else {
                    // This test proxy is SOCKS5-only. The HTTP CONNECT probe
                    // must fail instead of being inferred from SOCKS5.
                    let _ = stream.shutdown().await;
                }
            });
        }
    });
    address
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
#[ignore = "waits for the real macOS listener snapshot and the bounded discovery watcher"]
async fn discovered_local_proxy_is_adopted_only_after_explicit_action() {
    let dir = temp_dir("discovery-adopt");
    let proxy = spawn_handshake_proxy().await;
    let service = DesktopService::open_with_options(&dir, true).await.unwrap();

    let deadline = std::time::Instant::now() + Duration::from_secs(30);
    let mut candidate = None;
    while std::time::Instant::now() < deadline {
        let view = service.gateway_discovery().await;
        if let Some(found) = view
            .candidates
            .iter()
            .find(|candidate| candidate.endpoint.port == proxy.port() && candidate.available)
            .cloned()
        {
            candidate = Some(found);
            break;
        }
        tokio::time::sleep(Duration::from_millis(500)).await;
    }
    let candidate = candidate.expect("the local listener must be discovered");
    assert!(candidate
        .protocols
        .iter()
        .any(|protocol| protocol == "socks5"));
    assert!(candidate.adopted_outbound.is_none());

    // Adoption is explicit. It enables the node but must not select it.
    let view = service
        .gateway_adopt_discovered(&candidate.id, "socks5")
        .await
        .unwrap();
    assert_eq!(view.outbounds.len(), 1);
    assert!(view.outbounds[0].enabled);
    assert_eq!(view.config.default_outbound, None);
    assert_eq!(view.config.outbounds[0].endpoint.port, proxy.port());

    // Re-adopting the same discovered endpoint is idempotent.
    let view = service
        .gateway_adopt_discovered(&candidate.id, "socks5")
        .await
        .unwrap();
    assert_eq!(view.outbounds.len(), 1);
    assert_eq!(view.config.default_outbound, None);

    let discovery = service.gateway_discovery().await;
    let found = discovery
        .candidates
        .iter()
        .find(|item| item.id == candidate.id)
        .expect("the candidate remains present");
    assert_eq!(
        found.adopted_outbound.as_deref(),
        Some(view.outbounds[0].id.as_str())
    );

    // A protocol that never passed a real handshake is refused.
    let error = service
        .gateway_adopt_discovered(&candidate.id, "http_connect")
        .await;
    assert!(error.is_err());
}
