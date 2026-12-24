//! Integration tests for the native TUN packet data plane.
//!
//! The tests use a virtual packet-flow adapter (two in-memory smoltcp stacks
//! exchanging real IPv4/IPv6 packets) and real local TCP/UDP services and
//! HTTP CONNECT proxies. Every packet traverses the production
//! `TunDataPlane::run` loop, smoltcp TCP/UDP state machines, the gateway
//! selection/policy router, real outbound connectors and the connection
//! tracker. Nothing here is a macOS system-extension acceptance claim.

use std::collections::{HashMap, VecDeque};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use meshvia_gateway::dns_ingress::{AmbiguousDomainPolicy, GatewayDnsConfig};
use meshvia_gateway::dns_wire::{build_question_response, parse_query};
use meshvia_gateway::domain::FakeIpPool;
use meshvia_gateway::inbound::{DnsRecordResult, HostResolver};
use meshvia_gateway::policy::{GatewayMode, GatewayRuleConfig, GatewayRuleKind, RuleTarget};
use meshvia_gateway::runtime::{
    GatewayConfig, GatewayOptions, GatewayOutboundConfig, GatewayOutboundKind, GatewayRuntime,
    GatewayState, SecretResolver,
};
use meshvia_gateway::snapshot::ProxyEndpoint;
use meshvia_gateway::tun::{
    split_framed_packet_stream, FramedPacketReader, PacketReader, PacketWriter, TunConfig,
    TunDataPlane, TunStats,
};
use meshvia_types::{ErrorCode, MeshError};
use smoltcp::iface::{Config as SmolConfig, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{ChecksumCapabilities, Device, DeviceCapabilities, Medium, RxToken, TxToken};
use smoltcp::socket::{tcp, udp, udp::UdpMetadata};
use smoltcp::time::Instant as SmolInstant;
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr, IpEndpoint, Ipv4Address, Ipv6Address};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream, UdpSocket};
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

const PEER_V4: Ipv4Addr = Ipv4Addr::new(10, 255, 0, 2);
const PEER_V6: Ipv6Addr = Ipv6Addr::new(0x2001, 0xdb8, 0xffff, 0, 0, 0, 0, 2);

// ── virtual packet flow adapter and test client stack ───────────

struct TestPeerDevice {
    rx: VecDeque<Vec<u8>>,
    tx: VecDeque<Vec<u8>>,
    mtu: usize,
}

struct TestRxToken(Vec<u8>);

impl RxToken for TestRxToken {
    fn consume<R, F>(self, f: F) -> R
    where
        F: FnOnce(&[u8]) -> R,
    {
        f(&self.0)
    }
}

struct TestTxToken<'a>(&'a mut VecDeque<Vec<u8>>);

impl TxToken for TestTxToken<'_> {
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

impl Device for TestPeerDevice {
    type RxToken<'a> = TestRxToken;
    type TxToken<'a> = TestTxToken<'a>;

    fn receive(
        &mut self,
        _timestamp: SmolInstant,
    ) -> Option<(Self::RxToken<'_>, Self::TxToken<'_>)> {
        let packet = self.rx.pop_front()?;
        Some((TestRxToken(packet), TestTxToken(&mut self.tx)))
    }

    fn transmit(&mut self, _timestamp: SmolInstant) -> Option<Self::TxToken<'_>> {
        if self.tx.len() >= 4096 {
            return None;
        }
        Some(TestTxToken(&mut self.tx))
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
    device: TestPeerDevice,
    sockets: SocketSet<'static>,
    next_port: u16,
}

impl PeerStack {
    fn new() -> Self {
        let mut device = TestPeerDevice {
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

    fn udp_bind(&mut self, port: Option<u16>, buffer_bytes: usize) -> (SocketHandle, u16) {
        let port = port.unwrap_or_else(|| self.alloc_port());
        let metadata_entries = 128;
        let rx_buffer = udp::PacketBuffer::new(
            (0..metadata_entries)
                .map(|_| udp::PacketMetadata::EMPTY)
                .collect::<Vec<_>>(),
            vec![0u8; buffer_bytes],
        );
        let tx_buffer = udp::PacketBuffer::new(
            (0..metadata_entries)
                .map(|_| udp::PacketMetadata::EMPTY)
                .collect::<Vec<_>>(),
            vec![0u8; buffer_bytes],
        );
        let mut socket = udp::Socket::new(rx_buffer, tx_buffer);
        socket.bind(port).expect("peer UDP bind");
        (self.sockets.add(socket), port)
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

fn test_ip(address: IpAddr) -> IpAddress {
    match address {
        IpAddr::V4(v4) => IpAddress::Ipv4(test_v4(v4)),
        IpAddr::V6(v6) => IpAddress::Ipv6(test_v6(v6)),
    }
}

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

struct ChannelReader {
    rx: mpsc::Receiver<Vec<u8>>,
}

#[async_trait]
impl PacketReader for ChannelReader {
    async fn read_packet(&mut self) -> Result<Option<Vec<u8>>, MeshError> {
        Ok(self.rx.recv().await)
    }
}

struct ChannelWriter {
    tx: mpsc::Sender<Vec<u8>>,
}

#[async_trait]
impl PacketWriter for ChannelWriter {
    async fn write_packet(&mut self, packet: &[u8]) -> Result<(), MeshError> {
        self.tx.send(packet.to_vec()).await.map_err(|_| {
            MeshError::with_context(ErrorCode::ChannelClosed, "test packet wire closed")
        })
    }
}

struct TunHarness {
    plane: Arc<TunDataPlane>,
    shutdown: CancellationToken,
    task: tokio::task::JoinHandle<Result<TunStats, MeshError>>,
    to_plane: mpsc::Sender<Vec<u8>>,
    from_plane: mpsc::Receiver<Vec<u8>>,
}

impl TunHarness {
    async fn start(runtime: Arc<GatewayRuntime>, config: TunConfig) -> Self {
        let plane = TunDataPlane::new(runtime, config);
        let (to_plane, to_plane_rx) = mpsc::channel(8192);
        let (from_plane_tx, from_plane) = mpsc::channel(8192);
        let shutdown = CancellationToken::new();
        let run_plane = plane.clone();
        let run_shutdown = shutdown.clone();
        let task = tokio::spawn(async move {
            run_plane
                .run(
                    Box::new(ChannelReader { rx: to_plane_rx }),
                    Box::new(ChannelWriter { tx: from_plane_tx }),
                    run_shutdown,
                )
                .await
        });
        Self {
            plane,
            shutdown,
            task,
            to_plane,
            from_plane,
        }
    }

    fn stats(&self) -> TunStats {
        self.plane.stats()
    }

    async fn stop(self) -> Result<TunStats, MeshError> {
        self.shutdown.cancel();
        tokio::time::timeout(Duration::from_secs(5), self.task)
            .await
            .expect("TUN plane stops within bound")
            .expect("TUN plane task joins")
    }
}

async fn wire_step(peer: &mut PeerStack, harness: &mut TunHarness) {
    while let Ok(packet) = harness.from_plane.try_recv() {
        peer.push_incoming([packet]);
    }
    let outgoing = peer.poll();
    for packet in outgoing {
        match harness.to_plane.try_send(packet) {
            Ok(()) => {}
            Err(mpsc::error::TrySendError::Full(packet)) => {
                let _ = harness.to_plane.send(packet).await;
            }
            Err(mpsc::error::TrySendError::Closed(_)) => break,
        }
    }
}

async fn pump_until(
    peer: &mut PeerStack,
    harness: &mut TunHarness,
    timeout: Duration,
    mut condition: impl FnMut(&mut PeerStack, &TunDataPlane) -> bool,
) -> bool {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        wire_step(peer, harness).await;
        if condition(peer, &harness.plane) {
            return true;
        }
        if tokio::time::Instant::now() >= deadline {
            return false;
        }
        tokio::time::sleep(Duration::from_millis(1)).await;
    }
}

// ── runtime / server helpers ────────────────────────────────────

fn test_config() -> TunConfig {
    TunConfig {
        tcp_handshake_timeout: Duration::from_secs(2),
        tcp_connect_timeout: Duration::from_secs(3),
        tcp_idle_timeout: Duration::from_secs(5),
        tcp_closing_timeout: Duration::from_millis(250),
        udp_idle_timeout: Duration::from_secs(2),
        ..TunConfig::default()
    }
}

struct NoSecrets;

#[async_trait]
impl SecretResolver for NoSecrets {
    async fn resolve(&self, _reference: &str) -> Result<Zeroizing<String>, MeshError> {
        Err(MeshError::with_context(
            ErrorCode::SecretStoreFailed,
            "no secrets in TUN tests",
        ))
    }
}

#[derive(Default)]
struct TestResolver {
    records: Mutex<HashMap<String, DnsRecordResult>>,
    resolve_dns_calls: Mutex<Vec<String>>,
}

impl TestResolver {
    fn record(&self, host: &str, address: &str, ttl: u32) {
        let address: IpAddr = address.parse().unwrap();
        let addresses = vec![address];
        self.records.lock().unwrap().insert(
            host.to_owned(),
            DnsRecordResult {
                rcode: 0,
                addresses,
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
        self.resolve_dns_calls.lock().unwrap().push(host.to_owned());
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

fn direct_config() -> GatewayConfig {
    GatewayConfig {
        enabled: true,
        mode: GatewayMode::Rule,
        default_target: RuleTarget::Direct,
        ..GatewayConfig::default()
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

fn port_rule(id: &str, port: u16, target: RuleTarget) -> GatewayRuleConfig {
    GatewayRuleConfig {
        id: id.to_owned(),
        kind: GatewayRuleKind::Port,
        value: port.to_string(),
        target,
        no_resolve: false,
    }
}

fn domain_rule(id: &str, suffix: &str, target: RuleTarget) -> GatewayRuleConfig {
    GatewayRuleConfig {
        id: id.to_owned(),
        kind: GatewayRuleKind::DomainSuffix,
        value: suffix.to_owned(),
        target,
        no_resolve: false,
    }
}

async fn start_runtime(config: GatewayConfig) -> Arc<GatewayRuntime> {
    let runtime = GatewayRuntime::new(Arc::new(NoSecrets), GatewayOptions::default());
    let status = runtime.apply(config).await.expect("gateway apply");
    assert_eq!(status.state, GatewayState::Running);
    runtime
}

struct TcpServer {
    addr: SocketAddr,
    accepted: Arc<AtomicUsize>,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for TcpServer {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

async fn spawn_echo_ipv4() -> TcpServer {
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
                        loop {
                            match stream.read(&mut buffer).await {
                                Ok(0) | Err(_) => break,
                                Ok(count) => {
                                    if stream.write_all(&buffer[..count]).await.is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    });
                }
            }
        }
    });
    TcpServer {
        addr,
        accepted,
        cancel,
        task,
    }
}

async fn spawn_echo_ipv6() -> TcpServer {
    let listener = TcpListener::bind("[::1]:0").await.unwrap();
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
                        loop {
                            match stream.read(&mut buffer).await {
                                Ok(0) | Err(_) => break,
                                Ok(count) => {
                                    if stream.write_all(&buffer[..count]).await.is_err() {
                                        break;
                                    }
                                }
                            }
                        }
                    });
                }
            }
        }
    });
    TcpServer {
        addr,
        accepted,
        cancel,
        task,
    }
}

