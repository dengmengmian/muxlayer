//! Native Shadowsocks client built on the `shadowsocks` protocol crate.
//!
//! MeshVia owns routing, policy and the ingress. This adapter only performs the
//! Shadowsocks handshake and exposes a byte stream or datagram socket; it never
//! installs routes, changes DNS or falls back to direct egress.
//!
//! The password is supplied by the platform secret store. This module never
//! serializes it, never includes it in an error or a log, and never stores it in
//! the outbound registry.

use std::net::{IpAddr, SocketAddr};
use std::str::FromStr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use async_trait::async_trait;
use meshvia_types::{ErrorCode, MeshError};
use shadowsocks::config::{ServerAddr, ServerConfig, ServerType};
use shadowsocks::context::{Context, SharedContext};
use shadowsocks::crypto::CipherKind;
use shadowsocks::net::ConnectOpts;
use shadowsocks::relay::socks5::Address;
use shadowsocks::relay::tcprelay::proxy_stream::ProxyClientStream;
use shadowsocks::relay::udprelay::proxy_socket::ProxySocket;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

use crate::inbound::{InboundOutbound, OutboundUdp, ProxyStream};
use crate::outbound::OutboundId;
use crate::proxy::{ProxyHandshake, ProxyProbe, ProxyProtocol, ProxyTarget};
use crate::snapshot::ProxyEndpoint;

pub struct ShadowsocksClient {
    endpoint: ProxyEndpoint,
    config: ServerConfig,
    context: SharedContext,
}

impl ShadowsocksClient {
    /// Build a client after validating the cipher and deriving the key. This
    /// does not open a connection; `probe` performs the real protocol check.
    pub fn new(
        endpoint: &ProxyEndpoint,
        method: &str,
        password: &str,
        timeout: Duration,
    ) -> Result<Self, MeshError> {
        let cipher = CipherKind::from_str(method).map_err(|_| {
            MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                format!("Shadowsocks cipher {method:?} is not supported by the native adapter"),
            )
        })?;
        if !cipher.is_aead() && !cipher.is_aead_2022() {
            return Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                format!("Shadowsocks cipher {method:?} is not an enabled AEAD cipher"),
            ));
        }
        let address = server_addr(endpoint)?;
        let mut config = ServerConfig::new(address, password, cipher).map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "Shadowsocks cipher or password is invalid for the selected method",
            )
        })?;
        config.set_timeout(timeout);
        Ok(Self {
            endpoint: endpoint.clone(),
            config,
            context: Context::new_shared(ServerType::Local),
        })
    }

    pub fn endpoint(&self) -> &ProxyEndpoint {
        &self.endpoint
    }

    /// Open the TCP tunnel. The target header is sent on the first write, so a
    /// successful return only proves reachability of the Shadowsocks server;
    /// callers that need end-to-end proof must exchange bytes (`probe`).
    pub async fn connect_stream(&self, target: &ProxyTarget) -> Result<ProxyStream, MeshError> {
        let address = address_for(target);
        let opts = ConnectOpts {
            bind_interface: meshvia_connect::platform::outbound_bypass_interface(),
            ..ConnectOpts::default()
        };
        let stream = ProxyClientStream::connect_with_opts(
            self.context.clone(),
            &self.config,
            address,
            &opts,
        )
        .await
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!(
                    "Shadowsocks connection to {} failed: {error}",
                    self.endpoint.label()
                ),
            )
        })?;
        Ok(Box::pin(stream))
    }

    /// Create a fresh UDP transport for one ingress association. The same
    /// `ServerConfig` (and therefore the derived key) is reused without
    /// retaining the plaintext password.
    pub async fn udp_client(&self) -> Result<ShadowsocksUdpClient, MeshError> {
        let opts = ConnectOpts {
            bind_interface: meshvia_connect::platform::outbound_bypass_interface(),
            ..ConnectOpts::default()
        };
        let socket = ProxySocket::connect_with_opts(self.context.clone(), &self.config, &opts)
            .await
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!(
                        "Shadowsocks UDP connection to {} failed: {error}",
                        self.endpoint.label()
                    ),
                )
            })?;
        Ok(ShadowsocksUdpClient { socket })
    }

    /// A real end-to-end probe: open the tunnel, send a minimal HTTP request to
    /// the target, and require at least one response byte. A listening
    /// Shadowsocks port alone never counts as available.
    pub async fn probe(&self, target: &ProxyTarget, timeout: Duration) -> ProxyProbe {
        let started = Instant::now();
        let mut reached_server = false;
        let outcome = tokio::time::timeout(timeout, async {
            let mut stream = self.connect_stream(target).await?;
            reached_server = true;
            let request = format!(
                "HEAD / HTTP/1.0\r\nHost: {}\r\nUser-Agent: MeshVia-Gateway-Probe\r\n\r\n",
                target.authority()
            );
            stream
                .write_all(request.as_bytes())
                .await
                .map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("writing through Shadowsocks failed: {error}"),
                    )
                })?;
            let mut byte = [0u8; 1];
            let read = stream.read(&mut byte).await.map_err(|error| {
                MeshError::with_context(
                    ErrorCode::HandshakeFailed,
                    format!("reading through Shadowsocks failed: {error}"),
                )
            })?;
            if read == 0 {
                return Err(MeshError::with_context(
                    ErrorCode::HandshakeFailed,
                    "Shadowsocks server closed before the target responded",
                ));
            }
            Ok(())
        })
        .await;

        let (handshake, detail) = match outcome {
            Ok(Ok(())) => (
                ProxyHandshake::Available,
                "real HTTP response received through Shadowsocks".to_owned(),
            ),
            Ok(Err(error)) => (
                ProxyHandshake::Rejected,
                format!("Shadowsocks verification failed: {}", error.code.name()),
            ),
            Err(_) => (
                ProxyHandshake::Timeout,
                format!(
                    "Shadowsocks verification to {} timed out",
                    target.authority()
                ),
            ),
        };
        ProxyProbe {
            protocol: ProxyProtocol::Shadowsocks,
            endpoint: self.endpoint.clone(),
            target: target.clone(),
            handshake,
            tcp_reachable: reached_server,
            tcp_connect_supported: handshake == ProxyHandshake::Available,
            udp_supported: None,
            latency_ms: Some(started.elapsed().as_millis() as u64),
            detail,
            observed_at_ms: now_ms(),
        }
    }
}

