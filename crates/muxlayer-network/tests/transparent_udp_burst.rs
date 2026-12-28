//! Isolated (no system extension, no system network changes) regression test
//! reproducing the R9.2 UDP burst failure pattern over the real transparent
//! IPC bridge and gateway runtime:
//!   20 cold DNS flows -> 60 cache DNS flows -> 40 TCP DNS frames ->
//!   1 direct.test DNS flow -> 20 TCP echo via Fake-IP -> 20 UDP echo ->
//!   32 concurrent DNS flows.
//! The upstream DNS server and echo servers are local in-process fixtures.

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use meshvia_desktop::{
    AutoProxySetting, NetworkSetup, ProxySetting, SystemProxyManager, SystemProxySnapshot,
};
use meshvia_gateway::transparent::{
    decode_datagram_frame, encode_datagram_frame, SourceIdentityEvidence, TransparentFlowMeta,
    TransparentFlowReply, TransparentTransport,
};
use meshvia_types::MeshError;
use muxlayer_network::config::{
    DnsConfig, DnsRoute, DnsServer, DnsServerProtocol, InboundConfig, Profile, ProxyNode,
    ProxyProtocol, Rule, RuleKind, RuntimeConfig, Target,
};
use muxlayer_network::secret::MemorySecretStore;
use muxlayer_network::service::NetworkService;
use muxlayer_network::transparent::{
    TransparentAuthReply, TransparentBridgeOptions, TransparentHello, TransparentRequest,
    TRANSPARENT_IPC_VERSION,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, UdpSocket, UnixStream};
use tokio_util::sync::CancellationToken;

static SERVICE_LOCK: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

struct FakeSetup {
    snapshot: Mutex<SystemProxySnapshot>,
}

impl NetworkSetup for FakeSetup {
    fn run(&self, _program: &str, args: &[&str]) -> Result<String, MeshError> {
        let snapshot = self.snapshot.lock().unwrap().clone();
        let setting = |setting: &ProxySetting| {
            format!(
                "Enabled: {}\nServer: {}\nPort: {}\nAuthenticated Proxy Enabled: {}\n",
                if setting.enabled { "Yes" } else { "No" },
                setting.host,
                setting.port,
                if setting.authenticated { "1" } else { "0" }
            )
        };
        match args {
            ["-listnetworkserviceorder"] => Ok(format!(
                "(1) {}\n(Hardware Port: Test, Device: en5)\n",
                snapshot.service
            )),
            ["-getwebproxy", _] => Ok(setting(&snapshot.web)),
            ["-getsecurewebproxy", _] => Ok(setting(&snapshot.secure_web)),
            ["-getsocksfirewallproxy", _] => Ok(setting(&snapshot.socks)),
            ["-getautoproxyurl", _] => Ok(format!(
                "URL: {}\nEnabled: {}\n",
                snapshot.auto_proxy.url,
                if snapshot.auto_proxy.enabled {
                    "Yes"
                } else {
                    "No"
                }
            )),
            ["-getproxyautodiscovery", _] => Ok(format!(
                "Auto Proxy Discovery: {}\n",
                if snapshot.auto_discovery { "On" } else { "Off" }
            )),
            ["-getproxybypassdomains", _] => Ok(format!("{}\n", snapshot.bypass.join("\n"))),
            _ => Ok(String::new()),
        }
    }
}

fn temp_dir(tag: &str) -> PathBuf {
    static COUNTER: AtomicUsize = AtomicUsize::new(1);
    let dir = PathBuf::from("/tmp").join(format!(
        "r921-{}-{}-{}",
        tag,
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::SeqCst)
    ));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn open_service(state_dir: &Path) -> Arc<NetworkService> {
    let secrets = Arc::new(MemorySecretStore::default());
    let setup = Arc::new(FakeSetup {
        snapshot: Mutex::new(SystemProxySnapshot {
            service: "Test LAN".to_owned(),
            web: ProxySetting::default(),
            secure_web: ProxySetting::default(),
            socks: ProxySetting::default(),
            auto_proxy: AutoProxySetting::default(),
            auto_discovery: false,
            bypass: vec!["127.0.0.1".to_owned()],
        }),
    });
    let manager = SystemProxyManager::with_runner(state_dir, setup);
    let service = NetworkService::open_with(state_dir, secrets, manager).unwrap();
    service.set_transparent_bridge_options(TransparentBridgeOptions {
        peer_requirement: None,
        tun_bypass_interface: Some("lo0".to_owned()),
    });
    service
}

fn build_profile(dns_port: u16) -> Profile {
    Profile {
        name: "R92.1 burst".to_owned(),
        inbound: InboundConfig {
            mixed_port: 0,
            allow_lan: false,
            lan_auth_ref: None,
            system_proxy: false,
            auto_connect: false,
            local_on_launch: false,
            tun_enabled: false,
            transparent_enabled: true,
        },
        dns: DnsConfig {
            default_route: DnsRoute::Direct,
            servers: vec![DnsServer {
                id: "local".to_owned(),
                name: "local".to_owned(),
                protocol: DnsServerProtocol::Udp,
                address: format!("127.0.0.1:{dns_port}"),
                via: None,
            }],
            split: Vec::new(),
            cache: true,
            cache_ttl_seconds: 3600,
            ipv4: true,
            ipv6: true,
            leak_policy: muxlayer_network::config::DnsLeakPolicy::FailClosed,
            fake_ip: true,
            hosts: Default::default(),
        },
        runtime: RuntimeConfig {
            mode: Default::default(),
            default_target: Default::default(),
            probe_target: "127.0.0.1:9".to_owned(),
            probe_interval_seconds: 3600,
            ..RuntimeConfig::default()
        },
        ..Profile::default()
    }
}

fn meta(id: &str, transport: TransparentTransport, host: &str, port: u16) -> TransparentFlowMeta {
    TransparentFlowMeta {
        protocol_version: 1,
        flow_id: id.to_owned(),
        transport,
        remote_host: host.to_owned(),
        remote_port: port,
        remote_hostname: None,
        local_address: None,
        local_port: None,
        identity: SourceIdentityEvidence::default(),
    }
}

async fn write_line(stream: &mut UnixStream, value: &impl serde::Serialize) {
    let mut bytes = serde_json::to_vec(value).unwrap();
    bytes.push(b'\n');
    stream.write_all(&bytes).await.unwrap();
}

async fn read_line(stream: &mut UnixStream) -> Option<Vec<u8>> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut byte))
            .await
            .ok()?
            .ok()?;
        if byte[0] == b'\n' {
            return Some(line);
        }
        line.push(byte[0]);
    }
}

async fn hello(socket: &Path, token: &str) -> (UnixStream, TransparentAuthReply) {
    let mut stream = UnixStream::connect(socket).await.unwrap();
    write_line(
        &mut stream,
        &TransparentHello {
            version: TRANSPARENT_IPC_VERSION,
            token: token.to_owned(),
            client: "r921-burst-test".to_owned(),
        },
    )
    .await;
    let line = read_line(&mut stream).await.expect("auth reply line");
    let reply: TransparentAuthReply = serde_json::from_slice(&line).unwrap();
    (stream, reply)
}