async fn spawn_half_close_echo() -> TcpServer {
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
    TcpServer {
        addr,
        accepted,
        cancel,
        task,
    }
}

struct UdpServer {
    addr: SocketAddr,
    hits: Arc<AtomicUsize>,
    cancel: CancellationToken,
}

impl Drop for UdpServer {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn spawn_udp_echo(bind: &str) -> UdpServer {
    let socket = UdpSocket::bind(bind).await.unwrap();
    let addr = socket.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    tokio::spawn(async move {
        let mut buffer = vec![0u8; 65_507];
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                received = socket.recv_from(&mut buffer) => {
                    let Ok((count, source)) = received else { break };
                    counter.fetch_add(1, Ordering::SeqCst);
                    let _ = socket.send_to(&buffer[..count], source).await;
                }
            }
        }
    });
    UdpServer { addr, hits, cancel }
}

struct HttpProxy {
    addr: SocketAddr,
    authorities: Arc<Mutex<Vec<String>>>,
    cancel: CancellationToken,
}

impl Drop for HttpProxy {
    fn drop(&mut self) {
        self.cancel.cancel();
    }
}

async fn spawn_http_proxy(backend: SocketAddr) -> HttpProxy {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let authorities = Arc::new(Mutex::new(Vec::new()));
    let recorded = authorities.clone();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                incoming = listener.accept() => {
                    let Ok((mut stream, _)) = incoming else { break };
                    let recorded = recorded.clone();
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
                        if !first.starts_with("CONNECT ") {
                            let _ = stream
                                .write_all(b"HTTP/1.1 405 Method Not Allowed\r\n\r\n")
                                .await;
                            return;
                        }
                        let Some(authority) = first.split_whitespace().nth(1) else {
                            return;
                        };
                        recorded.lock().unwrap().push(authority.to_owned());
                        let Ok(mut upstream) = TcpStream::connect(backend).await else {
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
    HttpProxy {
        addr,
        authorities,
        cancel,
    }
}

// ── tests ───────────────────────────────────────────────────────

#[tokio::test]
async fn ipv4_tcp_direct_echo_roundtrip_and_cleanup() {
    let echo = spawn_echo_ipv4().await;
    let runtime = start_runtime(direct_config()).await;
    let mut harness = TunHarness::start(runtime.clone(), test_config()).await;
    let mut peer = PeerStack::new();
    let handle = peer.tcp_connect(echo.addr, 16 * 1024);

    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| { peer.tcp(handle).may_send() }
        )
        .await,
        "peer TCP should complete the handshake through the TUN data plane"
    );
    peer.tcp(handle).send_slice(b"hello tun").unwrap();

    let mut received = Vec::new();
    let ok = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(3),
        |peer, _| {
            let socket = peer.tcp(handle);
            let mut buffer = [0u8; 1024];
            while socket.can_recv() {
                let count = socket.recv_slice(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                received.extend_from_slice(&buffer[..count]);
            }
            received == b"hello tun"
        },
    )
    .await;
    assert!(ok, "echo payload should round-trip through the gateway");

    let stats = harness.stats();
    assert!(stats.packets_in > 0 && stats.packets_out > 0);
    assert_eq!(stats.tcp_connections_opened, 1);
    assert_eq!(stats.tcp_connections_active, 1);
    assert!(stats.tcp_bytes_uploaded >= 9);
    assert!(stats.tcp_bytes_downloaded >= 9);

    let snapshot = runtime.connections();
    let record = snapshot
        .connections
        .iter()
        .find(|record| record.protocol.as_str() == "tun_tcp")
        .expect("TCP flow is visible in the connection tracker");
    assert_eq!(record.ingress, "tun");
    assert_eq!(record.target_host, "127.0.0.1");
    assert_eq!(record.target_port, echo.addr.port());
    assert!(
        record.app_name.is_none(),
        "TUN must not invent app identity"
    );
    assert!(record.rule_id.is_some());

    peer.tcp(handle).close();
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |_, plane| { plane.stats().tcp_connections_active == 0 }
        )
        .await,
        "closing the TCP flow must release the active flow slot"
    );
    let stats = harness.stats();
    assert_eq!(stats.tcp_connections_active, 0);
    assert!(stats.tcp_connections_closed >= 1);
    let final_stats = harness.stop().await.expect("clean stop");
    assert_eq!(final_stats.tcp_connections_active, 0);
}

#[tokio::test]
async fn ipv4_udp_direct_echo_and_idle_cleanup() {
    let echo = spawn_udp_echo("127.0.0.1:0").await;
    let runtime = start_runtime(direct_config()).await;
    let mut config = test_config();
    config.udp_idle_timeout = Duration::from_millis(250);
    let mut harness = TunHarness::start(runtime.clone(), config).await;
    let mut peer = PeerStack::new();
    let (udp_handle, local_port) = peer.udp_bind(Some(46_000), 64 * 1024);
    peer.udp(udp_handle)
        .send_slice(
            b"ping-udp",
            UdpMetadata::from(IpEndpoint {
                addr: test_ip(echo.addr.ip()),
                port: echo.addr.port(),
            }),
        )
        .unwrap();

    let mut received: Vec<(SocketAddr, Vec<u8>)> = Vec::new();
    let ok = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(3),
        |peer, _| {
            let socket = peer.udp(udp_handle);
            let mut buffer = [0u8; 2048];
            while let Ok((count, meta)) = socket.recv_slice(&mut buffer) {
                received.push((
                    SocketAddr::new(ip_from_smol(meta.endpoint.addr), meta.endpoint.port),
                    buffer[..count].to_vec(),
                ));
            }
            received
                .iter()
                .any(|(source, payload)| *source == echo.addr && payload == b"ping-udp")
        },
    )
    .await;
    assert!(ok, "UDP echo should round-trip through the gateway");
    assert_eq!(echo.hits.load(Ordering::SeqCst), 1);

    let stats = harness.stats();
    assert!(stats.udp_datagrams_in >= 1);
    assert!(stats.udp_datagrams_out >= 1);
    assert_eq!(stats.udp_associations_opened, 1);
    assert!(stats.udp_ports_active >= 1);

    let snapshot = runtime.connections();
    let record = snapshot
        .connections
        .iter()
        .find(|record| record.protocol.as_str() == "tun_udp")
        .expect("UDP flow is visible in connection tracker");
    assert_eq!(record.ingress, "tun");
    assert_eq!(record.target_host, "127.0.0.1");
    assert_eq!(record.target_port, echo.addr.port());
    assert_eq!(record.source_port, local_port);

    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |_, plane| { plane.stats().udp_associations_active == 0 }
        )
        .await,
        "idle UDP association must be closed"
    );
    let stats = harness.stats();
    assert_eq!(stats.udp_associations_active, 0);
    assert!(stats.udp_associations_closed >= 1);
    harness.stop().await.unwrap();
}