/// An ingress outbound backed by a native Shadowsocks client.
pub struct ShadowsocksOutbound {
    id: OutboundId,
    client: ShadowsocksClient,
}

impl ShadowsocksOutbound {
    pub fn new(
        id: OutboundId,
        endpoint: &ProxyEndpoint,
        method: &str,
        password: &str,
        timeout: Duration,
    ) -> Result<Self, MeshError> {
        Ok(Self {
            id,
            client: ShadowsocksClient::new(endpoint, method, password, timeout)?,
        })
    }
}

#[async_trait]
impl InboundOutbound for ShadowsocksOutbound {
    fn outbound_id(&self) -> &OutboundId {
        &self.id
    }

    fn udp_supported(&self) -> bool {
        true
    }

    async fn udp_associate(&self) -> Result<Arc<dyn OutboundUdp>, MeshError> {
        Ok(Arc::new(self.client.udp_client().await?))
    }

    async fn connect(&self, target: &ProxyTarget) -> Result<ProxyStream, MeshError> {
        self.client.connect_stream(target).await
    }
}

/// Native Shadowsocks UDP client. It is used by DNS and datagram diagnostics;
/// the current loopback ingress still carries TCP only and reports UDP as not
/// relayed by the ingress.
pub struct ShadowsocksUdpClient {
    socket: ProxySocket<shadowsocks::net::UdpSocket>,
}

impl ShadowsocksUdpClient {
    pub async fn connect(
        endpoint: &ProxyEndpoint,
        method: &str,
        password: &str,
        timeout: Duration,
    ) -> Result<Self, MeshError> {
        let client = ShadowsocksClient::new(endpoint, method, password, timeout)?;
        client.udp_client().await
    }