async fn open_flow(
    socket: &Path,
    token: &str,
    meta: TransparentFlowMeta,
) -> (UnixStream, TransparentFlowReply) {
    let (mut stream, auth) = hello(socket, token).await;
    assert!(auth.ok, "{:?}", auth.error);
    let label = format!("{} {}:{}", meta.flow_id, meta.remote_host, meta.remote_port);
    let request = match meta.transport {
        TransparentTransport::Tcp => TransparentRequest::TcpFlow { meta },
        TransparentTransport::Udp => TransparentRequest::UdpFlow { meta },
    };
    write_line(&mut stream, &request).await;
    let line = read_line(&mut stream)
        .await
        .unwrap_or_else(|| panic!("flow reply timeout for {label}"));
    let reply: TransparentFlowReply = serde_json::from_slice(&line).unwrap();
    (stream, reply)
}

async fn write_datagram(stream: &mut UnixStream, host: &str, port: u16, payload: &[u8]) {
    let target = meshvia_gateway::proxy::ProxyTarget::new(host, port).unwrap();
    let frame = encode_datagram_frame(&target, payload).unwrap();
    stream.write_all(&frame).await.unwrap();
}

async fn read_datagram(
    stream: &mut UnixStream,
    timeout: Duration,
) -> Option<(String, u16, Vec<u8>)> {
    let read = async {
        let mut length = [0u8; 4];
        stream.read_exact(&mut length).await.ok()?;
        let len = u32::from_be_bytes(length) as usize;
        if len == 0 || len > 70_000 {
            return None;
        }
        let mut body = vec![0u8; len];
        stream.read_exact(&mut body).await.ok()?;
        let (source, payload) = decode_datagram_frame(&body).ok()?;
        Some((source.host, source.port, payload.to_vec()))
    };
    tokio::time::timeout(timeout, read).await.ok().flatten()
}

// ── tiny DNS wire helpers ───────────────────────────────────────

fn qname_wire(name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for label in name.trim_end_matches('.').split('.') {
        out.push(label.len() as u8);
        out.extend_from_slice(label.as_bytes());
    }
    out.push(0);
    out
}

fn build_query(id: u16, name: &str, qtype: u16) -> Vec<u8> {
    let mut q = Vec::new();
    q.extend_from_slice(&id.to_be_bytes());
    q.extend_from_slice(&0x0100u16.to_be_bytes());
    q.extend_from_slice(&1u16.to_be_bytes());
    q.extend_from_slice(&0u16.to_be_bytes());
    q.extend_from_slice(&0u16.to_be_bytes());
    q.extend_from_slice(&0u16.to_be_bytes());
    q.extend_from_slice(&qname_wire(name));
    q.extend_from_slice(&qtype.to_be_bytes());
    q.extend_from_slice(&1u16.to_be_bytes());
    q
}

fn parse_qname(data: &[u8], mut off: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    while off < data.len() {
        let len = data[off] as usize;
        off += 1;
        if len == 0 {
            return Some((labels.join("."), off));
        }
        if len > 63 || off + len > data.len() {
            return None;
        }
        labels.push(String::from_utf8_lossy(&data[off..off + len]).into_owned());
        off += len;
    }
    None
}

fn parse_response(data: &[u8]) -> Option<(u16, u8, Vec<IpAddr>)> {
    if data.len() < 12 {
        return None;
    }
    let id = u16::from_be_bytes([data[0], data[1]]);
    let rcode = data[3] & 0x0f;
    let qd = u16::from_be_bytes([data[4], data[5]]) as usize;
    let an = u16::from_be_bytes([data[6], data[7]]) as usize;
    let mut off = 12;
    for _ in 0..qd {
        let (_, next) = parse_qname(data, off)?;
        off = next + 4;
    }
    let mut addresses = Vec::new();
    for _ in 0..an {
        let (_, next) = match parse_qname(data, off) {
            Some(value) => match value {
                (name, next) if !name.is_empty() => (name, next),
                (_, next) => (String::new(), next),
            },
            None => {
                // compression pointer
                if off + 2 > data.len() {
                    return None;
                }
                off += 2;
                (String::new(), off)
            }
        };
        off = next;
        if off + 10 > data.len() {
            return None;
        }
        let rtype = u16::from_be_bytes([data[off], data[off + 1]]);
        let rdlen = u16::from_be_bytes([data[off + 8], data[off + 9]]) as usize;
        off += 10;
        if off + rdlen > data.len() {
            return None;
        }
        if rtype == 1 && rdlen == 4 {
            addresses.push(IpAddr::V4(Ipv4Addr::new(
                data[off],
                data[off + 1],
                data[off + 2],
                data[off + 3],
            )));
        }
        off += rdlen;
    }
    Some((id, rcode, addresses))
}

/// Controlled DNS server: `*.test` A -> 127.0.0.1 (or 127.0.0.2 for proxies),
/// AAAA -> NOERROR/no data, everything else NXDOMAIN. Counts queries.
async fn spawn_dns_server() -> (SocketAddr, Arc<AtomicUsize>, CancellationToken) {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                received = socket.recv_from(&mut buf) => {
                    let Ok((read, peer)) = received else { break };
                    let query = &buf[..read];
                    if query.len() < 12 { continue; }
                    counter.fetch_add(1, Ordering::SeqCst);
                    let Some((name, qend)) = parse_qname(query, 12) else { continue };
                    if qend + 4 > query.len() { continue; }
                    let qtype = u16::from_be_bytes([query[qend], query[qend + 1]]);
                    let question = &query[12..qend + 4];
                    let lower = name.to_ascii_lowercase();
                    let (rcode, answers): (u8, Vec<u8>) = if lower.ends_with(".test") {
                        if qtype == 1 {
                            let octets = if lower == "direct.test" {
                                [127u8, 0, 0, 1]
                            } else if let Some(rest) = lower.strip_prefix("bench-cold-") {
                                let idx = rest.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse::<u8>().unwrap_or(0).min(100);
                                [10, 9, 9, 10 + idx]
                            } else if let Some(rest) = lower.strip_prefix("bench-conc-") {
                                let idx = rest.chars().take_while(|c| c.is_ascii_digit()).collect::<String>().parse::<u8>().unwrap_or(0).min(100);
                                [10, 9, 9, 120 + idx]
                            } else {
                                [10, 9, 9, 250]
                            };
                            let mut ans = Vec::new();
                            ans.extend_from_slice(&[0xC0, 0x0C]);
                            ans.extend_from_slice(&1u16.to_be_bytes());
                            ans.extend_from_slice(&1u16.to_be_bytes());
                            ans.extend_from_slice(&60u32.to_be_bytes());
                            ans.extend_from_slice(&4u16.to_be_bytes());
                            ans.extend_from_slice(&octets);
                            (0, ans)
                        } else {
                            (0, Vec::new())
                        }
                    } else {
                        (3, Vec::new())
                    };
                    let ancount = if rcode == 0 && qtype == 1 && lower.ends_with(".test") { 1u16 } else { 0 };
                    let mut resp = Vec::new();
                    resp.extend_from_slice(&query[0..2]);
                    resp.extend_from_slice(&0x8180u16.to_be_bytes());
                    resp.extend_from_slice(&1u16.to_be_bytes());
                    resp.extend_from_slice(&ancount.to_be_bytes());
                    resp.extend_from_slice(&0u16.to_be_bytes());
                    resp.extend_from_slice(&0u16.to_be_bytes());
                    resp.extend_from_slice(question);
                    if rcode != 0 {
                        resp[3] = (resp[3] & 0xF0) | rcode;
                    }
                    resp.extend_from_slice(&answers);
                    let _ = socket.send_to(&resp, peer).await;
                }
            }
        }
    });
    (addr, hits, cancel)
}