#[tokio::test]
async fn ipv6_tcp_and_udp_direct_roundtrip() {
    let tcp_echo = spawn_echo_ipv6().await;
    let udp_echo = spawn_udp_echo("[::1]:0").await;
    let runtime = start_runtime(direct_config()).await;
    let mut harness = TunHarness::start(runtime.clone(), test_config()).await;
    let mut peer = PeerStack::new();

    let handle = peer.tcp_connect(tcp_echo.addr, 16 * 1024);
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| { peer.tcp(handle).may_send() }
        )
        .await,
        "IPv6 TCP handshake should succeed"
    );
    peer.tcp(handle).send_slice(b"v6-tcp").unwrap();
    let mut received = Vec::new();
    let tcp_ok = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(3),
        |peer, _| {
            let socket = peer.tcp(handle);
            let mut buffer = [0u8; 1024];
            while socket.can_recv() {
                let count = socket.recv_slice(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                received.extend_from_slice(&buffer[..count]);
            }
            received == b"v6-tcp"
        },
    )
    .await;
    assert!(tcp_ok, "IPv6 TCP data should round-trip");
    peer.tcp(handle).close();

    let (udp_handle, _) = peer.udp_bind(None, 64 * 1024);
    peer.udp(udp_handle)
        .send_slice(
            b"v6-udp",
            UdpMetadata::from(IpEndpoint {
                addr: test_ip(udp_echo.addr.ip()),
                port: udp_echo.addr.port(),
            }),
        )
        .unwrap();
    let mut udp_received: Vec<(SocketAddr, Vec<u8>)> = Vec::new();
    let udp_ok = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(3),
        |peer, _| {
            let socket = peer.udp(udp_handle);
            let mut buffer = [0u8; 2048];
            while let Ok((count, meta)) = socket.recv_slice(&mut buffer) {
                udp_received.push((
                    SocketAddr::new(ip_from_smol(meta.endpoint.addr), meta.endpoint.port),
                    buffer[..count].to_vec(),
                ));
            }
            udp_received
                .iter()
                .any(|(source, payload)| *source == udp_echo.addr && payload == b"v6-udp")
        },
    )
    .await;
    assert!(udp_ok, "IPv6 UDP round-trip failed");
    assert_eq!(udp_echo.hits.load(Ordering::SeqCst), 1);

    let snapshot = runtime.connections();
    assert!(snapshot
        .connections
        .iter()
        .any(|record| record.protocol.as_str() == "tun_tcp" && record.target_host == "::1"));
    assert!(snapshot
        .connections
        .iter()
        .any(|record| record.protocol.as_str() == "tun_udp" && record.target_host == "::1"));
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |_, plane| { plane.stats().tcp_connections_active == 0 }
        )
        .await
    );
    harness.stop().await.unwrap();
}

#[tokio::test]
async fn tcp_half_close_propagates_both_directions() {
    let echo = spawn_half_close_echo().await;
    let runtime = start_runtime(direct_config()).await;
    let mut harness = TunHarness::start(runtime.clone(), test_config()).await;
    let mut peer = PeerStack::new();
    let handle = peer.tcp_connect(echo.addr, 16 * 1024);

    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| { peer.tcp(handle).may_send() }
        )
        .await
    );
    peer.tcp(handle).send_slice(b"half-close").unwrap();
    peer.tcp(handle).close();

    let mut received = Vec::new();
    let ok = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(4),
        |peer, _| {
            let socket = peer.tcp(handle);
            let mut buffer = [0u8; 1024];
            while socket.can_recv() {
                let count = socket.recv_slice(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                received.extend_from_slice(&buffer[..count]);
            }
            let state = socket.state();
            received == b"half-close" && matches!(state, tcp::State::Closed | tcp::State::TimeWait)
        },
    )
    .await;
    assert!(
        ok,
        "half-close echo should deliver the reply before the connection ends"
    );
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |_, plane| { plane.stats().tcp_connections_active == 0 }
        )
        .await
    );
    harness.stop().await.unwrap();
}

#[tokio::test]
async fn tcp_rule_routes_through_fixed_http_proxy_outbound() {
    let echo = spawn_echo_ipv4().await;
    let proxy = spawn_http_proxy(echo.addr).await;
    let outbound = http_outbound("测试代理", proxy.addr);
    let outbound_id = outbound.id.clone();
    let mut config = direct_config();
    config.outbounds = vec![outbound];
    config.rules = vec![port_rule(
        "echo_to_proxy",
        echo.addr.port(),
        RuleTarget::Outbound {
            id: outbound_id.clone(),
        },
    )];
    let runtime = start_runtime(config).await;
    let mut harness = TunHarness::start(runtime.clone(), test_config()).await;
    let mut peer = PeerStack::new();
    let handle = peer.tcp_connect(echo.addr, 16 * 1024);

    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| { peer.tcp(handle).may_send() }
        )
        .await
    );
    peer.tcp(handle).send_slice(b"proxied").unwrap();
    let mut received = Vec::new();
    let ok = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(3),
        |peer, _| {
            let socket = peer.tcp(handle);
            let mut buffer = [0u8; 1024];
            while socket.can_recv() {
                let count = socket.recv_slice(&mut buffer).unwrap();
                if count == 0 {
                    break;
                }
                received.extend_from_slice(&buffer[..count]);
            }
            received == b"proxied"
        },
    )
    .await;
    assert!(ok, "proxied echo should round-trip");
    let authorities = proxy.authorities.lock().unwrap().clone();
    assert_eq!(authorities, vec![echo.addr.to_string()]);

    let snapshot = runtime.connections();
    let record = snapshot
        .connections
        .iter()
        .find(|record| record.protocol.as_str() == "tun_tcp")
        .expect("connection record");
    assert_eq!(record.rule_id.as_deref(), Some("echo_to_proxy"));
    assert_eq!(record.outbound_label.as_deref(), Some("测试代理"));
    assert_eq!(record.outbound_kind.as_deref(), Some("http_connect"));
    assert_eq!(record.ingress, "tun");
    peer.tcp(handle).close();
    let _ = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(3),
        |_, plane| plane.stats().tcp_connections_active == 0,
    )
    .await;
    harness.stop().await.unwrap();
}

#[tokio::test]
async fn reject_rule_resets_without_reaching_target_or_fallback() {
    let echo = spawn_echo_ipv4().await;
    let mut config = direct_config();
    config.rules = vec![port_rule(
        "reject_echo",
        echo.addr.port(),
        RuleTarget::Reject,
    )];
    let runtime = start_runtime(config).await;
    let mut harness = TunHarness::start(runtime.clone(), test_config()).await;
    let mut peer = PeerStack::new();
    let handle = peer.tcp_connect(echo.addr, 16 * 1024);

    let ok = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(3),
        |peer, _| matches!(peer.tcp(handle).state(), tcp::State::Closed),
    )
    .await;
    assert!(ok, "REJECT must reset the client TCP flow");
    assert_eq!(echo.accepted.load(Ordering::SeqCst), 0);
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |_, plane| { plane.stats().tcp_connections_active == 0 }
        )
        .await
    );
    assert_eq!(harness.stats().tcp_connections_rejected, 1);
    let snapshot = runtime.connections();
    let record = snapshot
        .connections
        .iter()
        .find(|record| record.protocol.as_str() == "tun_tcp")
        .expect("rejected connection is recorded");
    assert_eq!(record.ingress, "tun");
    assert_eq!(
        record.status,
        meshvia_gateway::connections::ConnectionStatus::Rejected
    );
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |_, plane| { plane.stats().tcp_connections_active == 0 }
        )
        .await
    );
    harness.stop().await.unwrap();
}

