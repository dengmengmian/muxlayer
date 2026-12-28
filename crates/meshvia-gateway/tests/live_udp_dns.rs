//! Live UDP data-plane acceptance through the real MeshVia ingress.
//!
//! These tests are not part of the deterministic gate. They send a DNS query
//! through `SOCKS5 UDP ASSOCIATE` and require a real DNS response with
//! `QR=1`, `RCODE=0` and at least one answer. A successful handshake alone is
//! never accepted as evidence.
//!
//! ```text
//! cargo test -p meshvia-gateway --test live_udp_dns -- --ignored --nocapture
//! ```

use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use meshvia_gateway::runtime::{
    GatewayConfig, GatewayOptions, GatewayOutboundConfig, GatewayOutboundKind, GatewayRuntime,
    GatewayState, SecretResolver,
};
use meshvia_gateway::snapshot::ProxyEndpoint;
use meshvia_types::{ErrorCode, MeshError};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use zeroize::Zeroizing;

const DNS_SERVER: &str = "223.5.5.5";
const DNS_PORT: u16 = 53;

struct StaticSecrets(BTreeMap<String, Zeroizing<String>>);

impl StaticSecrets {
    fn new(reference: &str, secret: &str) -> Self {
        let mut map = BTreeMap::new();
        map.insert(reference.to_owned(), Zeroizing::new(secret.to_owned()));
        Self(map)
    }
}

#[async_trait]
impl SecretResolver for StaticSecrets {
    async fn resolve(&self, reference: &str) -> Result<Zeroizing<String>, MeshError> {
        self.0
            .get(reference)
            .map(|secret| Zeroizing::new(secret.to_string()))
            .ok_or_else(|| {
                MeshError::with_context(ErrorCode::SecretStoreFailed, "missing test secret")
            })
    }
}

fn dns_query() -> Vec<u8> {
    let mut query = Vec::new();
    query.extend_from_slice(&0x4d56u16.to_be_bytes()); // "MV"
    query.extend_from_slice(&0x0100u16.to_be_bytes());
    query.extend_from_slice(&1u16.to_be_bytes());
    query.extend_from_slice(&0u16.to_be_bytes());
    query.extend_from_slice(&0u16.to_be_bytes());
    query.extend_from_slice(&0u16.to_be_bytes());
    for label in ["example", "com"] {
        query.push(label.len() as u8);
        query.extend_from_slice(label.as_bytes());
    }
    query.push(0);
    query.extend_from_slice(&1u16.to_be_bytes()); // A
    query.extend_from_slice(&1u16.to_be_bytes()); // IN
    query
}

fn assert_dns_response(response: &[u8]) {
    assert!(response.len() >= 12, "DNS response is too short");
    assert_eq!(&response[..2], &0x4d56u16.to_be_bytes(), "DNS ID mismatch");
    let flags = u16::from_be_bytes([response[2], response[3]]);
    assert_ne!(flags & 0x8000, 0, "the response bit is not set");
    assert_eq!(flags & 0x000f, 0, "DNS rcode is not success");
    let answers = u16::from_be_bytes([response[6], response[7]]);
    assert!(answers >= 1, "DNS response has no answers");
}

async fn spawn_tcp_echo() -> SocketAddr {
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

async fn open_udp_association(proxy: SocketAddr) -> (TcpStream, SocketAddr) {
    let mut client = TcpStream::connect(proxy).await.unwrap();
    client.write_all(&[5, 1, 0]).await.unwrap();
    let mut greeting = [0u8; 2];
    client.read_exact(&mut greeting).await.unwrap();
    assert_eq!(greeting, [5, 0]);
    client
        .write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0])
        .await
        .unwrap();
    let mut reply = [0u8; 10];
    client.read_exact(&mut reply).await.unwrap();
    assert_eq!(reply[1], 0, "UDP ASSOCIATE was refused");
    let relay = SocketAddr::from((
        std::net::Ipv4Addr::new(reply[4], reply[5], reply[6], reply[7]),
        u16::from_be_bytes([reply[8], reply[9]]),
    ));
    (client, relay)
}

fn dns_request(target: &str, port: u16, query: &[u8]) -> Vec<u8> {
    let mut request = vec![0u8, 0, 0];
    match target.parse::<std::net::IpAddr>().unwrap() {
        std::net::IpAddr::V4(address) => {
            request.push(1);
            request.extend_from_slice(&address.octets());
        }
        std::net::IpAddr::V6(address) => {
            request.push(4);
            request.extend_from_slice(&address.octets());
        }
    }
    request.extend_from_slice(&port.to_be_bytes());
    request.extend_from_slice(query);
    request
}