async fn spawn_udp_echo() -> (SocketAddr, Arc<AtomicUsize>, CancellationToken) {
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let addr = socket.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    tokio::spawn(async move {
        let mut buffer = [0u8; 65_507];
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                received = socket.recv_from(&mut buffer) => {
                    let Ok((read, source)) = received else { break };
                    counter.fetch_add(1, Ordering::SeqCst);
                    let _ = socket.send_to(&buffer[..read], source).await;
                }
            }
        }
    });
    (addr, hits, cancel)
}

async fn spawn_tcp_echo() -> (SocketAddr, Arc<AtomicUsize>, CancellationToken) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let hits = Arc::new(AtomicUsize::new(0));
    let counter = hits.clone();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                incoming = listener.accept() => {
                    let Ok((mut stream, _)) = incoming else { break };
                    counter.fetch_add(1, Ordering::SeqCst);
                    tokio::spawn(async move {
                        let mut buffer = [0u8; 4096];
                        while let Ok(read) = stream.read(&mut buffer).await {
                            if read == 0 { break; }
                            if stream.write_all(&buffer[..read]).await.is_err() { break; }
                        }
                    });
                }
            }
        }
    });
    (addr, hits, cancel)
}

fn process_fd_count() -> usize {
    std::fs::read_dir("/dev/fd")
        .map(|dir| dir.count())
        .unwrap_or(0)
}

async fn dns_udp_flow(
    socket: &Path,
    token: &str,
    flow_id: &str,
    domain: &str,
    timeout: Duration,
) -> Result<Vec<IpAddr>, String> {
    let (mut stream, reply) = open_flow(
        socket,
        token,
        meta(flow_id, TransparentTransport::Udp, "127.0.0.1", 53),
    )
    .await;
    if !reply.ok {
        return Err(format!("flow refused: {:?}", reply.error));
    }
    let query = build_query((flow_id.len() as u16).wrapping_mul(37) ^ 0x4d21, domain, 1);
    write_datagram(&mut stream, "127.0.0.1", 53, &query).await;
    let Some((_, _, payload)) = read_datagram(&mut stream, timeout).await else {
        return Err("dns timeout".to_owned());
    };
    drop(stream);
    let Some((_, rcode, addresses)) = parse_response(&payload) else {
        return Err("invalid response".to_owned());
    };
    if rcode != 0 {
        return Err(format!("rcode {rcode}"));
    }
    Ok(addresses)
}

async fn echo_udp_flow(
    socket: &Path,
    token: &str,
    flow_id: &str,
    host: &str,
    port: u16,
    payload: &[u8],
    timeout: Duration,
) -> Result<Vec<u8>, String> {
    let (mut stream, reply) = open_flow(
        socket,
        token,
        meta(flow_id, TransparentTransport::Udp, host, port),
    )
    .await;
    if !reply.ok {
        return Err(format!("flow refused: {:?}", reply.error));
    }
    write_datagram(&mut stream, host, port, payload).await;
    let Some((_, _, echoed)) = read_datagram(&mut stream, timeout).await else {
        return Err("timeout".to_owned());
    };
    drop(stream);
    if echoed != payload {
        return Err("payload mismatch".to_owned());
    }
    Ok(echoed)
}

async fn echo_tcp_flow(
    socket: &Path,
    token: &str,
    flow_id: &str,
    host: &str,
    port: u16,
    payload: &[u8],
    timeout: Duration,
) -> Result<(), String> {
    let (mut stream, reply) = open_flow(
        socket,
        token,
        meta(flow_id, TransparentTransport::Tcp, host, port),
    )
    .await;
    if !reply.ok {
        return Err(format!("flow refused: {:?}", reply.error));
    }
    stream.write_all(payload).await.map_err(|e| e.to_string())?;
    let mut echoed = vec![0u8; payload.len()];
    match tokio::time::timeout(timeout, stream.read_exact(&mut echoed)).await {
        Ok(Ok(_)) => {}
        _ => return Err("timeout".to_owned()),
    }
    drop(stream);
    if echoed != payload {
        return Err("payload mismatch".to_owned());
    }
    Ok(())
}

async fn tcp_dns_flow(
    socket: &Path,
    token: &str,
    flow_id: &str,
    frames: usize,
) -> Result<(), String> {
    let (mut stream, reply) = open_flow(
        socket,
        token,
        meta(flow_id, TransparentTransport::Tcp, "127.0.0.1", 53),
    )
    .await;
    if !reply.ok {
        return Err(format!("flow refused: {:?}", reply.error));
    }
    for index in 0..frames {
        let query = build_query(0x1000 + index as u16, "bench-cold-1.test", 1);
        let len = (query.len() as u16).to_be_bytes();
        stream.write_all(&len).await.map_err(|e| e.to_string())?;
        stream.write_all(&query).await.map_err(|e| e.to_string())?;
        let mut len_buf = [0u8; 2];
        tokio::time::timeout(Duration::from_secs(4), stream.read_exact(&mut len_buf))
            .await
            .map_err(|_| "tcp dns timeout".to_owned())?
            .map_err(|e| e.to_string())?;
        let mut body = vec![0u8; u16::from_be_bytes(len_buf) as usize];
        tokio::time::timeout(Duration::from_secs(4), stream.read_exact(&mut body))
            .await
            .map_err(|_| "tcp dns body timeout".to_owned())?
            .map_err(|e| e.to_string())?;
        if parse_response(&body).is_none() {
            return Err("invalid tcp dns response".to_owned());
        }
    }
    drop(stream);
    Ok(())
}