#[tokio::test]
async fn offline_outbound_fails_closed_without_direct_fallback() {
    let echo = spawn_echo_ipv4().await;
    let closed_listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = closed_listener.local_addr().unwrap();
    drop(closed_listener);
    let offline = http_outbound("离线节点", closed_addr);
    let outbound_id = offline.id.clone();
    let mut config = direct_config();
    config.outbounds = vec![offline];
    config.rules = vec![port_rule(
        "echo_to_offline",
        echo.addr.port(),
        RuleTarget::Outbound { id: outbound_id },
    )];
    let runtime = start_runtime(config).await;
    let mut harness = TunHarness::start(runtime.clone(), test_config()).await;
    let mut peer = PeerStack::new();
    let handle = peer.tcp_connect(echo.addr, 16 * 1024);

    let ok = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(4),
        |peer, _| matches!(peer.tcp(handle).state(), tcp::State::Closed),
    )
    .await;
    assert!(ok, "offline outbound must terminate the TCP flow");
    assert_eq!(
        echo.accepted.load(Ordering::SeqCst),
        0,
        "failed outbound must never fall back to a direct connection"
    );
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |_, plane| { plane.stats().tcp_connections_active == 0 }
        )
        .await
    );
    let stats = harness.stats();
    assert!(stats.tcp_connections_failed >= 1);
    let snapshot = runtime.connections();
    let record = snapshot
        .connections
        .iter()
        .find(|record| record.protocol.as_str() == "tun_tcp")
        .expect("failed connection is recorded");
    assert_eq!(record.ingress, "tun");
    assert!(record.failure.is_some());
    assert_eq!(record.outbound_label.as_deref(), Some("离线节点"));
    let _ = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(3),
        |_, plane| plane.stats().tcp_connections_active == 0,
    )
    .await;
    harness.stop().await.unwrap();
}

#[tokio::test]
async fn udp_over_tcp_only_outbound_is_refused_without_fallback() {
    let echo = spawn_udp_echo("127.0.0.1:0").await;
    let tcp_backend = spawn_echo_ipv4().await;
    let proxy = spawn_http_proxy(tcp_backend.addr).await;
    let outbound = http_outbound("仅TCP代理", proxy.addr);
    let outbound_id = outbound.id.clone();
    let mut config = direct_config();
    config.outbounds = vec![outbound];
    config.rules = vec![port_rule(
        "udp_to_tcp_only",
        echo.addr.port(),
        RuleTarget::Outbound { id: outbound_id },
    )];
    let runtime = start_runtime(config).await;
    let mut harness = TunHarness::start(runtime.clone(), test_config()).await;
    let mut peer = PeerStack::new();
    let (udp_handle, _) = peer.udp_bind(None, 64 * 1024);
    peer.udp(udp_handle)
        .send_slice(
            b"blocked-udp",
            UdpMetadata::from(IpEndpoint {
                addr: test_ip(echo.addr.ip()),
                port: echo.addr.port(),
            }),
        )
        .unwrap();

    let mut received = Vec::new();
    let ok = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_millis(600),
        |peer, _| {
            let socket = peer.udp(udp_handle);
            let mut buffer = [0u8; 256];
            while let Ok((count, _)) = socket.recv_slice(&mut buffer) {
                received.push(buffer[..count].to_vec());
            }
            false
        },
    )
    .await;
    assert!(!ok);
    assert!(received.is_empty(), "no datagram may be delivered");
    assert_eq!(echo.hits.load(Ordering::SeqCst), 0);
    assert_eq!(harness.stats().udp_datagrams_out, 0);
    let snapshot = runtime.connections();
    let record = snapshot
        .connections
        .iter()
        .find(|record| record.protocol.as_str() == "tun_udp")
        .expect("UDP rejection is recorded");
    assert_eq!(record.ingress, "tun");
    assert!(record.failure.is_some());
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(2),
            |_, plane| { plane.stats().udp_associations_active == 0 }
        )
        .await
    );
    harness.stop().await.unwrap();
}

fn ip_from_smol(address: IpAddress) -> IpAddr {
    match address {
        IpAddress::Ipv4(v4) => {
            let octets = v4.octets();
            IpAddr::V4(Ipv4Addr::new(octets[0], octets[1], octets[2], octets[3]))
        }
        IpAddress::Ipv6(v6) => IpAddr::V6(Ipv6Addr::from(v6.octets())),
    }
}

#[tokio::test]
async fn concurrent_tcp_flows_transfer_independently() {
    let echo = spawn_echo_ipv4().await;
    let runtime = start_runtime(direct_config()).await;
    let mut harness = TunHarness::start(runtime, test_config()).await;
    let mut peer = PeerStack::new();
    let mut handles = Vec::new();
    let mut payloads = Vec::new();
    for index in 0..8usize {
        let payload = format!("flow-{index}-{}", "x".repeat(64 + index * 32)).into_bytes();
        handles.push(peer.tcp_connect(echo.addr, 32 * 1024));
        payloads.push(payload);
    }
    let mut sent = vec![0usize; handles.len()];
    let mut received: Vec<Vec<u8>> = vec![Vec::new(); handles.len()];
    let ok = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(8),
        |peer, _| {
            let mut complete = true;
            for (index, handle) in handles.iter().enumerate() {
                let socket = peer.tcp(*handle);
                if socket.may_send() && sent[index] < payloads[index].len() {
                    if let Ok(count) = socket.send_slice(&payloads[index][sent[index]..]) {
                        sent[index] += count;
                    }
                }
                if socket.can_recv() {
                    let mut buffer = [0u8; 4096];
                    while socket.can_recv() {
                        let Ok(count) = socket.recv_slice(&mut buffer) else {
                            break;
                        };
                        if count == 0 {
                            break;
                        }
                        received[index].extend_from_slice(&buffer[..count]);
                    }
                }
                if received[index] != payloads[index] {
                    complete = false;
                }
            }
            complete
        },
    )
    .await;
    assert!(ok, "all concurrent flows must complete");
    assert_eq!(echo.accepted.load(Ordering::SeqCst), 8);
    for (index, payload) in payloads.iter().enumerate() {
        assert_eq!(&received[index], payload);
    }
    let stats = harness.stats();
    assert!(stats.tcp_connections_opened >= 8);
    assert_eq!(stats.tcp_connections_active, 8);
    for handle in &handles {
        peer.tcp(*handle).close();
    }
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(4),
            |_, plane| { plane.stats().tcp_connections_active == 0 }
        )
        .await
    );
    harness.stop().await.unwrap();
}

#[tokio::test]
async fn large_tcp_transfer_roundtrip_under_backpressure() {
    let echo = spawn_echo_ipv4().await;
    let runtime = start_runtime(direct_config()).await;
    let mut harness = TunHarness::start(runtime, test_config()).await;
    let mut peer = PeerStack::new();
    let handle = peer.tcp_connect(echo.addr, 64 * 1024);
    let payload: Vec<u8> = (0..256 * 1024).map(|index| (index % 251) as u8).collect();
    let mut sent = 0usize;
    let mut received = Vec::new();
    let ok = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(15),
        |peer, _| {
            let socket = peer.tcp(handle);
            if socket.may_send() && sent < payload.len() {
                if let Ok(count) = socket.send_slice(&payload[sent..]) {
                    sent += count;
                }
            }
            if socket.can_recv() {
                let mut buffer = [0u8; 16 * 1024];
                while socket.can_recv() {
                    let Ok(count) = socket.recv_slice(&mut buffer) else {
                        break;
                    };
                    if count == 0 {
                        break;
                    }
                    received.extend_from_slice(&buffer[..count]);
                }
            }
            received.len() >= payload.len()
        },
    )
    .await;
    assert!(ok, "large TCP transfer should complete");
    assert_eq!(received, payload);
    let stats = harness.stats();
    assert!(stats.tcp_bytes_uploaded >= payload.len() as u64);
    assert!(stats.tcp_bytes_downloaded >= payload.len() as u64);
    peer.tcp(handle).close();
    let _ = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(4),
        |_, plane| plane.stats().tcp_connections_active == 0,
    )
    .await;
    harness.stop().await.unwrap();
}