async fn dns_over_ingress(proxy: SocketAddr) -> Vec<u8> {
    let (_control, relay) = open_udp_association(proxy).await;
    let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    client
        .send_to(&dns_request(DNS_SERVER, DNS_PORT, &dns_query()), relay)
        .await
        .unwrap();
    let mut buffer = [0u8; 4096];
    let (read, _) = tokio::time::timeout(Duration::from_secs(8), client.recv_from(&mut buffer))
        .await
        .expect("DNS over SOCKS5 UDP timed out")
        .unwrap();
    // Skip the SOCKS5 UDP response header.
    let offset = match buffer[3] {
        1 => 10,
        4 => 22,
        other => panic!("unexpected response address type {other}"),
    };
    buffer[offset..read].to_vec()
}

fn options_for(target: SocketAddr) -> GatewayOptions {
    GatewayOptions {
        probe_target: meshvia_gateway::proxy::ProxyTarget::new(
            target.ip().to_string(),
            target.port(),
        )
        .unwrap(),
        probe_timeout: Duration::from_secs(3),
        stop_timeout: Duration::from_secs(3),
        ..GatewayOptions::default()
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires efanapp on 127.0.0.1:7898 and real DNS"]
async fn efanapp_socks5_udp_carries_a_real_dns_query() {
    let tcp_echo = spawn_tcp_echo().await;
    let base = GatewayOutboundConfig {
        id: String::new(),
        label: "efanapp 7898".to_owned(),
        kind: GatewayOutboundKind::Socks5,
        endpoint: ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 7898,
        },
        method: None,
        secret_reference: None,
        enabled: true,
        subscription_id: None,
        server_name: None,
        tls_insecure: false,
    };
    let id = base.derived_id().unwrap().to_string();
    let config = GatewayConfig {
        enabled: true,
        listen_port: 0,
        default_outbound: Some(id.clone()),
        outbounds: vec![GatewayOutboundConfig { id, ..base }],
        ..GatewayConfig::default()
    };
    let runtime = GatewayRuntime::new(
        Arc::new(StaticSecrets(BTreeMap::new())),
        options_for(tcp_echo),
    );
    let status = runtime.apply(config).await.unwrap();
    assert_eq!(status.state, GatewayState::Running);
    let response = dns_over_ingress(status.listen.unwrap()).await;
    assert_dns_response(&response);
    runtime.stop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires MESHVIA_SS_INTEROP_SERVER and real DNS"]
async fn native_shadowsocks_udp_carries_a_real_dns_query() {
    let binary = std::env::var("MESHVIA_SS_INTEROP_SERVER")
        .expect("set MESHVIA_SS_INTEROP_SERVER to an independent Shadowsocks server binary");
    let reserved = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let ss_address = reserved.local_addr().unwrap();
    drop(reserved);
    let mut child = std::process::Command::new(binary)
        .args([
            "-s",
            &ss_address.to_string(),
            "-password",
            "meshvia-live-password",
            "-cipher",
            "AEAD_AES_256_GCM",
            "-udp",
        ])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .expect("the independent server binary must start");
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if TcpStream::connect(ss_address).await.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let tcp_echo = spawn_tcp_echo().await;
    let base = GatewayOutboundConfig {
        id: String::new(),
        label: "interop shadowsocks".to_owned(),
        kind: GatewayOutboundKind::Shadowsocks,
        endpoint: ProxyEndpoint {
            host: ss_address.ip().to_string(),
            port: ss_address.port(),
        },
        method: Some("aes-256-gcm".to_owned()),
        secret_reference: Some("test/ss".to_owned()),
        enabled: true,
        subscription_id: None,
        server_name: None,
        tls_insecure: false,
    };
    let id = base.derived_id().unwrap().to_string();
    let config = GatewayConfig {
        enabled: true,
        listen_port: 0,
        default_outbound: Some(id.clone()),
        outbounds: vec![GatewayOutboundConfig { id, ..base }],
        ..GatewayConfig::default()
    };
    let runtime = GatewayRuntime::new(
        Arc::new(StaticSecrets::new("test/ss", "meshvia-live-password")),
        options_for(tcp_echo),
    );
    let status = runtime.apply(config).await.unwrap();
    assert_eq!(status.state, GatewayState::Running);
    let response = dns_over_ingress(status.listen.unwrap()).await;
    assert_dns_response(&response);
    runtime.stop().await.unwrap();
    let _ = child.kill();
    let _ = child.wait();
}