    pub async fn send_to(&self, target: &ProxyTarget, payload: &[u8]) -> Result<usize, MeshError> {
        self.socket
            .send(&address_for(target), payload)
            .await
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("Shadowsocks UDP send failed: {error}"),
                )
            })
    }

    pub async fn recv_from(&self, buffer: &mut [u8]) -> Result<(usize, ProxyTarget), MeshError> {
        let (read, address, _) = self.socket.recv(buffer).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("Shadowsocks UDP receive failed: {error}"),
            )
        })?;
        Ok((read, target_from_address(address)?))
    }
}

#[async_trait]
impl OutboundUdp for ShadowsocksUdpClient {
    async fn send_to(&self, target: &ProxyTarget, payload: &[u8]) -> Result<usize, MeshError> {
        ShadowsocksUdpClient::send_to(self, target, payload).await
    }

    async fn recv_from(&self, buffer: &mut [u8]) -> Result<(usize, ProxyTarget), MeshError> {
        ShadowsocksUdpClient::recv_from(self, buffer).await
    }
}

fn server_addr(endpoint: &ProxyEndpoint) -> Result<ServerAddr, MeshError> {
    ProxyTarget::new(endpoint.host.as_str(), endpoint.port)?;
    let host = endpoint
        .host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(endpoint.host.as_str());
    if let Ok(address) = host.parse::<IpAddr>() {
        Ok(ServerAddr::SocketAddr(SocketAddr::new(
            address,
            endpoint.port,
        )))
    } else {
        Ok(ServerAddr::DomainName(host.to_owned(), endpoint.port))
    }
}

fn address_for(target: &ProxyTarget) -> Address {
    let host = target
        .host
        .strip_prefix('[')
        .and_then(|value| value.strip_suffix(']'))
        .unwrap_or(target.host.as_str());
    match host.parse::<IpAddr>() {
        Ok(address) => Address::SocketAddress(SocketAddr::new(address, target.port)),
        Err(_) => Address::DomainNameAddress(host.to_owned(), target.port),
    }
}