#[tokio::test]
async fn slow_client_backpressure_is_bounded_and_lossless() {
    let bulk: Vec<u8> = (0..512 * 1024).map(|index| (index % 239) as u8).collect();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let done = Arc::new(AtomicBool::new(false));
    let done_task = done.clone();
    let bulk_task = bulk.clone();
    let server_task = tokio::spawn(async move {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        if stream.write_all(&bulk_task).await.is_ok() {
            done_task.store(true, Ordering::SeqCst);
        }
        let _ = stream.shutdown().await;
    });

    let runtime = start_runtime(direct_config()).await;
    let mut harness = TunHarness::start(runtime, test_config()).await;
    let mut peer = PeerStack::new();
    let handle = peer.tcp_connect(addr, 16 * 1024);
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| { peer.tcp(handle).may_send() }
        )
        .await
    );

    // Do not read the client socket: the peer advertises a zero window and
    // the server must be held back by the bounded buffers, not by dropping
    // data or by buffering the whole 512 KiB in the data plane.
    let _ = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_millis(300),
        |_, _| false,
    )
    .await;
    let paused = harness.stats();
    assert!(
        paused.tcp_bytes_downloaded < 256 * 1024,
        "data plane buffered too much while client was not reading: {}",
        paused.tcp_bytes_downloaded
    );
    let mut received = Vec::new();
    let ok = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(10),
        |peer, _| {
            let socket = peer.tcp(handle);
            let mut buffer = [0u8; 16 * 1024];
            while socket.can_recv() {
                let Ok(count) = socket.recv_slice(&mut buffer) else {
                    break;
                };
                if count == 0 {
                    break;
                }
                received.extend_from_slice(&buffer[..count]);
            }
            received.len() >= bulk.len()
        },
    )
    .await;
    assert!(ok, "resumed client must receive the whole payload");
    assert_eq!(received, bulk);
    let _ = done.load(Ordering::SeqCst);
    peer.tcp(handle).close();
    let _ = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(4),
        |_, plane| plane.stats().tcp_connections_active == 0,
    )
    .await;
    server_task.abort();
    harness.stop().await.unwrap();
}

#[tokio::test]
async fn tcp_flow_limit_rejects_then_recovers_after_release() {
    let echo = spawn_echo_ipv4().await;
    let mut config = test_config();
    config.max_tcp_flows = 2;
    let runtime = start_runtime(direct_config()).await;
    let mut harness = TunHarness::start(runtime, config).await;
    let mut peer = PeerStack::new();
    let first = peer.tcp_connect(echo.addr, 16 * 1024);
    let second = peer.tcp_connect(echo.addr, 16 * 1024);
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| { peer.tcp(first).may_send() && peer.tcp(second).may_send() }
        )
        .await
    );
    let third = peer.tcp_connect(echo.addr, 16 * 1024);
    let _ = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_millis(250),
        |_, _| false,
    )
    .await;
    assert!(
        harness.stats().tcp_connections_rejected >= 1,
        "third SYN must be rejected at the configured flow limit"
    );
    assert_eq!(harness.stats().tcp_connections_active, 2);
    assert_eq!(peer.tcp(third).state(), tcp::State::SynSent);

    peer.tcp(first).close();
    let third_ok = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(8),
        |peer, _| peer.tcp(third).may_send(),
    )
    .await;
    assert!(
        third_ok,
        "retransmitted SYN should succeed after a slot frees"
    );
    peer.tcp(third).send_slice(b"third").unwrap();
    let mut received = Vec::new();
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| {
                let socket = peer.tcp(third);
                let mut buffer = [0u8; 256];
                while socket.can_recv() {
                    let Ok(count) = socket.recv_slice(&mut buffer) else {
                        break;
                    };
                    if count == 0 {
                        break;
                    }
                    received.extend_from_slice(&buffer[..count]);
                }
                received == b"third"
            }
        )
        .await
    );
    peer.tcp(second).close();
    peer.tcp(third).close();
    let _ = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(4),
        |_, plane| plane.stats().tcp_connections_active == 0,
    )
    .await;
    harness.stop().await.unwrap();
}

#[tokio::test]
async fn udp_association_and_port_limits_are_bounded() {
    let echo_one = spawn_udp_echo("127.0.0.1:0").await;
    let echo_two = spawn_udp_echo("127.0.0.1:0").await;
    assert_ne!(echo_one.addr.port(), echo_two.addr.port());
    let mut config = test_config();
    config.max_udp_ports = 1;
    config.max_udp_associations = 1;
    let runtime = start_runtime(direct_config()).await;
    let mut harness = TunHarness::start(runtime, config).await;
    let mut peer = PeerStack::new();
    let (first, _) = peer.udp_bind(Some(47_001), 64 * 1024);
    peer.udp(first)
        .send_slice(
            b"first",
            UdpMetadata::from(IpEndpoint {
                addr: test_ip(echo_one.addr.ip()),
                port: echo_one.addr.port(),
            }),
        )
        .unwrap();
    let mut first_got = false;
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| {
                let socket = peer.udp(first);
                let mut buffer = [0u8; 64];
                while let Ok((count, _)) = socket.recv_slice(&mut buffer) {
                    if &buffer[..count] == b"first" {
                        first_got = true;
                    }
                }
                first_got
            }
        )
        .await
    );

    let (second, _) = peer.udp_bind(Some(47_002), 64 * 1024);
    peer.udp(second)
        .send_slice(
            b"second",
            UdpMetadata::from(IpEndpoint {
                addr: test_ip(echo_one.addr.ip()),
                port: echo_one.addr.port(),
            }),
        )
        .unwrap();
    let (third, _) = peer.udp_bind(Some(47_003), 64 * 1024);
    peer.udp(third)
        .send_slice(
            b"other-port",
            UdpMetadata::from(IpEndpoint {
                addr: test_ip(echo_two.addr.ip()),
                port: echo_two.addr.port(),
            }),
        )
        .unwrap();
    let _ = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_millis(400),
        |_, _| false,
    )
    .await;
    let stats = harness.stats();
    assert_eq!(stats.udp_associations_opened, 1);
    assert_eq!(stats.udp_ports_active, 1);
    assert!(stats.udp_datagrams_dropped >= 1);
    assert_eq!(echo_one.hits.load(Ordering::SeqCst), 1);
    assert_eq!(echo_two.hits.load(Ordering::SeqCst), 0);
    harness.stop().await.unwrap();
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

fn build_ipv4_packet(src: Ipv4Addr, dst: Ipv4Addr, protocol: u8, payload: &[u8]) -> Vec<u8> {
    let total_len = 20 + payload.len();
    let mut packet = vec![0u8; total_len];
    packet[0] = 0x45;
    packet[2..4].copy_from_slice(&(total_len as u16).to_be_bytes());
    packet[6..8].copy_from_slice(&0x4000u16.to_be_bytes());
    packet[8] = 64;
    packet[9] = protocol;
    packet[12..16].copy_from_slice(&src.octets());
    packet[16..20].copy_from_slice(&dst.octets());
    let checksum = checksum16(&packet[..20]);
    packet[10..12].copy_from_slice(&checksum.to_be_bytes());
    packet[20..].copy_from_slice(payload);
    packet
}

fn build_ipv6_packet(src: Ipv6Addr, dst: Ipv6Addr, next_header: u8, payload: &[u8]) -> Vec<u8> {
    let mut packet = vec![0u8; 40 + payload.len()];
    packet[0] = 0x60;
    packet[4..6].copy_from_slice(&(payload.len() as u16).to_be_bytes());
    packet[6] = next_header;
    packet[7] = 64;
    packet[8..24].copy_from_slice(&src.octets());
    packet[24..40].copy_from_slice(&dst.octets());
    packet[40..].copy_from_slice(payload);
    packet
}

