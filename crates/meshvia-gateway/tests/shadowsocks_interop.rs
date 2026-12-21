//! Cross-implementation Shadowsocks interoperability.
//!
//! The server is `go-shadowsocks2` v0.1.5 (Apache-2.0), a separate
//! implementation from the `shadowsocks` crate used by MeshVia. Run explicitly:
//!
//! ```text
//! MESHVIA_SS_INTEROP_SERVER=/path/to/go-shadowsocks2 \
//!   cargo test -p meshvia-gateway --test shadowsocks_interop -- --ignored --nocapture
//! ```
//!
//! The test proves TCP, UDP, and wrong-password rejection against that server.
//! It is not part of the deterministic gate because it needs the external
//! binary; a missing binary is a failure, never a silent skip.

use std::net::SocketAddr;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use meshvia_gateway::proxy::ProxyTarget;
use meshvia_gateway::shadowsocks::{ShadowsocksClient, ShadowsocksUdpClient};
use meshvia_gateway::snapshot::ProxyEndpoint;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket};

const PASSWORD: &str = "meshvia-interop-password";
const METHOD: &str = "aes-256-gcm";

struct Server {
    child: Child,
    address: SocketAddr,
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn binary() -> PathBuf {
    PathBuf::from(
        std::env::var("MESHVIA_SS_INTEROP_SERVER")
            .expect("set MESHVIA_SS_INTEROP_SERVER to an independent Shadowsocks server binary"),
    )
}

async fn free_port() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    listener.local_addr().unwrap().port()
}

#[allow(clippy::zombie_processes)] // `Server` kills and reaps the child in Drop.
async fn start_server() -> Server {
    let port = free_port().await;
    let child = Command::new(binary())
        .args([
            "-s",
            &format!("127.0.0.1:{port}"),
            "-password",
            PASSWORD,
            "-cipher",
            "AEAD_AES_256_GCM",
            "-udp",
            "-verbose",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("the independent server binary must start");
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let deadline = std::time::Instant::now() + Duration::from_secs(5);
    while std::time::Instant::now() < deadline {
        if tokio::net::TcpStream::connect(address).await.is_ok() {
            return Server { child, address };
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    panic!("the independent server did not start listening on {address}");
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

async fn spawn_udp_echo() -> SocketAddr {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let address = socket.local_addr().unwrap();
    tokio::spawn(async move {
        let mut buffer = vec![0u8; 65_535];
        loop {
            let Ok((read, peer)) = socket.recv_from(&mut buffer).await else {
                return;
            };
            if socket.send_to(&buffer[..read], peer).await.is_err() {
                return;
            }
        }
    });
    address
}

fn endpoint(address: SocketAddr) -> ProxyEndpoint {
    ProxyEndpoint {
        host: address.ip().to_string(),
        port: address.port(),
    }
}

#[tokio::test]
#[ignore = "requires MESHVIA_SS_INTEROP_SERVER (go-shadowsocks2 or another implementation)"]
async fn tcp_and_udp_work_against_an_independent_shadowsocks_server() {
    let server = start_server().await;
    let tcp_echo = spawn_tcp_echo().await;
    let udp_echo = spawn_udp_echo().await;
    let target = ProxyTarget::new("127.0.0.1", tcp_echo.port()).unwrap();

    let client = ShadowsocksClient::new(
        &endpoint(server.address),
        METHOD,
        PASSWORD,
        Duration::from_secs(3),
    )
    .unwrap();
    let probe = client.probe(&target, Duration::from_secs(3)).await;
    assert!(
        probe.is_available(),
        "TCP through go-shadowsocks2 failed: {probe:?}"
    );

    let mut stream = client.connect_stream(&target).await.unwrap();
    stream.write_all(b"interop-tcp").await.unwrap();
    let mut echo = [0u8; 11];
    tokio::time::timeout(Duration::from_secs(3), stream.read_exact(&mut echo))
        .await
        .expect("TCP echo timed out")
        .unwrap();
    assert_eq!(&echo, b"interop-tcp");

    let udp_target = ProxyTarget::new("127.0.0.1", udp_echo.port()).unwrap();
    let udp = ShadowsocksUdpClient::connect(
        &endpoint(server.address),
        METHOD,
        PASSWORD,
        Duration::from_secs(3),
    )
    .await
    .unwrap();
    udp.send_to(&udp_target, b"interop-udp").await.unwrap();
    let mut buffer = [0u8; 4096];
    let (read, source) = tokio::time::timeout(Duration::from_secs(3), udp.recv_from(&mut buffer))
        .await
        .expect("UDP response timed out")
        .unwrap();
    assert_eq!(&buffer[..read], b"interop-udp");
    assert_eq!(source.port, udp_echo.port());
    drop(server);
}

#[tokio::test]
#[ignore = "requires MESHVIA_SS_INTEROP_SERVER (go-shadowsocks2 or another implementation)"]
async fn a_wrong_password_is_rejected_by_the_independent_server() {
    let server = start_server().await;
    let tcp_echo = spawn_tcp_echo().await;
    let target = ProxyTarget::new("127.0.0.1", tcp_echo.port()).unwrap();
    let client = ShadowsocksClient::new(
        &endpoint(server.address),
        METHOD,
        "wrong-password",
        Duration::from_secs(2),
    )
    .unwrap();
    let probe = client.probe(&target, Duration::from_secs(2)).await;
    assert!(
        !probe.is_available(),
        "a wrong password must not be reported as available: {probe:?}"
    );
    drop(server);
}