fn target_from_address(address: Address) -> Result<ProxyTarget, MeshError> {
    match address {
        Address::SocketAddress(address) => {
            ProxyTarget::new(address.ip().to_string(), address.port())
        }
        Address::DomainNameAddress(host, port) => ProxyTarget::new(host, port),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

impl std::fmt::Debug for ShadowsocksClient {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ShadowsocksClient")
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::io::ErrorKind;

    use sha2::{Digest, Sha256};
    use tokio::net::{TcpListener, TcpStream, UdpSocket};
    use tokio_util::sync::CancellationToken;

    use shadowsocks::relay::tcprelay::proxy_listener::ProxyListener;

    pub(crate) const METHOD: &str = "aes-256-gcm";
    pub(crate) const PASSWORD: &str = "meshvia-test-password";

    pub(crate) async fn spawn_tcp_echo() -> SocketAddr {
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

    /// A controlled Shadowsocks TCP server implemented with the same protocol
    /// crate but as a server. It forwards the requested target to a plain TCP
    /// socket, so tests exercise real encryption and target framing.
    pub(crate) async fn spawn_shadowsocks_tcp_server(
        method: &str,
        password: &str,
    ) -> (SocketAddr, CancellationToken) {
        let cipher = CipherKind::from_str(method).unwrap();
        let config = ServerConfig::new(
            ServerAddr::SocketAddr("127.0.0.1:0".parse().unwrap()),
            password,
            cipher,
        )
        .unwrap();
        let listener = ProxyListener::bind(Context::new_shared(ServerType::Server), &config)
            .await
            .unwrap();
        let address = listener.local_addr().unwrap();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = token.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break };
                        let connection_cancel = token.clone();
                        tokio::spawn(async move {
                            let Ok(target) = stream.handshake().await else { return };
                            let Ok(target) = resolve_address(&target).await else { return };
                            let Ok(mut upstream) = TcpStream::connect(target).await else { return };
                            tokio::select! {
                                _ = connection_cancel.cancelled() => {}
                                _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream) => {}
                            }
                        });
                    }
                }
            }
        });
        (address, cancel)
    }

    pub(crate) async fn spawn_udp_echo() -> SocketAddr {
        let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let address = socket.local_addr().unwrap();
        tokio::spawn(async move {
            let mut buffer = vec![0u8; 65535];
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

    pub(crate) async fn spawn_shadowsocks_udp_server(
        method: &str,
        password: &str,
    ) -> (SocketAddr, CancellationToken) {
        let cipher = CipherKind::from_str(method).unwrap();
        let reserved = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
        let address = reserved.local_addr().unwrap();
        drop(reserved);
        let config = ServerConfig::new(ServerAddr::SocketAddr(address), password, cipher).unwrap();
        let socket = ProxySocket::bind(Context::new_shared(ServerType::Server), &config)
            .await
            .unwrap();
        let address = socket.local_addr().unwrap();
        let cancel = CancellationToken::new();
        let token = cancel.clone();
        tokio::spawn(async move {
            let mut buffer = vec![0u8; 65535];
            loop {
                tokio::select! {
                    _ = token.cancelled() => break,
                    received = socket.recv_from(&mut buffer) => {
                        let Ok((read, peer, address, _)) = received else { break };
                        let Ok(target) = resolve_address(&address).await else { continue };
                        let remote = match UdpSocket::bind("127.0.0.1:0").await {
                            Ok(socket) => socket,
                            Err(_) => continue,
                        };
                        if remote.connect(target).await.is_err() {
                            continue;
                        }
                        if remote.send(&buffer[..read]).await.is_err() {
                            continue;
                        }
                        let mut response = vec![0u8; 65535];
                        let Ok(Ok(read)) = tokio::time::timeout(
                            Duration::from_secs(2),
                            remote.recv(&mut response),
                        ).await else { continue };
                        let _ = socket.send_to(peer, &address, &response[..read]).await;
                    }
                }
            }
        });
        (address, cancel)
    }

    /// One Shadowsocks server that speaks TCP and UDP on the same endpoint,
    /// matching how a real Shadowsocks/Outline server is deployed. The runtime
    /// probe uses TCP and the ingress UDP association uses UDP through the same
    /// server address.
    pub(crate) async fn spawn_shadowsocks_dual_server(
        method: &str,
        password: &str,
    ) -> (SocketAddr, CancellationToken) {
        let cipher = CipherKind::from_str(method).unwrap();
        // Bind and keep the UDP socket first, then bind TCP on the same
        // numeric port. The previous order reserved a TCP port, dropped the
        // listener, and rebound both protocols, leaving a window where a
        // parallel test could steal the port and turn the UDP expectation into
        // an unrelated bind failure. Holding one socket across the second bind
        // removes that window; a TCP collision retries with a new pair.
        let (udp_socket, listener, address) = {
            let mut attempt = 0;
            loop {
                attempt += 1;
                let udp_config = ServerConfig::new(
                    ServerAddr::SocketAddr("127.0.0.1:0".parse().unwrap()),
                    password,
                    cipher,
                )
                .unwrap();
                let udp_socket =
                    ProxySocket::bind(Context::new_shared(ServerType::Server), &udp_config)
                        .await
                        .unwrap();
                let address = udp_socket.local_addr().unwrap();
                let tcp_config =
                    ServerConfig::new(ServerAddr::SocketAddr(address), password, cipher).unwrap();
                match ProxyListener::bind(Context::new_shared(ServerType::Server), &tcp_config)
                    .await
                {
                    Ok(listener) => break (udp_socket, listener, address),
                    Err(_) if attempt < 64 => {
                        drop(udp_socket);
                    }
                    Err(error) => {
                        panic!("could not bind the Shadowsocks TCP+UDP test server: {error}")
                    }
                }
            }
        };
        let cancel = CancellationToken::new();
        let tcp_cancel = cancel.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tcp_cancel.cancelled() => break,
                    accepted = listener.accept() => {
                        let Ok((mut stream, _)) = accepted else { break };
                        let connection_cancel = tcp_cancel.clone();
                        tokio::spawn(async move {
                            let Ok(target) = stream.handshake().await else { return };
                            let Ok(target) = resolve_address(&target).await else { return };
                            let Ok(mut upstream) = TcpStream::connect(target).await else { return };
                            tokio::select! {
                                _ = connection_cancel.cancelled() => {}
                                _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream) => {}
                            }
                        });
                    }
                }
            }
        });
        let udp_cancel = cancel.clone();
        tokio::spawn(async move {
            let mut buffer = vec![0u8; 65535];
            loop {
                tokio::select! {
                    _ = udp_cancel.cancelled() => break,
                    received = udp_socket.recv_from(&mut buffer) => {
                        let Ok((read, peer, address, _)) = received else { break };
                        let Ok(target) = resolve_address(&address).await else { continue };
                        let remote = match UdpSocket::bind("127.0.0.1:0").await {
                            Ok(socket) => socket,
                            Err(_) => continue,
                        };
                        if remote.connect(target).await.is_err() {
                            continue;
                        }
                        if remote.send(&buffer[..read]).await.is_err() {
                            continue;
                        }
                        let mut response = vec![0u8; 65535];
                        let Ok(Ok(read)) = tokio::time::timeout(
                            Duration::from_secs(2),
                            remote.recv(&mut response),
                        ).await else { continue };
                        let _ = udp_socket.send_to(peer, &address, &response[..read]).await;
                    }
                }
            }
        });
        (address, cancel)
    }

    async fn resolve_address(address: &Address) -> std::io::Result<SocketAddr> {
        match address {
            Address::SocketAddress(address) => Ok(*address),
            Address::DomainNameAddress(host, port) => {
                tokio::net::lookup_host((host.as_str(), *port))
                    .await?
                    .next()
                    .ok_or_else(|| std::io::Error::new(ErrorKind::NotFound, "no resolved address"))
            }
        }
    }

    pub(crate) fn endpoint(address: SocketAddr) -> ProxyEndpoint {
        ProxyEndpoint {
            host: address.ip().to_string(),
            port: address.port(),
        }
    }

    #[tokio::test]
    async fn probe_requires_a_real_response_through_the_tunnel() {
        let echo = spawn_tcp_echo().await;
        let (server, cancel) = spawn_shadowsocks_tcp_server(METHOD, PASSWORD).await;
        let client =
            ShadowsocksClient::new(&endpoint(server), METHOD, PASSWORD, Duration::from_secs(2))
                .unwrap();
        let target = ProxyTarget::new(echo.ip().to_string(), echo.port()).unwrap();
        let probe = client.probe(&target, Duration::from_secs(2)).await;
        assert_eq!(probe.handshake, ProxyHandshake::Available);
        assert!(probe.tcp_reachable);
        assert!(probe.tcp_connect_supported);
        assert!(probe.detail.contains("real HTTP response"));
        cancel.cancel();
    }

    #[tokio::test]
    async fn extra_and_2022_aead_ciphers_really_round_trip() {
        use base64::Engine as _;
        let key128 = base64::engine::general_purpose::STANDARD.encode([7u8; 16]);
        let key256 = base64::engine::general_purpose::STANDARD.encode([9u8; 32]);
        for (method, password) in [
            ("xchacha20-ietf-poly1305", PASSWORD.to_owned()),
            ("2022-blake3-aes-128-gcm", key128),
            ("2022-blake3-aes-256-gcm", key256.clone()),
            ("2022-blake3-chacha20-poly1305", key256.clone()),
        ] {
            let echo = spawn_tcp_echo().await;
            let (server, cancel) = spawn_shadowsocks_tcp_server(method, &password).await;
            let client = ShadowsocksClient::new(
                &endpoint(server),
                method,
                &password,
                Duration::from_secs(2),
            )
            .unwrap();
            let target = ProxyTarget::new(echo.ip().to_string(), echo.port()).unwrap();
            let probe = client.probe(&target, Duration::from_secs(2)).await;
            assert_eq!(
                probe.handshake,
                ProxyHandshake::Available,
                "{method}: {}",
                probe.detail
            );
            assert!(probe.tcp_connect_supported, "{method}");
            cancel.cancel();
        }
    }

    #[tokio::test]
    async fn one_mib_round_trip_through_shadowsocks() {
        let echo = spawn_tcp_echo().await;
        let (server, cancel) = spawn_shadowsocks_tcp_server(METHOD, PASSWORD).await;
        let client =
            ShadowsocksClient::new(&endpoint(server), METHOD, PASSWORD, Duration::from_secs(5))
                .unwrap();
        let target = ProxyTarget::new(echo.ip().to_string(), echo.port()).unwrap();
        let stream = client.connect_stream(&target).await.unwrap();
        let payload: Vec<u8> = (0..1024 * 1024).map(|index| (index % 251) as u8).collect();
        let expected = Sha256::digest(&payload);
        let (mut reader, mut writer) = tokio::io::split(stream);
        let write = tokio::spawn(async move {
            // `ProxyClientStream` asserts that one poll_write consumes the
            // whole caller buffer. Feed it bounded chunks so a large transfer
            // stays within the stream's contract instead of relying on a
            // single 1 MiB socket write.
            for chunk in payload.chunks(8 * 1024) {
                writer.write_all(chunk).await.unwrap();
            }
            let _ = writer.shutdown().await;
        });
        let mut received = vec![0u8; 1024 * 1024];
        reader.read_exact(&mut received).await.unwrap();
        write.await.unwrap();
        assert_eq!(Sha256::digest(&received), expected);
        cancel.cancel();
    }

    #[tokio::test]
    async fn wrong_password_is_rejected_not_reported_available() {
        let echo = spawn_tcp_echo().await;
        let (server, cancel) = spawn_shadowsocks_tcp_server(METHOD, PASSWORD).await;
        let client = ShadowsocksClient::new(
            &endpoint(server),
            METHOD,
            "different-password",
            Duration::from_secs(2),
        )
        .unwrap();
        let target = ProxyTarget::new(echo.ip().to_string(), echo.port()).unwrap();
        let probe = client.probe(&target, Duration::from_secs(2)).await;
        assert_ne!(probe.handshake, ProxyHandshake::Available);
        assert!(!probe.tcp_connect_supported);
        cancel.cancel();
    }

    #[tokio::test]
    async fn udp_round_trip_uses_native_shadowsocks() {
        let echo = spawn_udp_echo().await;
        let (server, cancel) = spawn_shadowsocks_udp_server(METHOD, PASSWORD).await;
        let client = ShadowsocksUdpClient::connect(
            &endpoint(server),
            METHOD,
            PASSWORD,
            Duration::from_secs(2),
        )
        .await
        .unwrap();

        let target = ProxyTarget::new(echo.ip().to_string(), echo.port()).unwrap();
        client.send_to(&target, b"meshvia-udp").await.unwrap();
        // The AEAD UDP packet includes a salt, address and tag around the
        // payload; a small buffer would truncate the datagram before decrypt.
        let mut buffer = [0u8; 65536];
        let (read, source) =
            tokio::time::timeout(Duration::from_secs(2), client.recv_from(&mut buffer))
                .await
                .unwrap()
                .unwrap();
        assert_eq!(&buffer[..read], b"meshvia-udp");
        assert_eq!(source.port, echo.port());
        cancel.cancel();
    }

    #[test]
    fn unsupported_cipher_is_reported_without_using_it() {
        let error = ShadowsocksClient::new(
            &ProxyEndpoint {
                host: "127.0.0.1".to_owned(),
                port: 8388,
            },
            "aes-256-cfb",
            "password",
            Duration::from_secs(1),
        )
        .expect_err("stream cipher must be rejected");
        assert_eq!(error.code, ErrorCode::PlatformUnsupported);
        assert!(!format!("{error:?}").contains("password"));
    }
}