#[tokio::test]
async fn malformed_and_unsupported_packets_are_rejected_and_plane_stays_healthy() {
    let runtime = start_runtime(direct_config()).await;
    let mut harness = TunHarness::start(runtime, test_config()).await;

    let mut bad_checksum = build_ipv4_packet(PEER_V4, Ipv4Addr::new(127, 0, 0, 1), 17, &[0u8; 8]);
    let last = bad_checksum.len() - 1;
    bad_checksum[last] ^= 0xff;
    let multicast = build_ipv4_packet(PEER_V4, Ipv4Addr::new(224, 0, 0, 1), 17, &[0u8; 8]);
    let icmp_unsupported = build_ipv4_packet(
        PEER_V4,
        Ipv4Addr::new(127, 0, 0, 1),
        1,
        &[8, 0, 0, 0, 0, 0, 0, 0],
    );
    let ipv6_ext = build_ipv6_packet(
        PEER_V6,
        Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1),
        60,
        &[0u8; 8],
    );
    let ipv6_fragment = build_ipv6_packet(
        PEER_V6,
        Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1),
        44,
        &[0u8; 8],
    );
    let packets = vec![
        Vec::new(),
        vec![0x45u8; 10],
        bad_checksum,
        multicast,
        icmp_unsupported,
        ipv6_ext,
        ipv6_fragment,
        vec![0u8; 1501],
    ];
    for packet in packets {
        harness.to_plane.send(packet).await.unwrap();
    }

    let mut unexpected = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_millis(250);
    while tokio::time::Instant::now() < deadline {
        while let Ok(packet) = harness.from_plane.try_recv() {
            unexpected.push(packet);
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(
        unexpected.is_empty(),
        "malformed packets must not be answered"
    );
    let stats = harness.stats();
    assert!(stats.packets_invalid >= 4, "{stats:?}");
    assert!(stats.packets_too_large >= 1, "{stats:?}");
    assert!(stats.packets_unsupported >= 3, "{stats:?}");
    assert_eq!(stats.packets_out, 0);

    // The data plane must still carry a normal connection afterwards.
    let echo = spawn_echo_ipv4().await;
    let mut peer = PeerStack::new();
    let handle = peer.tcp_connect(echo.addr, 16 * 1024);
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| { peer.tcp(handle).may_send() }
        )
        .await
    );
    peer.tcp(handle).send_slice(b"alive").unwrap();
    let mut received = Vec::new();
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| {
                let socket = peer.tcp(handle);
                let mut buffer = [0u8; 256];
                while socket.can_recv() {
                    let Ok(count) = socket.recv_slice(&mut buffer) else {
                        break;
                    };
                    if count == 0 {
                        break;
                    }
                    received.extend_from_slice(&buffer[..count]);
                }
                received == b"alive"
            }
        )
        .await
    );
    peer.tcp(handle).close();
    harness.stop().await.unwrap();
}

#[tokio::test]
async fn fragmented_ipv4_udp_roundtrips_in_both_directions() {
    let echo = spawn_udp_echo("127.0.0.1:0").await;
    let runtime = start_runtime(direct_config()).await;
    let mut harness = TunHarness::start(runtime, test_config()).await;
    let mut peer = PeerStack::new();
    let (udp_handle, _) = peer.udp_bind(Some(48_000), 128 * 1024);
    let payload: Vec<u8> = (0..3000).map(|index| (index % 251) as u8).collect();
    peer.udp(udp_handle)
        .send_slice(
            &payload,
            UdpMetadata::from(IpEndpoint {
                addr: test_ip(echo.addr.ip()),
                port: echo.addr.port(),
            }),
        )
        .unwrap();
    let mut received = Vec::new();
    let ok = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_secs(5),
        |peer, _| {
            let socket = peer.udp(udp_handle);
            let mut buffer = vec![0u8; 4096];
            while let Ok((count, meta)) = socket.recv_slice(&mut buffer) {
                if SocketAddr::new(ip_from_smol(meta.endpoint.addr), meta.endpoint.port)
                    == echo.addr
                {
                    received.extend_from_slice(&buffer[..count]);
                }
            }
            received.len() >= payload.len()
        },
    )
    .await;
    assert!(
        ok,
        "fragmented UDP datagram should round-trip: stats={:?} hits={} received={}",
        harness.stats(),
        echo.hits.load(Ordering::SeqCst),
        received.len()
    );
    assert_eq!(received, payload);
    assert_eq!(echo.hits.load(Ordering::SeqCst), 1);
    assert!(harness.stats().udp_datagrams_in >= 1);
    assert!(harness.stats().udp_datagrams_out >= 1);
    harness.stop().await.unwrap();
}

#[tokio::test]
async fn gateway_unavailable_fails_closed_for_tcp_and_udp() {
    let echo_tcp = spawn_echo_ipv4().await;
    let echo_udp = spawn_udp_echo("127.0.0.1:0").await;
    let runtime = GatewayRuntime::new(Arc::new(NoSecrets), GatewayOptions::default());
    let mut harness = TunHarness::start(runtime, test_config()).await;
    let mut peer = PeerStack::new();
    let tcp = peer.tcp_connect(echo_tcp.addr, 16 * 1024);
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(4),
            |peer, _| { matches!(peer.tcp(tcp).state(), tcp::State::Closed) }
        )
        .await,
        "TCP flow must fail closed when gateway is not running"
    );
    assert_eq!(echo_tcp.accepted.load(Ordering::SeqCst), 0);
    let (udp, _) = peer.udp_bind(None, 64 * 1024);
    peer.udp(udp)
        .send_slice(
            b"no-gateway",
            UdpMetadata::from(IpEndpoint {
                addr: test_ip(echo_udp.addr.ip()),
                port: echo_udp.addr.port(),
            }),
        )
        .unwrap();
    let _ = pump_until(
        &mut peer,
        &mut harness,
        Duration::from_millis(400),
        |_, _| false,
    )
    .await;
    assert_eq!(echo_udp.hits.load(Ordering::SeqCst), 0);
    let stats = harness.stats();
    assert!(stats.tcp_connections_failed >= 1, "{stats:?}");
    assert!(stats.udp_associations_active == 0, "{stats:?}");
    harness.stop().await.unwrap();
}

#[tokio::test]
async fn upstream_disconnect_mid_flow_closes_client_and_records() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let server = tokio::spawn(async move {
        let Ok((mut stream, _)) = listener.accept().await else {
            return;
        };
        if stream.write_all(b"before-cut").await.is_err() {
            return;
        }
        let mut buffer = [0u8; 3];
        if stream.read_exact(&mut buffer).await.is_err() {
            return;
        }
        if &buffer == b"cut" {
            drop(stream);
        }
    });
    let runtime = start_runtime(direct_config()).await;
    let mut harness = TunHarness::start(runtime.clone(), test_config()).await;
    let mut peer = PeerStack::new();
    let handle = peer.tcp_connect(addr, 16 * 1024);
    let mut received = Vec::new();
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| {
                let socket = peer.tcp(handle);
                let mut buffer = [0u8; 64];
                while socket.can_recv() {
                    let Ok(count) = socket.recv_slice(&mut buffer) else {
                        break;
                    };
                    if count == 0 {
                        break;
                    }
                    received.extend_from_slice(&buffer[..count]);
                }
                received == b"before-cut"
            }
        )
        .await
    );
    peer.tcp(handle).send_slice(b"cut").unwrap();
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(4),
            |peer, _| {
                let state = peer.tcp(handle).state();
                matches!(state, tcp::State::Closed | tcp::State::TimeWait)
            }
        )
        .await,
        "client should observe the upstream close"
    );
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |_, plane| { plane.stats().tcp_connections_active == 0 }
        )
        .await
    );
    let snapshot = runtime.connections();
    let record = snapshot
        .connections
        .iter()
        .find(|record| record.protocol.as_str() == "tun_tcp")
        .expect("connection record");
    assert_eq!(
        record.status,
        meshvia_gateway::connections::ConnectionStatus::Closed
    );
    assert!(record.failure.is_none());
    let _ = server.await;
    harness.stop().await.unwrap();
}

#[tokio::test]
async fn framed_packet_stream_roundtrips_and_rejects_invalid_frames() {
    let (client_stream, server_stream) = tokio::io::duplex(4096);
    let (mut reader, mut writer) = split_framed_packet_stream(server_stream);
    let mut peer_writer = tokio::io::BufWriter::new(client_stream).into_inner();
    let packet: Vec<u8> = (0..1500).map(|index| (index % 251) as u8).collect();
    let length = (packet.len() as u32).to_be_bytes();
    peer_writer.write_all(&length).await.unwrap();
    peer_writer.write_all(&packet).await.unwrap();
    let received = reader.read_packet().await.unwrap().expect("frame present");
    assert_eq!(received, packet);

    writer.write_packet(&packet).await.unwrap();
    let mut length = [0u8; 4];
    peer_writer.read_exact(&mut length).await.unwrap();
    assert_eq!(u32::from_be_bytes(length) as usize, packet.len());
    let mut echoed = vec![0u8; packet.len()];
    peer_writer.read_exact(&mut echoed).await.unwrap();
    assert_eq!(echoed, packet);

    assert!(writer.write_packet(&[]).await.is_err());
    assert!(writer.write_packet(&vec![0u8; 65_536]).await.is_err());

    // Zero length frame is a protocol error, not an empty packet or EOF.
    let (mut raw, other) = tokio::io::duplex(64);
    raw.write_all(&[0u8, 0, 0, 0]).await.unwrap();
    drop(raw);
    let mut bad_reader = FramedPacketReader::new(other);
    assert!(bad_reader.read_packet().await.is_err());

    // Truncated length prefix is an error; clean EOF is None.
    let (mut raw, other) = tokio::io::duplex(64);
    raw.write_all(&[0u8, 1]).await.unwrap();
    drop(raw);
    let mut partial_reader = FramedPacketReader::new(other);
    assert!(partial_reader.read_packet().await.is_err());

    let (raw, other) = tokio::io::duplex(64);
    drop(raw);
    let mut eof_reader = FramedPacketReader::new(other);
    assert!(eof_reader.read_packet().await.unwrap().is_none());
    let _ = client_stream;
}