async fn wait_for_idle(service: &NetworkService, timeout: Duration) -> usize {
    let started = std::time::Instant::now();
    let mut active = usize::MAX;
    while started.elapsed() < timeout {
        let snapshot = service.runtime().connections();
        active = snapshot.stats.active as usize;
        if active == 0 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    active
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn udp_burst_after_dns_flows_keeps_udp_echo_reliable() {
    let _serialized = SERVICE_LOCK.lock().await;
    let dir = temp_dir("burst");
    let (dns_addr, dns_hits, dns_cancel) = spawn_dns_server().await;
    let (udp_addr, udp_hits, udp_cancel) = spawn_udp_echo().await;
    let (tcp_addr, tcp_hits, tcp_cancel) = spawn_tcp_echo().await;

    let service = open_service(&dir);
    service
        .save_profile(build_profile(dns_addr.port()))
        .await
        .unwrap();
    service.set_connected(true, true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let socket = PathBuf::from(&bridge.socket_path);
    let token = std::fs::read_to_string(&bridge.token_path).unwrap();

    let fds_before = process_fd_count();
    const ROUNDS: usize = 5;
    let mut totals = (0usize, 0usize, 0usize, 0usize, 0usize);
    let mut fds_after_tcp = 0usize;
    let mut fds_after_udp = 0usize;
    let mut concurrent_ms = 0u128;

    for round in 0..ROUNDS {
        // 20 cold DNS UDP flows (unique domains on the first round; cached on later rounds).
        let mut cold_ok = 0;
        for index in 0..20 {
            match dns_udp_flow(
                &socket,
                &token,
                &format!("r{round}-cold-{index}"),
                &format!("bench-cold-{index}.test"),
                Duration::from_secs(4),
            )
            .await
            {
                Ok(addresses) if !addresses.is_empty() => cold_ok += 1,
                other => eprintln!("round {round} cold {index} failed: {other:?}"),
            }
        }
        totals.0 += cold_ok;
        assert_eq!(cold_ok, 20, "round {round} cold DNS burst");

        // 60 cache-hit DNS UDP flows.
        let mut hot_ok = 0;
        for index in 0..60 {
            match dns_udp_flow(
                &socket,
                &token,
                &format!("r{round}-hot-{index}"),
                "bench-cold-0.test",
                Duration::from_secs(4),
            )
            .await
            {
                Ok(addresses) if !addresses.is_empty() => hot_ok += 1,
                other => eprintln!("round {round} hot {index} failed: {other:?}"),
            }
        }
        totals.1 += hot_ok;
        assert_eq!(hot_ok, 60, "round {round} cache DNS burst");

        // 40 TCP DNS frames over one TCP flow.
        tcp_dns_flow(&socket, &token, &format!("r{round}-tcp-dns"), 40)
            .await
            .expect("tcp dns frames");

        // Direct domain query to obtain a Fake-IP for TCP echo.
        let fake = dns_udp_flow(
            &socket,
            &token,
            &format!("r{round}-direct-test"),
            "direct.test",
            Duration::from_secs(4),
        )
        .await
        .expect("direct.test query");
        let fake_ip = fake.first().expect("fake ip").to_string();
        assert!(
            fake_ip.starts_with("198.18."),
            "expected fake ip, got {fake_ip}"
        );

        // 20 TCP echo flows through the Fake-IP to the echo server.
        let mut tcp_ok = 0;
        for index in 0..20 {
            let payload = format!("r{round}-tcp-{index}");
            match echo_tcp_flow(
                &socket,
                &token,
                &format!("r{round}-tcp-echo-{index}"),
                &fake_ip,
                tcp_addr.port(),
                payload.as_bytes(),
                Duration::from_secs(4),
            )
            .await
            {
                Ok(()) => tcp_ok += 1,
                Err(error) => eprintln!("round {round} tcp echo {index} failed: {error}"),
            }
        }
        totals.2 += tcp_ok;
        assert_eq!(tcp_ok, 20, "round {round} TCP echo after DNS burst");
        fds_after_tcp = process_fd_count();

        // 20 UDP echo flows to the direct echo address (the R9.2 failing check).
        let mut udp_ok = 0;
        let mut udp_errors = Vec::new();
        for index in 0..20 {
            let payload = format!("r{round}-udp-{index}");
            match echo_udp_flow(
                &socket,
                &token,
                &format!("r{round}-udp-echo-{index}"),
                "127.0.0.1",
                udp_addr.port(),
                payload.as_bytes(),
                Duration::from_secs(4),
            )
            .await
            {
                Ok(_) => udp_ok += 1,
                Err(error) => {
                    eprintln!("round {round} udp echo {index} failed: {error}");
                    udp_errors.push(error);
                }
            }
        }
        totals.3 += udp_ok;
        fds_after_udp = process_fd_count();
        assert_eq!(
            udp_ok, 20,
            "round {round} UDP echo after DNS burst failed: {udp_ok}/20 errors={udp_errors:?}"
        );

        // 32 concurrent DNS queries still work.
        let started = std::time::Instant::now();
        let mut handles = Vec::new();
        for index in 0..32 {
            let socket = socket.clone();
            let token = token.clone();
            handles.push(tokio::spawn(async move {
                dns_udp_flow(
                    &socket,
                    &token,
                    &format!("r{round}-conc-{index}"),
                    &format!("bench-conc-{index}.test"),
                    Duration::from_secs(8),
                )
                .await
            }));
        }
        let mut conc_ok = 0;
        for handle in handles {
            match handle.await.unwrap() {
                Ok(addresses) if !addresses.is_empty() => conc_ok += 1,
                other => eprintln!("round {round} concurrent failed: {other:?}"),
            }
        }
        totals.4 += conc_ok;
        assert_eq!(conc_ok, 32, "round {round} 32 concurrent DNS queries");
        concurrent_ms += started.elapsed().as_millis();
    }

    // Wait for in-flight flows to finish and settle.
    let active = wait_for_idle(&service, Duration::from_secs(10)).await;
    tokio::time::sleep(Duration::from_millis(500)).await;
    let snapshot = service.runtime().connections();
    let fds_after = process_fd_count();
    eprintln!(
        "burst summary: rounds={ROUNDS} cold={}/{} hot={}/{} tcp={}/{} udp={}/{} conc={}/{} total_conc_ms={concurrent_ms} \
         fds before={fds_before} after_tcp={fds_after_tcp} after_udp={fds_after_udp} after={fds_after} \
         active={active} total={} dns_upstream_hits={} udp_echo_hits={} tcp_echo_hits={}",
        totals.0,
        ROUNDS * 20,
        totals.1,
        ROUNDS * 60,
        totals.2,
        ROUNDS * 20,
        totals.3,
        ROUNDS * 20,
        totals.4,
        ROUNDS * 32,
        snapshot.stats.total_connections,
        dns_hits.load(Ordering::SeqCst),
        udp_hits.load(Ordering::SeqCst),
        tcp_hits.load(Ordering::SeqCst),
    );
    assert_eq!(
        active, 0,
        "transparent UDP/TCP sessions must return to idle"
    );
    assert!(
        snapshot.stats.active <= 4,
        "unexpected lingering active connections: {}",
        snapshot.stats.active
    );
    assert!(
        fds_after <= fds_before + 8,
        "FDs grew: before={fds_before} after={fds_after}"
    );

    dns_cancel.cancel();
    udp_cancel.cancel();
    tcp_cancel.cancel();
    tokio::time::sleep(Duration::from_millis(50)).await;
    service.set_connected(false, false).await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// R9.2's benchmark used one controlled DNS IP (10.9.9.107) for all `.test`
/// domains and then sent raw UDP to that same IP. This test proves the 5/20
/// "success" pattern is evidence TTL expiry after fail-closed ambiguity, not
/// resource exhaustion: ambiguous targets are refused while evidence is live,
/// and become reachable again only after the evidence TTL expires.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shared_ip_ambiguity_fails_closed_until_evidence_ttl_expires() {
    let _serialized = SERVICE_LOCK.lock().await;
    // Custom short-TTL DNS server: every `.test` A query answers 127.0.0.1
    // with TTL=1s, mimicking the R9.2 controlled DNS mapping one IP to many
    // test domains.
    let socket = UdpSocket::bind("127.0.0.1:0").await.unwrap();
    let dns_addr = socket.local_addr().unwrap();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    tokio::spawn(async move {
        let mut buf = [0u8; 4096];
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                received = socket.recv_from(&mut buf) => {
                    let Ok((read, peer)) = received else { break };
                    let query = &buf[..read];
                    if query.len() < 12 { continue; }
                    let Some((name, qend)) = parse_qname(query, 12) else { continue };
                    if qend + 4 > query.len() { continue; }
                    let qtype = u16::from_be_bytes([query[qend], query[qend + 1]]);
                    let question = &query[12..qend + 4];
                    let lower = name.to_ascii_lowercase();
                    let mut resp = Vec::new();
                    resp.extend_from_slice(&query[0..2]);
                    resp.extend_from_slice(&0x8180u16.to_be_bytes());
                    resp.extend_from_slice(&1u16.to_be_bytes());
                    if lower.ends_with(".test") && qtype == 1 {
                        resp.extend_from_slice(&1u16.to_be_bytes());
                    } else {
                        resp.extend_from_slice(&0u16.to_be_bytes());
                    }
                    resp.extend_from_slice(&0u16.to_be_bytes());
                    resp.extend_from_slice(&0u16.to_be_bytes());
                    resp.extend_from_slice(question);
                    if lower.ends_with(".test") && qtype == 1 {
                        resp.extend_from_slice(&[0xC0, 0x0C]);
                        resp.extend_from_slice(&1u16.to_be_bytes());
                        resp.extend_from_slice(&1u16.to_be_bytes());
                        resp.extend_from_slice(&1u32.to_be_bytes()); // TTL = 1s
                        resp.extend_from_slice(&4u16.to_be_bytes());
                        resp.extend_from_slice(&[127, 0, 0, 1]);
                    }
                    let _ = socket.send_to(&resp, peer).await;
                }
            }
        }
    });

    let (udp_addr, _udp_hits, udp_cancel) = spawn_udp_echo().await;
    let dir = temp_dir("ambig");
    let service = open_service(&dir);
    // Real-IP evidence is required for raw-IP ambiguity; Fake-IP attribution
    // is covered by the dedicated DNS matrix. Give the two ambiguous domains
    // conflicting routes: uniform routes are allowed by attribution, while
    // conflicting routes must fail closed.
    let mut ambiguous_profile = build_profile(dns_addr.port());
    ambiguous_profile.dns.fake_ip = false;
    ambiguous_profile.nodes.push(ProxyNode {
        id: "node_alt".to_owned(),
        label: "alt".to_owned(),
        protocol: ProxyProtocol::Socks5,
        host: "127.0.0.1".to_owned(),
        port: 9,
        method: None,
        secret_ref: None,
        tls_sni: None,
        tls_insecure: false,
        credential_fingerprint: None,
        enabled: true,
        favorite: false,
        tags: Vec::new(),
        subscription_id: None,
        source: "manual".to_owned(),
        created_at_ms: 0,
        updated_at_ms: 0,
    });
    ambiguous_profile.rules.push(Rule {
        id: "ambig_b_alt".to_owned(),
        kind: RuleKind::DomainSuffix,
        value: "ambig-b.test".to_owned(),
        target: Target::Outbound {
            id: "node_alt".to_owned(),
        },
        no_resolve: false,
        enabled: true,
    });
    service.save_profile(ambiguous_profile).await.unwrap();
    service.set_connected(true, true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let path = PathBuf::from(&bridge.socket_path);
    let token = std::fs::read_to_string(&bridge.token_path).unwrap();

    // Two different domains resolving to the same real IP create ambiguity.
    assert!(dns_udp_flow(
        &path,
        &token,
        "amb-a",
        "ambig-a.test",
        Duration::from_secs(2)
    )
    .await
    .is_ok());
    assert!(dns_udp_flow(
        &path,
        &token,
        "amb-b",
        "ambig-b.test",
        Duration::from_secs(2)
    )
    .await
    .is_ok());

    // While evidence is live, the raw IP target is refused fail-closed.
    let refused = echo_udp_flow(
        &path,
        &token,
        "amb-echo-1",
        "127.0.0.1",
        udp_addr.port(),
        b"ambiguous",
        Duration::from_secs(1),
    )
    .await;
    match refused {
        Err(error) => assert!(
            error.contains("domain_ambiguous"),
            "unexpected error: {error}"
        ),
        Ok(_) => panic!("ambiguous raw IP must fail closed while evidence is live"),
    }

    // After the 1s evidence TTL expires the same raw IP target is Unknown and
    // becomes reachable again — the exact 60s-TTL pattern behind R9.2's
    // "5/20 success after 15x4s timeouts".
    tokio::time::sleep(Duration::from_millis(1200)).await;
    echo_udp_flow(
        &path,
        &token,
        "amb-echo-2",
        "127.0.0.1",
        udp_addr.port(),
        b"expired",
        Duration::from_secs(2),
    )
    .await
    .expect("target should be reachable after evidence TTL expiry");

    udp_cancel.cancel();
    cancel.cancel();
    tokio::time::sleep(Duration::from_millis(50)).await;
    service.set_connected(false, false).await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Resource-bounds contract: even unmanaged transparent flows share a global
/// in-flight budget, so a burst of held-open short-lived DNS flows cannot grow
/// file descriptors without bound; closing them releases the budget promptly.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn transparent_flows_are_globally_bounded_and_release_on_close() {
    let _serialized = SERVICE_LOCK.lock().await;
    let limit = meshvia_gateway::transparent::MAX_TRANSPARENT_FLOWS;
    let (dns_addr, _dns_hits, dns_cancel) = spawn_dns_server().await;
    let (udp_addr, _udp_hits, udp_cancel) = spawn_udp_echo().await;
    let dir = temp_dir("bounds");
    let service = open_service(&dir);
    service
        .save_profile(build_profile(dns_addr.port()))
        .await
        .unwrap();
    service.set_connected(true, true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let path = PathBuf::from(&bridge.socket_path);
    let token = std::fs::read_to_string(&bridge.token_path).unwrap();

    let fds_before = process_fd_count();
    let mut held = Vec::with_capacity(limit);
    for index in 0..limit {
        let flow_id = format!("held-{index}");
        // Keep the bridge connection open after the DNS exchange, simulating
        // an extension that has not yet observed the app closing its socket.
        let (mut stream, reply) = open_flow(
            &path,
            &token,
            meta(&flow_id, TransparentTransport::Udp, "127.0.0.1", 53),
        )
        .await;
        assert!(reply.ok, "held flow {index} refused: {:?}", reply.error);
        let query = build_query((index as u16).wrapping_add(1), "bench-cold-0.test", 1);
        write_datagram(&mut stream, "127.0.0.1", 53, &query).await;
        let datagram = read_datagram(&mut stream, Duration::from_secs(2)).await;
        assert!(datagram.is_some(), "held flow {index} got no DNS reply");
        held.push(stream);
    }
    let fds_held = process_fd_count();
    assert!(
        fds_held >= fds_before + limit,
        "expected held flows to consume descriptors"
    );
    assert_eq!(service.runtime().connections().stats.active, limit as u64);

    // The (limit + 1)-th transparent flow must fail closed, not exhaust FDs.
    let refused = echo_udp_flow(
        &path,
        &token,
        "over-limit",
        "127.0.0.1",
        udp_addr.port(),
        b"over-limit",
        Duration::from_secs(2),
    )
    .await;
    match refused {
        Err(error) => assert!(
            error.contains("max_connections"),
            "expected max_connections rejection, got: {error}"
        ),
        Ok(_) => panic!("flow beyond the global transparent budget must be refused"),
    }

    // Releasing the held flows returns the budget and descriptors.
    drop(held);
    let active = wait_for_idle(&service, Duration::from_secs(10)).await;
    assert_eq!(
        active, 0,
        "held flows must clean up after their IPC sockets close"
    );
    tokio::time::sleep(Duration::from_millis(200)).await;
    let fds_after = process_fd_count();
    assert!(
        fds_after <= fds_before + 16,
        "FDs after release: before={fds_before} held={fds_held} after={fds_after}"
    );

    // New flows work again once budget is returned.
    echo_udp_flow(
        &path,
        &token,
        "after-release",
        "127.0.0.1",
        udp_addr.port(),
        b"after-release",
        Duration::from_secs(2),
    )
    .await
    .expect("flow after release should succeed");

    udp_cancel.cancel();
    dns_cancel.cancel();
    tokio::time::sleep(Duration::from_millis(50)).await;
    service.set_connected(false, false).await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Fake-IP stop lifecycle: turning the transparent proxy off clears the active
/// mappings and persisted state; after re-enabling, an old Fake-IP reference
/// is refused as unmapped (never dialed as a real address).
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disabling_transparent_proxy_clears_fake_ip_state_and_old_fake_ip_fails_closed() {
    let _serialized = SERVICE_LOCK.lock().await;
    let (dns_addr, _dns_hits, dns_cancel) = spawn_dns_server().await;
    let (udp_addr, udp_hits, udp_cancel) = spawn_udp_echo().await;
    let dir = temp_dir("fakestop");
    let service = open_service(&dir);
    service
        .save_profile(build_profile(dns_addr.port()))
        .await
        .unwrap();
    service.set_connected(true, true).await.unwrap();
    service.set_transparent_enabled(true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let path = PathBuf::from(&bridge.socket_path);
    let token = std::fs::read_to_string(&bridge.token_path).unwrap();

    let fake = dns_udp_flow(
        &path,
        &token,
        "fake-stop-a",
        "direct.test",
        Duration::from_secs(3),
    )
    .await
    .expect("direct.test query");
    let fake_ip = fake.first().expect("fake ip").to_string();
    assert!(fake_ip.starts_with("198.18."));

    let state_path = dir.join("dns-fake-ip-state.json");
    let state = std::fs::read_to_string(&state_path).expect("fake-ip state file");
    let parsed: serde_json::Value = serde_json::from_str(&state).unwrap();
    assert!(!parsed["entries"].as_array().unwrap().is_empty());

    // Explicit stop clears in-memory and persisted mappings.
    service.set_transparent_enabled(false).await.unwrap();
    let state = std::fs::read_to_string(&state_path).unwrap();
    let parsed: serde_json::Value = serde_json::from_str(&state).unwrap();
    assert!(
        parsed["entries"].as_array().unwrap().is_empty(),
        "fake-ip state must be cleared when the transparent proxy stops"
    );

    // Re-enabling starts a fresh bridge where the stale Fake-IP is unmapped.
    service.set_transparent_enabled(true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let path = PathBuf::from(&bridge.socket_path);
    let token = std::fs::read_to_string(&bridge.token_path).unwrap();
    let result = echo_udp_flow(
        &path,
        &token,
        "stale-fake",
        &fake_ip,
        udp_addr.port(),
        b"stale",
        Duration::from_secs(2),
    )
    .await;
    match result {
        Err(error) => assert!(
            error.contains("fake_ip_unmapped"),
            "expected fail-closed fake_ip_unmapped, got: {error}"
        ),
        Ok(_) => panic!("stale Fake-IP must not be dialed"),
    }
    assert_eq!(
        udp_hits.load(Ordering::SeqCst),
        0,
        "stale Fake-IP must not egress"
    );

    udp_cancel.cancel();
    dns_cancel.cancel();
    tokio::time::sleep(Duration::from_millis(50)).await;
    service.set_connected(false, false).await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// UDP session lifecycle: user-initiated disconnect cancels the in-flight UDP
/// session, closes the bridge stream and releases the active connection record
/// so a later flow can be admitted normally.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn udp_flow_manual_disconnect_closes_session_and_releases_resources() {
    let _serialized = SERVICE_LOCK.lock().await;
    let (dns_addr, _dns_hits, dns_cancel) = spawn_dns_server().await;
    let (udp_addr, udp_hits, udp_cancel) = spawn_udp_echo().await;
    let dir = temp_dir("disconnect");
    let service = open_service(&dir);
    service
        .save_profile(build_profile(dns_addr.port()))
        .await
        .unwrap();
    service.set_connected(true, true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let path = PathBuf::from(&bridge.socket_path);
    let token = std::fs::read_to_string(&bridge.token_path).unwrap();

    let (mut stream, reply) = open_flow(
        &path,
        &token,
        meta(
            "udp-disconnect",
            TransparentTransport::Udp,
            "127.0.0.1",
            udp_addr.port(),
        ),
    )
    .await;
    assert!(reply.ok, "{:?}", reply.error);
    let connection_id = reply.connection_id.expect("connection id");
    write_datagram(
        &mut stream,
        "127.0.0.1",
        udp_addr.port(),
        b"before-disconnect",
    )
    .await;
    let first = read_datagram(&mut stream, Duration::from_secs(2)).await;
    assert_eq!(first.expect("echo").2, b"before-disconnect");
    assert!(service.runtime().connections().stats.active >= 1);
    assert_eq!(udp_hits.load(Ordering::SeqCst), 1);

    assert!(service.runtime().disconnect_connection(connection_id));
    let mut sink = [0u8; 16];
    let read = tokio::time::timeout(Duration::from_secs(2), stream.read(&mut sink))
        .await
        .expect("disconnect must close the bridge stream")
        .unwrap_or(0);
    assert_eq!(
        read, 0,
        "bridge stream should reach EOF after user disconnect"
    );

    let active = wait_for_idle(&service, Duration::from_secs(5)).await;
    assert_eq!(active, 0);
    let snapshot = service.runtime().connections();
    let record = snapshot
        .connections
        .iter()
        .find(|conn| conn.id == connection_id)
        .expect("connection record");
    assert_eq!(
        record.status,
        meshvia_gateway::connections::ConnectionStatus::Closed
    );
    assert_eq!(record.detail.as_deref(), Some("已由用户断开"));

    // New UDP flows are admitted normally afterwards.
    echo_udp_flow(
        &path,
        &token,
        "udp-after-disconnect",
        "127.0.0.1",
        udp_addr.port(),
        b"after-disconnect",
        Duration::from_secs(2),
    )
    .await
    .expect("flow after manual disconnect should succeed");
    assert_eq!(udp_hits.load(Ordering::SeqCst), 2);

    udp_cancel.cancel();
    dns_cancel.cancel();
    tokio::time::sleep(Duration::from_millis(50)).await;
    service.set_connected(false, false).await.unwrap();
    let _ = std::fs::remove_dir_all(&dir);
}

/// Fake-IP stop recovery: after a normal stop the old address stays
/// quarantined in persisted state, so re-enabling (including after a service
/// restart) allocates a fresh address for the same domain and stale references
/// still fail closed.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disabling_transparent_proxy_quarantines_old_fake_ip_across_restart() {
    let _serialized = SERVICE_LOCK.lock().await;
    let (dns_addr, _dns_hits, dns_cancel) = spawn_dns_server().await;
    let (udp_addr, udp_hits, udp_cancel) = spawn_udp_echo().await;
    let dir = temp_dir("fakequarantine");
    let service = open_service(&dir);
    service
        .save_profile(build_profile(dns_addr.port()))
        .await
        .unwrap();
    service.set_connected(true, true).await.unwrap();
    service.set_transparent_enabled(true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let path = PathBuf::from(&bridge.socket_path);
    let token = std::fs::read_to_string(&bridge.token_path).unwrap();

    let first = dns_udp_flow(
        &path,
        &token,
        "quarantine-a",
        "fake-stop-q.test",
        Duration::from_secs(3),
    )
    .await
    .expect("query before stop");
    let first_ip = first.first().expect("fake ip").to_string();
    assert!(first_ip.starts_with("198.18."));

    service.set_transparent_enabled(false).await.unwrap();
    let state_path = dir.join("dns-fake-ip-state.json");
    let parsed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert!(parsed["entries"].as_array().unwrap().is_empty());
    assert!(
        parsed["released"]
            .as_array()
            .is_some_and(|items| items.iter().any(|item| item["address"] == first_ip)),
        "stopped Fake-IP must be persisted in quarantine"
    );

    // Re-enable: same domain receives a different Fake-IP while the old
    // address stays unmapped and fails closed.
    service.set_transparent_enabled(true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let path = PathBuf::from(&bridge.socket_path);
    let token = std::fs::read_to_string(&bridge.token_path).unwrap();
    let second = dns_udp_flow(
        &path,
        &token,
        "quarantine-b",
        "fake-stop-q.test",
        Duration::from_secs(3),
    )
    .await
    .expect("query after re-enable");
    let second_ip = second.first().expect("fake ip").to_string();
    assert_ne!(
        second_ip, first_ip,
        "old Fake-IP must not be reassigned immediately after stop"
    );
    let stale = echo_udp_flow(
        &path,
        &token,
        "quarantine-stale",
        &first_ip,
        udp_addr.port(),
        b"stale-quarantine",
        Duration::from_secs(2),
    )
    .await;
    assert!(
        matches!(stale, Err(ref error) if error.contains("fake_ip_unmapped")),
        "stale Fake-IP must fail closed, got: {stale:?}"
    );
    assert_eq!(udp_hits.load(Ordering::SeqCst), 0);

    // Stop, restart the service against the same state directory, and enable
    // again: the quarantine survives persistence and still blocks the old IP.
    service.set_transparent_enabled(false).await.unwrap();
    service.set_connected(false, false).await.unwrap();
    drop(service);
    let restarted = open_service(&dir);
    restarted.set_connected(true, true).await.unwrap();
    restarted.set_transparent_enabled(true).await.unwrap();
    let bridge = restarted.start_transparent_bridge().await.unwrap();
    let path = PathBuf::from(&bridge.socket_path);
    let token = std::fs::read_to_string(&bridge.token_path).unwrap();
    let third = dns_udp_flow(
        &path,
        &token,
        "quarantine-c",
        "fake-stop-q.test",
        Duration::from_secs(3),
    )
    .await
    .expect("query after restart");
    let third_ip = third.first().expect("fake ip").to_string();
    assert_ne!(third_ip, first_ip);
    assert_ne!(third_ip, second_ip);

    restarted.set_transparent_enabled(false).await.unwrap();
    restarted.set_connected(false, false).await.unwrap();
    udp_cancel.cancel();
    dns_cancel.cancel();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Normal stop must drain/cancel active TCP and UDP sessions, release their
/// connection records and remove the IPC socket/token without uninstalling
/// or touching the system extension.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn disabling_transparent_proxy_drains_active_sessions_and_bridge_state() {
    let _serialized = SERVICE_LOCK.lock().await;
    let (dns_addr, _dns_hits, dns_cancel) = spawn_dns_server().await;
    let (udp_addr, udp_hits, udp_cancel) = spawn_udp_echo().await;
    let (tcp_addr, _tcp_hits, tcp_cancel) = spawn_tcp_echo().await;
    let dir = temp_dir("stopdrain");
    let service = open_service(&dir);
    service
        .save_profile(build_profile(dns_addr.port()))
        .await
        .unwrap();
    service.set_connected(true, true).await.unwrap();
    service.set_transparent_enabled(true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let path = PathBuf::from(&bridge.socket_path);
    let token = std::fs::read_to_string(&bridge.token_path).unwrap();

    let (mut tcp_stream, tcp_reply) = open_flow(
        &path,
        &token,
        meta(
            "stop-tcp",
            TransparentTransport::Tcp,
            "127.0.0.1",
            tcp_addr.port(),
        ),
    )
    .await;
    assert!(tcp_reply.ok, "{:?}", tcp_reply.error);
    tcp_stream.write_all(b"before-stop").await.unwrap();
    let mut echo = [0u8; 11];
    tcp_stream.read_exact(&mut echo).await.unwrap();
    assert_eq!(&echo, b"before-stop");

    let (mut udp_stream, udp_reply) = open_flow(
        &path,
        &token,
        meta(
            "stop-udp",
            TransparentTransport::Udp,
            "127.0.0.1",
            udp_addr.port(),
        ),
    )
    .await;
    assert!(udp_reply.ok, "{:?}", udp_reply.error);
    write_datagram(
        &mut udp_stream,
        "127.0.0.1",
        udp_addr.port(),
        b"before-stop",
    )
    .await;
    let echoed = read_datagram(&mut udp_stream, Duration::from_secs(2)).await;
    assert_eq!(echoed.expect("udp echo").2, b"before-stop");
    assert_eq!(udp_hits.load(Ordering::SeqCst), 1);

    service.set_transparent_enabled(false).await.unwrap();

    let mut sink = [0u8; 16];
    let tcp_eof = tokio::time::timeout(Duration::from_secs(2), tcp_stream.read(&mut sink))
        .await
        .expect("tcp stop must close stream")
        .unwrap_or(0);
    assert_eq!(tcp_eof, 0);
    let udp_eof = tokio::time::timeout(Duration::from_secs(2), udp_stream.read(&mut sink))
        .await
        .expect("udp stop must close stream")
        .unwrap_or(0);
    assert_eq!(udp_eof, 0);

    let active = wait_for_idle(&service, Duration::from_secs(5)).await;
    assert_eq!(active, 0, "active sessions must be reclaimed after stop");
    assert!(
        !std::path::Path::new(&bridge.socket_path).exists(),
        "IPC socket must be removed after stop"
    );
    assert!(
        !std::path::Path::new(&bridge.token_path).exists(),
        "IPC token must be removed after stop"
    );

    service.set_connected(false, false).await.unwrap();
    udp_cancel.cancel();
    tcp_cancel.cancel();
    dns_cancel.cancel();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// STOP_REQUESTED / STOP_NEW_MAPPINGS: once stopping begins, new DNS queries
/// over an existing bridge must fail closed with SERVFAIL instead of handing
/// out new Fake-IP mappings; full stop invalidates persisted mappings and a
/// later enable resumes normal allocation.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn transparent_stop_gate_blocks_new_fake_ip_queries_until_reenabled() {
    let _serialized = SERVICE_LOCK.lock().await;
    let (dns_addr, dns_hits, dns_cancel) = spawn_dns_server().await;
    let (_udp_addr, _udp_hits, udp_cancel) = spawn_udp_echo().await;
    let dir = temp_dir("stopgate");
    let service = open_service(&dir);
    service
        .save_profile(build_profile(dns_addr.port()))
        .await
        .unwrap();
    service.set_connected(true, true).await.unwrap();
    service.set_transparent_enabled(true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let path = PathBuf::from(&bridge.socket_path);
    let token = std::fs::read_to_string(&bridge.token_path).unwrap();

    let before = dns_udp_flow(
        &path,
        &token,
        "gate-before",
        "gate-before.test",
        Duration::from_secs(3),
    )
    .await
    .expect("query before stop");
    assert_eq!(before.len(), 1);
    let hits_before_stop = dns_hits.load(Ordering::SeqCst);

    service.begin_transparent_stop().await.unwrap();

    // Sending another DNS query over the still-present bridge must return a
    // non-zero rcode (SERVFAIL) without consulting upstream or allocating.
    let (mut stream, reply) = open_flow(
        &path,
        &token,
        meta("gate-during", TransparentTransport::Udp, "127.0.0.1", 53),
    )
    .await;
    assert!(reply.ok, "{:?}", reply.error);
    let query = build_query(0x5151, "gate-during.test", 1);
    write_datagram(&mut stream, "127.0.0.1", 53, &query).await;
    let response = read_datagram(&mut stream, Duration::from_secs(2))
        .await
        .expect("response during stop")
        .2;
    let (_, rcode, addresses) = parse_response(&response).expect("parse response");
    assert_eq!(
        rcode, 2,
        "stopping DNS ingress must fail closed with SERVFAIL"
    );
    assert!(addresses.is_empty());
    assert_eq!(
        dns_hits.load(Ordering::SeqCst),
        hits_before_stop,
        "stopping DNS ingress must not forward new queries upstream"
    );
    let state_path = dir.join("dns-fake-ip-state.json");
    let parsed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert!(
        !parsed["entries"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item["domain"] == "gate-during.test"),
        "no new Fake-IP may be allocated during stop"
    );

    service.set_transparent_enabled(false).await.unwrap();
    let parsed: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&state_path).unwrap()).unwrap();
    assert!(parsed["entries"].as_array().unwrap().is_empty());

    // Re-enable resumes the ingress for normal queries.
    service.set_transparent_enabled(true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let path = PathBuf::from(&bridge.socket_path);
    let token = std::fs::read_to_string(&bridge.token_path).unwrap();
    let after = dns_udp_flow(
        &path,
        &token,
        "gate-after",
        "gate-after.test",
        Duration::from_secs(3),
    )
    .await
    .expect("query after re-enable");
    assert_eq!(after.len(), 1);

    service.set_transparent_enabled(false).await.unwrap();
    service.set_connected(false, false).await.unwrap();
    udp_cancel.cancel();
    dns_cancel.cancel();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Repeated transparent stop/enable cycles must clean IPC files, leave no
/// active sessions and never recycle any previously issued Fake-IP to the
/// same domain.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn repeated_transparent_stop_enable_cycles_keep_quarantine_and_clean_bridge() {
    let _serialized = SERVICE_LOCK.lock().await;
    let (dns_addr, _dns_hits, dns_cancel) = spawn_dns_server().await;
    let (_udp_addr, _udp_hits, udp_cancel) = spawn_udp_echo().await;
    let dir = temp_dir("stopcycles");
    let service = open_service(&dir);
    service
        .save_profile(build_profile(dns_addr.port()))
        .await
        .unwrap();
    service.set_connected(true, true).await.unwrap();
    service.set_transparent_enabled(true).await.unwrap();

    let mut issued: Vec<String> = Vec::new();
    for round in 0..5usize {
        let bridge = service.start_transparent_bridge().await.unwrap();
        let path = PathBuf::from(&bridge.socket_path);
        let token = std::fs::read_to_string(&bridge.token_path).unwrap();
        let answer = dns_udp_flow(
            &path,
            &token,
            &format!("cycle-{round}"),
            "cycle-fake.test",
            Duration::from_secs(3),
        )
        .await
        .expect("query during cycle");
        let ip = answer.first().expect("fake ip").to_string();
        assert!(
            !issued.contains(&ip),
            "round {round} reused a previously issued Fake-IP {ip}"
        );
        issued.push(ip);
        assert!(
            service
                .transparent_status()
                .await
                .unwrap()
                .connected_clients
                <= 1,
            "client count must stay bounded"
        );

        service.set_transparent_enabled(false).await.unwrap();
        assert_eq!(wait_for_idle(&service, Duration::from_secs(5)).await, 0);
        assert!(!std::path::Path::new(&bridge.socket_path).exists());
        assert!(!std::path::Path::new(&bridge.token_path).exists());
        let parsed: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(dir.join("dns-fake-ip-state.json")).unwrap(),
        )
        .unwrap();
        assert!(parsed["entries"].as_array().unwrap().is_empty());

        if round != 4 {
            service.set_transparent_enabled(true).await.unwrap();
        }
    }

    service.set_connected(false, false).await.unwrap();
    udp_cancel.cancel();
    dns_cancel.cancel();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _ = std::fs::remove_dir_all(&dir);
}

/// Gateway disconnect/reconnect while transparent intent remains enabled keeps
/// the active Fake-IP mapping available (restart recovery) instead of treating
/// the live mapping as a stop.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn gateway_reconnect_restores_active_fake_ip_mapping() {
    let _serialized = SERVICE_LOCK.lock().await;
    let (dns_addr, _dns_hits, dns_cancel) = spawn_dns_server().await;
    let (_udp_addr, _udp_hits, udp_cancel) = spawn_udp_echo().await;
    let dir = temp_dir("reconnect");
    let service = open_service(&dir);
    service
        .save_profile(build_profile(dns_addr.port()))
        .await
        .unwrap();
    service.set_connected(true, true).await.unwrap();
    service.set_transparent_enabled(true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let path = PathBuf::from(&bridge.socket_path);
    let token = std::fs::read_to_string(&bridge.token_path).unwrap();
    let before = dns_udp_flow(
        &path,
        &token,
        "reconnect-before",
        "reconnect.test",
        Duration::from_secs(3),
    )
    .await
    .expect("query before disconnect");
    let first_ip = before.first().expect("fake ip").to_string();

    service.set_connected(false, false).await.unwrap();
    assert!(!std::path::Path::new(&bridge.socket_path).exists());
    let persisted: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join("dns-fake-ip-state.json")).unwrap())
            .unwrap();
    assert!(persisted["entries"]
        .as_array()
        .unwrap()
        .iter()
        .any(|item| item["address"] == first_ip));

    service.set_connected(true, true).await.unwrap();
    let bridge = service.start_transparent_bridge().await.unwrap();
    let path = PathBuf::from(&bridge.socket_path);
    let token = std::fs::read_to_string(&bridge.token_path).unwrap();
    let after = dns_udp_flow(
        &path,
        &token,
        "reconnect-after",
        "reconnect.test",
        Duration::from_secs(3),
    )
    .await
    .expect("query after reconnect");
    assert_eq!(
        after.first().expect("fake ip").to_string(),
        first_ip,
        "active mapping must survive a gateway reconnect"
    );

    service.set_transparent_enabled(false).await.unwrap();
    service.set_connected(false, false).await.unwrap();
    udp_cancel.cancel();
    dns_cancel.cancel();
    tokio::time::sleep(Duration::from_millis(50)).await;
    let _ = std::fs::remove_dir_all(&dir);
}