#[tokio::test]
async fn reader_error_propagates_after_cleanup() {
    struct FailingReader;
    #[async_trait]
    impl PacketReader for FailingReader {
        async fn read_packet(&mut self) -> Result<Option<Vec<u8>>, MeshError> {
            Err(MeshError::with_context(
                ErrorCode::InvalidFrame,
                "simulated read failure",
            ))
        }
    }
    struct NullWriter;
    #[async_trait]
    impl PacketWriter for NullWriter {
        async fn write_packet(&mut self, _packet: &[u8]) -> Result<(), MeshError> {
            Ok(())
        }
    }
    let runtime = start_runtime(direct_config()).await;
    let plane = TunDataPlane::new(runtime, test_config());
    let result = plane
        .run(
            Box::new(FailingReader),
            Box::new(NullWriter),
            CancellationToken::new(),
        )
        .await;
    let error = result.expect_err("reader error must be returned");
    assert_eq!(error.code, ErrorCode::InvalidFrame);
    assert_eq!(plane.stats().tcp_connections_active, 0);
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

#[derive(Debug, Default)]
struct ParsedDnsAnswer {
    address: Option<IpAddr>,
}

#[derive(Debug, Default)]
struct ParsedDnsResponse {
    id: u16,
    rcode: u8,
    answers: Vec<ParsedDnsAnswer>,
}

fn decode_dns_name(bytes: &[u8], start: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut pos = start;
    let mut next = start;
    let mut jumped = false;
    let mut jumps = 0;
    loop {
        if pos >= bytes.len() || jumps > 32 {
            return None;
        }
        let length = bytes[pos];
        if length == 0 {
            pos += 1;
            if !jumped {
                next = pos;
            }
            break;
        }
        if length & 0xc0 == 0xc0 {
            if pos + 1 >= bytes.len() {
                return None;
            }
            let offset = ((usize::from(length & 0x3f)) << 8) | usize::from(bytes[pos + 1]);
            if !jumped {
                next = pos + 2;
                jumped = true;
            }
            pos = offset;
            jumps += 1;
            continue;
        }
        if length & 0xc0 != 0 {
            return None;
        }
        let length = usize::from(length);
        if pos + 1 + length > bytes.len() {
            return None;
        }
        labels.push(String::from_utf8_lossy(&bytes[pos + 1..pos + 1 + length]).to_string());
        pos += 1 + length;
        if !jumped {
            next = pos;
        }
    }
    let name = if labels.is_empty() {
        ".".to_owned()
    } else {
        labels.join(".")
    };
    Some((name, next))
}

fn parse_dns_response(bytes: &[u8]) -> Option<ParsedDnsResponse> {
    if bytes.len() < 12 {
        return None;
    }
    let id = u16::from_be_bytes([bytes[0], bytes[1]]);
    let flags = u16::from_be_bytes([bytes[2], bytes[3]]);
    let rcode = (flags & 0x0f) as u8;
    let qdcount = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
    let ancount = usize::from(u16::from_be_bytes([bytes[6], bytes[7]]));
    let mut pos = 12usize;
    for _ in 0..qdcount {
        let (_, next) = decode_dns_name(bytes, pos)?;
        pos = next;
        if pos + 4 > bytes.len() {
            return None;
        }
        pos += 4;
    }
    let mut answers = Vec::new();
    for _ in 0..ancount {
        let (_, next) = decode_dns_name(bytes, pos)?;
        pos = next;
        if pos + 10 > bytes.len() {
            return None;
        }
        let rtype = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]);
        let rdlen = usize::from(u16::from_be_bytes([bytes[pos + 8], bytes[pos + 9]]));
        pos += 10;
        if pos + rdlen > bytes.len() {
            return None;
        }
        let rdata = &bytes[pos..pos + rdlen];
        let address = match (rtype, rdlen) {
            (1, 4) => Some(IpAddr::V4(Ipv4Addr::new(
                rdata[0], rdata[1], rdata[2], rdata[3],
            ))),
            (28, 16) => {
                let mut octets = [0u8; 16];
                octets.copy_from_slice(rdata);
                Some(IpAddr::V6(Ipv6Addr::from(octets)))
            }
            _ => None,
        };
        answers.push(ParsedDnsAnswer { address });
        pos += rdlen;
    }
    Some(ParsedDnsResponse { id, rcode, answers })
}

fn peer_send_udp(peer: &mut PeerStack, handle: SocketHandle, target: SocketAddr, payload: &[u8]) {
    peer.udp(handle)
        .send_slice(
            payload,
            UdpMetadata::from(IpEndpoint {
                addr: test_ip(target.ip()),
                port: target.port(),
            }),
        )
        .expect("peer UDP send");
}

fn drain_dns_udp(
    peer: &mut PeerStack,
    handle: SocketHandle,
    responses: &mut HashMap<u16, ParsedDnsResponse>,
) {
    let socket = peer.udp(handle);
    let mut buffer = [0u8; 2048];
    while let Ok((count, _)) = socket.recv_slice(&mut buffer) {
        if let Some(parsed) = parse_dns_response(&buffer[..count]) {
            responses.insert(parsed.id, parsed);
        }
    }
}

async fn dns_udp_exchange(
    peer: &mut PeerStack,
    harness: &mut TunHarness,
    handle: SocketHandle,
    server: SocketAddr,
    query: Vec<u8>,
) -> ParsedDnsResponse {
    let id = u16::from_be_bytes([query[0], query[1]]);
    peer_send_udp(peer, handle, server, &query);
    let mut responses = HashMap::new();
    let ok = pump_until(peer, harness, Duration::from_secs(3), |peer, _| {
        drain_dns_udp(peer, handle, &mut responses);
        responses.contains_key(&id)
    })
    .await;
    assert!(ok, "DNS UDP response id={id} should arrive");
    responses.remove(&id).unwrap()
}

#[tokio::test]
async fn dns_fake_ip_routes_shared_ip_domains_and_quarantines_on_stop() {
    let echo = spawn_echo_ipv4().await;
    let proxy_a = spawn_http_proxy(echo.addr).await;
    let proxy_b = spawn_http_proxy(echo.addr).await;
    let outbound_a = http_outbound("出口 A", proxy_a.addr);
    let outbound_b = http_outbound("出口 B", proxy_b.addr);
    let resolver = Arc::new(TestResolver::default());
    resolver.record("shared-a.test", "203.0.113.7", 60);
    resolver.record("shared-b.test", "203.0.113.7", 60);
    let mut config = direct_config();
    config.outbounds = vec![outbound_a.clone(), outbound_b.clone()];
    config.rules = vec![
        domain_rule(
            "shared_a_route",
            "shared-a.test",
            RuleTarget::Outbound {
                id: outbound_a.id.clone(),
            },
        ),
        domain_rule(
            "shared_b_route",
            "shared-b.test",
            RuleTarget::Outbound {
                id: outbound_b.id.clone(),
            },
        ),
    ];
    let runtime = GatewayRuntime::new(Arc::new(NoSecrets), GatewayOptions::default());
    let resolver_trait: Arc<dyn HostResolver> = resolver.clone();
    runtime.set_host_resolver(resolver_trait);
    runtime.set_dns_config(GatewayDnsConfig {
        ingress_enabled: true,
        fake_ip: true,
        fake_ip_ttl_seconds: 60,
        ipv4: true,
        ipv6: true,
        ambiguous_policy: AmbiguousDomainPolicy::FailClosed,
    });
    let status = runtime.apply(config).await.expect("gateway apply");
    assert_eq!(status.state, GatewayState::Running);

    let mut harness = TunHarness::start(runtime.clone(), test_config()).await;
    let mut peer = PeerStack::new();
    let (dns_udp, _) = peer.udp_bind(Some(53_000), 64 * 1024);
    let dns_server = SocketAddr::new(IpAddr::V4(Ipv4Addr::new(192, 0, 2, 53)), 53);

    let resp_a = dns_udp_exchange(
        &mut peer,
        &mut harness,
        dns_udp,
        dns_server,
        dns_query_bytes(1, "shared-a.test", 1),
    )
    .await;
    assert_eq!(resp_a.rcode, 0);
    let fake_a = resp_a
        .answers
        .iter()
        .find_map(|answer| answer.address)
        .expect("fake A answer");
    assert!(
        FakeIpPool::is_fake_ip(fake_a),
        "expected fake-IP answer, got {fake_a}"
    );
    let resp_b = dns_udp_exchange(
        &mut peer,
        &mut harness,
        dns_udp,
        dns_server,
        dns_query_bytes(2, "shared-b.test", 1),
    )
    .await;
    assert_eq!(resp_b.rcode, 0);
    let fake_b = resp_b
        .answers
        .iter()
        .find_map(|answer| answer.address)
        .expect("fake B answer");
    assert!(FakeIpPool::is_fake_ip(fake_b));
    assert_ne!(fake_a, fake_b);
    assert!(
        resolver.resolve_dns_calls.lock().unwrap().is_empty(),
        "proxy-routed fake-IP answers must not resolve through local DNS"
    );
    assert_eq!(runtime.dns_recent_decisions()[0].path, "fake_ip_proxy");

    let connect_fake =
        |peer: &mut PeerStack, fake: IpAddr| peer.tcp_connect(SocketAddr::new(fake, 80), 16 * 1024);
    let handle_a = connect_fake(&mut peer, fake_a);
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| { peer.tcp(handle_a).may_send() }
        )
        .await
    );
    peer.tcp(handle_a).send_slice(b"a-body").unwrap();
    let mut got_a = Vec::new();
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| {
                let socket = peer.tcp(handle_a);
                let mut buffer = [0u8; 64];
                while socket.can_recv() {
                    let Ok(count) = socket.recv_slice(&mut buffer) else {
                        break;
                    };
                    if count == 0 {
                        break;
                    }
                    got_a.extend_from_slice(&buffer[..count]);
                }
                got_a == b"a-body"
            }
        )
        .await
    );
    assert_eq!(
        proxy_a.authorities.lock().unwrap().clone(),
        vec!["shared-a.test:80".to_owned()]
    );
    assert!(proxy_b.authorities.lock().unwrap().is_empty());
    let snapshot = runtime.connections();
    let record_a = snapshot
        .connections
        .iter()
        .find(|record| record.domain.as_deref() == Some("shared-a.test"))
        .expect("fake-IP connection attributed to shared-a.test");
    assert_eq!(record_a.ingress, "tun");
    assert_eq!(record_a.domain_evidence.as_deref(), Some("fake_ip"));
    assert_eq!(record_a.dns_path.as_deref(), Some("fake_ip"));
    assert_eq!(record_a.rule_id.as_deref(), Some("shared_a_route"));
    assert_eq!(record_a.outbound_label.as_deref(), Some("出口 A"));
    peer.tcp(handle_a).close();

    let handle_b = connect_fake(&mut peer, fake_b);
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| { peer.tcp(handle_b).may_send() }
        )
        .await
    );
    peer.tcp(handle_b).send_slice(b"b-body").unwrap();
    let mut got_b = Vec::new();
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| {
                let socket = peer.tcp(handle_b);
                let mut buffer = [0u8; 64];
                while socket.can_recv() {
                    let Ok(count) = socket.recv_slice(&mut buffer) else {
                        break;
                    };
                    if count == 0 {
                        break;
                    }
                    got_b.extend_from_slice(&buffer[..count]);
                }
                got_b == b"b-body"
            }
        )
        .await
    );
    assert_eq!(
        proxy_b.authorities.lock().unwrap().clone(),
        vec!["shared-b.test:80".to_owned()]
    );
    assert_eq!(
        proxy_a.authorities.lock().unwrap().clone(),
        vec!["shared-a.test:80".to_owned()]
    );
    let snapshot = runtime.connections();
    let record_b = snapshot
        .connections
        .iter()
        .find(|record| record.domain.as_deref() == Some("shared-b.test"))
        .expect("fake-IP connection attributed to shared-b.test");
    assert_eq!(record_b.outbound_label.as_deref(), Some("出口 B"));
    assert_eq!(record_b.domain_evidence.as_deref(), Some("fake_ip"));
    peer.tcp(handle_b).close();
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |_, plane| { plane.stats().tcp_connections_active == 0 }
        )
        .await
    );

    // DNS over TCP through the same TUN TCP path.
    let handle_dns_tcp = peer.tcp_connect(dns_server, 16 * 1024);
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| { peer.tcp(handle_dns_tcp).may_send() }
        )
        .await
    );
    let query = dns_query_bytes(3, "shared-a.test", 1);
    let mut framed = (query.len() as u16).to_be_bytes().to_vec();
    framed.extend_from_slice(&query);
    peer.tcp(handle_dns_tcp).send_slice(&framed).unwrap();
    let mut tcp_dns_bytes = Vec::new();
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |peer, _| {
                let socket = peer.tcp(handle_dns_tcp);
                let mut buffer = [0u8; 512];
                while socket.can_recv() {
                    let Ok(count) = socket.recv_slice(&mut buffer) else {
                        break;
                    };
                    if count == 0 {
                        break;
                    }
                    tcp_dns_bytes.extend_from_slice(&buffer[..count]);
                }
                tcp_dns_bytes.len() >= 2
                    && tcp_dns_bytes.len()
                        >= 2 + usize::from(u16::from_be_bytes([tcp_dns_bytes[0], tcp_dns_bytes[1]]))
            }
        )
        .await
    );
    let body_len = usize::from(u16::from_be_bytes([tcp_dns_bytes[0], tcp_dns_bytes[1]]));
    let tcp_dns = parse_dns_response(&tcp_dns_bytes[2..2 + body_len]).expect("TCP DNS response");
    assert_eq!(tcp_dns.id, 3);
    assert_eq!(tcp_dns.rcode, 0);
    let tcp_fake = tcp_dns
        .answers
        .iter()
        .find_map(|answer| answer.address)
        .expect("TCP DNS answer");
    assert_eq!(tcp_fake, fake_a);
    peer.tcp(handle_dns_tcp).close();
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |_, plane| { plane.stats().tcp_connections_active == 0 }
        )
        .await
    );

    // Stop lifecycle: no new fake mappings during drain, and invalidated
    // addresses fail closed instead of being routed to another domain.
    runtime.begin_dns_ingress_stop();
    let stopped = dns_udp_exchange(
        &mut peer,
        &mut harness,
        dns_udp,
        dns_server,
        dns_query_bytes(4, "new.test", 1),
    )
    .await;
    assert_eq!(stopped.rcode, 2, "DNS must fail while stopping");
    assert!(stopped.answers.is_empty());
    runtime.invalidate_dns_state_for_stop();

    let authorities_before = proxy_a.authorities.lock().unwrap().len();
    let stale = peer.tcp_connect(SocketAddr::new(fake_a, 80), 16 * 1024);
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(4),
            |peer, _| { matches!(peer.tcp(stale).state(), tcp::State::Closed) }
        )
        .await,
        "stale fake-IP connection must be reset"
    );
    assert_eq!(
        proxy_a.authorities.lock().unwrap().len(),
        authorities_before,
        "stale fake-IP must not reach the original domain's outbound"
    );
    let snapshot = runtime.connections();
    let stale_record = snapshot
        .connections
        .iter()
        .find(|record| {
            record.protocol.as_str() == "tun_tcp" && record.target_host == fake_a.to_string()
        })
        .expect("stale fake-IP failure is recorded");
    assert!(stale_record.failure.is_some());
    assert_eq!(
        stale_record
            .failure
            .as_ref()
            .map(|failure| failure.category),
        Some(meshvia_gateway::connections::FailureCategory::DnsFailure)
    );
    assert!(
        pump_until(
            &mut peer,
            &mut harness,
            Duration::from_secs(3),
            |_, plane| { plane.stats().tcp_connections_active == 0 }
        )
        .await
    );

    runtime.resume_dns_ingress();
    let recovered = dns_udp_exchange(
        &mut peer,
        &mut harness,
        dns_udp,
        dns_server,
        dns_query_bytes(5, "shared-a.test", 1),
    )
    .await;
    assert_eq!(recovered.rcode, 0);
    let fake_new = recovered
        .answers
        .iter()
        .find_map(|answer| answer.address)
        .expect("recovered fake answer");
    assert!(FakeIpPool::is_fake_ip(fake_new));
    assert_ne!(
        fake_new, fake_a,
        "quarantined fake address must not be reused after stop"
    );
    harness.stop().await.unwrap();
}
