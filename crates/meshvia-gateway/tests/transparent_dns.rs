//! Integration tests for the transparent DNS ingress, domain attribution and
//! shared-IP safety. Real local sockets and the actual gateway runtime are
//! used; the upstream DNS answers are deterministic in-process responses.

use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use async_trait::async_trait;
use meshvia_gateway::connections::ConnectionStatus;
use meshvia_gateway::dns_ingress::{AmbiguousDomainPolicy, GatewayDnsConfig};
use meshvia_gateway::dns_wire::{build_question_response, parse_query};
use meshvia_gateway::domain::FakeIpPool;
use meshvia_gateway::inbound::{DnsRecordResult, HostResolver};
use meshvia_gateway::policy::{GatewayMode, GatewayRuleConfig, GatewayRuleKind, RuleTarget};
use meshvia_gateway::proxy::ProxyTarget;
use meshvia_gateway::runtime::{
    AppIngressPolicy, GatewayAppIngressConfig, GatewayConfig, GatewayOptions,
    GatewayOutboundConfig, GatewayOutboundKind, GatewayRuntime, GatewayState, SecretResolver,
};
use meshvia_gateway::snapshot::ProxyEndpoint;
use meshvia_gateway::transparent::{
    decode_datagram_frame, encode_datagram_frame, read_json_line, TransparentDecisionKind,
    TransparentFlowReply, TransparentIdentity,
};
use meshvia_types::{ErrorCode, MeshError};
use tokio::io::{AsyncReadExt, AsyncWriteExt, DuplexStream};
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

type DnsCall = (String, u16, Option<SocketAddr>, bool);

#[derive(Default)]
struct TestResolver {
    records: Mutex<HashMap<String, DnsRecordResult>>,
    local: Mutex<Vec<String>>,
    resolve_calls: AtomicUsize,
    resolve_dns_calls: Mutex<Vec<DnsCall>>,
    forward_calls: AtomicUsize,
    dns_calls: AtomicUsize,
}

impl TestResolver {
    fn record(&self, host: &str, rcode: u8, addresses: &[&str], cnames: &[&str], ttl: u32) {
        self.records.lock().unwrap().insert(
            host.to_owned(),
            DnsRecordResult {
                rcode,
                addresses: addresses
                    .iter()
                    .map(|value| value.parse::<IpAddr>().unwrap())
                    .collect(),
                cname_chain: cnames.iter().map(|value| (*value).to_owned()).collect(),
                ttl_seconds: ttl,
                cached: false,
            },
        );
    }

    fn mark_local(&self, host: &str) {
        self.local.lock().unwrap().push(host.to_owned());
    }

    fn dns_calls(&self) -> usize {
        self.dns_calls.load(Ordering::SeqCst)
    }
}

#[async_trait]
impl HostResolver for TestResolver {
    async fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, MeshError> {
        if let Ok(address) = host.parse::<IpAddr>() {
            return Ok(vec![address]);
        }
        self.resolve_calls.fetch_add(1, Ordering::SeqCst);
        match self.records.lock().unwrap().get(host) {
            Some(record) if record.rcode == 0 && !record.addresses.is_empty() => {
                Ok(record.addresses.clone())
            }
            _ => Err(MeshError::with_context(
                ErrorCode::DnsResolutionFailed,
                "test resolver has no address",
            )),
        }
    }

    async fn resolve_dns(
        &self,
        host: &str,
        qtype: u16,
        upstream_hint: Option<SocketAddr>,
        prefer_tcp: bool,
    ) -> Result<DnsRecordResult, MeshError> {
        self.dns_calls.fetch_add(1, Ordering::SeqCst);
        self.resolve_dns_calls.lock().unwrap().push((
            host.to_owned(),
            qtype,
            upstream_hint,
            prefer_tcp,
        ));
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
        self.forward_calls.fetch_add(1, Ordering::SeqCst);
        let question = parse_query(query).map_err(|_| {
            MeshError::with_context(ErrorCode::DnsResolutionFailed, "invalid test query")
        })?;
        Ok(build_question_response(&question, 0, &[], false))
    }

    fn is_local_domain(&self, host: &str) -> bool {
        self.local.lock().unwrap().iter().any(|item| item == host)
    }
}

struct Backend {
    addr: SocketAddr,
    accepted: Arc<AtomicUsize>,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Backend {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

async fn spawn_echo() -> Backend {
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
                        let mut buffer = [0u8; 8192];
                        while let Ok(read) = stream.read(&mut buffer).await {
                            if read == 0 { break; }
                            if stream.write_all(&buffer[..read]).await.is_err() { break; }
                        }
                    });
                }
            }
        }
    });
    Backend {
        addr,
        accepted,
        cancel,
        task,
    }
}

struct FixedHttpProxy {
    addr: SocketAddr,
    seen: Arc<Mutex<Vec<String>>>,
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for FixedHttpProxy {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.task.abort();
    }
}

async fn spawn_fixed_http_proxy(backend: SocketAddr) -> FixedHttpProxy {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen_task = seen.clone();
    let cancel = CancellationToken::new();
    let token = cancel.clone();
    let task = tokio::spawn(async move {
        loop {
            tokio::select! {
                _ = token.cancelled() => break,
                incoming = listener.accept() => {
                    let Ok((mut stream, _)) = incoming else { break };
                    let seen = seen_task.clone();
                    tokio::spawn(async move {
                        let mut head = Vec::new();
                        let mut byte = [0u8; 1];
                        while !head.ends_with(b"\r\n\r\n") && head.len() < 8192 {
                            if stream.read_exact(&mut byte).await.is_err() {
                                return;
                            }
                            head.push(byte[0]);
                        }
                        let text = String::from_utf8_lossy(&head);
                        let first = text.lines().next().unwrap_or("").to_owned();
                        seen.lock().unwrap().push(first);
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
    FixedHttpProxy {
        addr,
        seen,
        cancel,
        task,
    }
}

fn http_outbound(label: &str, addr: SocketAddr, enabled: bool) -> GatewayOutboundConfig {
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
        enabled,
        subscription_id: None,
    };
    outbound.id = outbound.derived_id().unwrap().to_string();
    outbound
}

fn app_ingress(id: &str, key: &str, policy: AppIngressPolicy) -> GatewayAppIngressConfig {
    GatewayAppIngressConfig {
        id: id.to_owned(),
        app_key: key.to_owned(),
        label: id.to_owned(),
        listen_port: None,
        policy,
        upload_limit_bps: None,
        download_limit_bps: None,
        max_connections: None,
    }
}

fn rule(
    id: &str,
    kind: GatewayRuleKind,
    value: &str,
    target: RuleTarget,
    no_resolve: bool,
) -> GatewayRuleConfig {
    GatewayRuleConfig {
        id: id.to_owned(),
        kind,
        value: value.to_owned(),
        target,
        no_resolve,
    }
}

fn identity(keys: &[&str]) -> TransparentIdentity {
    TransparentIdentity {
        app_keys: keys.iter().map(|key| (*key).to_owned()).collect(),
        process_names: Vec::new(),
        app_label: None,
        process_pid: None,
        executable_path: None,
    }
}

fn runtime() -> Arc<GatewayRuntime> {
    GatewayRuntime::new(Arc::new(NoSecrets), GatewayOptions::default())
}

fn dns_config(fake_ip: bool, ambiguous: AmbiguousDomainPolicy) -> GatewayDnsConfig {
    GatewayDnsConfig {
        ingress_enabled: true,
        fake_ip,
        fake_ip_ttl_seconds: 60,
        ipv4: true,
        ipv6: true,
        ambiguous_policy: ambiguous,
    }
}

fn dns_query(id: u16, name: &str, qtype: u16) -> Vec<u8> {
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
struct ParsedAnswer {
    rtype: u16,
    ttl: u32,
    address: Option<IpAddr>,
    cname: Option<String>,
}

#[derive(Debug, Default)]
struct ParsedResponse {
    id: u16,
    rcode: u8,
    answers: Vec<ParsedAnswer>,
}

fn decode_name(bytes: &[u8], mut pos: usize) -> Option<(String, usize)> {
    let mut labels = Vec::new();
    let mut end = pos;
    let mut jumps = 0;
    loop {
        if pos >= bytes.len() || jumps > 32 {
            return None;
        }
        let len = bytes[pos];
        if len & 0xC0 == 0xC0 {
            if pos + 1 >= bytes.len() {
                return None;
            }
            let target = ((usize::from(len & 0x3F)) << 8) | usize::from(bytes[pos + 1]);
            if jumps == 0 {
                end = pos + 2;
            }
            jumps += 1;
            pos = target;
            continue;
        }
        let len = usize::from(len);
        pos += 1;
        if len == 0 {
            if jumps == 0 {
                end = pos;
            }
            break;
        }
        if pos + len > bytes.len() {
            return None;
        }
        labels.push(String::from_utf8_lossy(&bytes[pos..pos + len]).to_ascii_lowercase());
        pos += len;
    }
    Some((labels.join("."), end))
}

fn parse_response(bytes: &[u8]) -> Option<ParsedResponse> {
    if bytes.len() < 12 {
        return None;
    }
    let id = u16::from_be_bytes([bytes[0], bytes[1]]);
    let flags = u16::from_be_bytes([bytes[2], bytes[3]]);
    let rcode = (flags & 0x0f) as u8;
    let qd = usize::from(u16::from_be_bytes([bytes[4], bytes[5]]));
    let an = usize::from(u16::from_be_bytes([bytes[6], bytes[7]]));
    let mut pos = 12;
    for _ in 0..qd {
        let (_, next) = decode_name(bytes, pos)?;
        pos = next + 4;
        if pos > bytes.len() {
            return None;
        }
    }
    let mut answers = Vec::new();
    for _ in 0..an {
        let (_, next) = decode_name(bytes, pos)?;
        pos = next;
        if pos + 10 > bytes.len() {
            return None;
        }
        let rtype = u16::from_be_bytes([bytes[pos], bytes[pos + 1]]);
        let ttl = u32::from_be_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]);
        let rdlen = usize::from(u16::from_be_bytes([bytes[pos + 8], bytes[pos + 9]]));
        let rdata_start = pos + 10;
        let rdata_end = rdata_start + rdlen;
        if rdata_end > bytes.len() {
            return None;
        }
        let rdata = &bytes[rdata_start..rdata_end];
        let mut answer = ParsedAnswer {
            rtype,
            ttl,
            address: None,
            cname: None,
        };
        match rtype {
            1 if rdlen == 4 => {
                answer.address = Some(IpAddr::from([rdata[0], rdata[1], rdata[2], rdata[3]]));
            }
            28 if rdlen == 16 => {
                let mut octets = [0u8; 16];
                octets.copy_from_slice(rdata);
                answer.address = Some(IpAddr::from(octets));
            }
            5 => {
                answer.cname = decode_name(bytes, rdata_start).map(|(name, _)| name);
            }
            _ => {}
        }
        answers.push(answer);
        pos = rdata_end;
    }
    Some(ParsedResponse { id, rcode, answers })
}

async fn read_reply(stream: &mut DuplexStream) -> TransparentFlowReply {
    let line = tokio::time::timeout(Duration::from_secs(3), read_json_line(stream))
        .await
        .expect("reply line in time")
        .expect("reply line readable")
        .expect("reply line present");
    serde_json::from_slice(&line).expect("reply decodes")
}

async fn read_udp_frame(stream: &mut DuplexStream) -> (ProxyTarget, Vec<u8>) {
    let mut length = [0u8; 4];
    tokio::time::timeout(Duration::from_secs(5), stream.read_exact(&mut length))
        .await
        .expect("frame length in time")
        .expect("frame length readable");
    let body_len = u32::from_be_bytes(length) as usize;
    let mut body = vec![0u8; body_len];
    stream.read_exact(&mut body).await.expect("frame body");
    decode_datagram_frame(&body).expect("datagram frame decodes")
}

async fn dns_udp_exchange(
    runtime: &Arc<GatewayRuntime>,
    identity: &TransparentIdentity,
    name: &str,
    qtype: u16,
    server: &str,
) -> (TransparentFlowReply, Option<Vec<u8>>) {
    let target = ProxyTarget::new(server, 53).unwrap();
    let (mut client, server_stream) = tokio::io::duplex(64 * 1024);
    let rt = runtime.clone();
    let ident = identity.clone();
    let task =
        tokio::spawn(async move { rt.serve_transparent_udp(server_stream, target, ident).await });
    let reply = read_reply(&mut client).await;
    if reply.ok && reply.decision == TransparentDecisionKind::Tunnel {
        let frame = encode_datagram_frame(
            &ProxyTarget::new(server, 53).unwrap(),
            &dns_query(0x1234, name, qtype),
        )
        .unwrap();
        client.write_all(&frame).await.unwrap();
        client.flush().await.unwrap();
        let (_endpoint, payload) = read_udp_frame(&mut client).await;
        drop(client);
        let _ = tokio::time::timeout(Duration::from_secs(3), task).await;
        (reply, Some(payload))
    } else {
        drop(client);
        let _ = tokio::time::timeout(Duration::from_secs(3), task).await;
        (reply, None)
    }
}

async fn dns_udp_raw(
    runtime: &Arc<GatewayRuntime>,
    identity: &TransparentIdentity,
    raw_query: &[u8],
    server: &str,
) -> (TransparentFlowReply, Option<Vec<u8>>) {
    let target = ProxyTarget::new(server, 53).unwrap();
    let (mut client, server_stream) = tokio::io::duplex(64 * 1024);
    let rt = runtime.clone();
    let ident = identity.clone();
    let task =
        tokio::spawn(async move { rt.serve_transparent_udp(server_stream, target, ident).await });
    let reply = read_reply(&mut client).await;
    if reply.ok && reply.decision == TransparentDecisionKind::Tunnel {
        let frame =
            encode_datagram_frame(&ProxyTarget::new(server, 53).unwrap(), raw_query).unwrap();
        client.write_all(&frame).await.unwrap();
        client.flush().await.unwrap();
        let (_endpoint, payload) = read_udp_frame(&mut client).await;
        drop(client);
        let _ = tokio::time::timeout(Duration::from_secs(3), task).await;
        (reply, Some(payload))
    } else {
        drop(client);
        let _ = tokio::time::timeout(Duration::from_secs(3), task).await;
        (reply, None)
    }
}

#[tokio::test]
async fn udp_dns_ingress_handles_fake_cname_nxdomain_local_and_raw_forwarding() {
    let resolver = Arc::new(TestResolver::default());
    resolver.record("direct.test", 0, &["10.9.9.107"], &[], 42);
    resolver.record("alias.test", 0, &["10.0.0.8"], &["edge.test"], 42);
    resolver.record("missing.test", 3, &[], &[], 60);
    resolver.record("hosts.test", 0, &["10.7.7.7"], &[], 300);
    resolver.record("v6.test", 0, &["2001:db8::9"], &[], 30);
    resolver.record("proxy.test", 0, &["10.1.1.1"], &[], 60);
    resolver.mark_local("hosts.test");
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = closed.local_addr().unwrap();
    drop(closed);
    let proxy = http_outbound("代理出口", closed_addr, true);
    let config = GatewayConfig {
        enabled: true,
        mode: GatewayMode::Rule,
        rules: vec![rule(
            "proxy_rule",
            GatewayRuleKind::DomainSuffix,
            "proxy.test",
            RuleTarget::Outbound {
                id: proxy.id.clone(),
            },
            false,
        )],
        default_target: RuleTarget::Direct,
        outbounds: vec![proxy],
        app_ingresses: vec![app_ingress(
            "blocked",
            "bundle:com.example.blocked",
            AppIngressPolicy::Reject,
        )],
        ..GatewayConfig::default()
    };
    let rt = runtime();
    rt.set_host_resolver(resolver.clone());
    rt.set_dns_config(dns_config(true, AmbiguousDomainPolicy::FailClosed));
    let status = rt.apply(config).await.unwrap();
    assert_eq!(status.state, GatewayState::Running);
    let app = identity(&["bundle:com.example.app"]);

    let evaluation = rt
        .evaluate_transparent_flow(&ProxyTarget::new("8.8.8.8", 53).unwrap(), &app)
        .await;
    assert_eq!(evaluation.kind, TransparentDecisionKind::Tunnel);
    assert_eq!(evaluation.detail.as_deref(), Some("dns_ingress"));

    let (reply, payload) = dns_udp_exchange(&rt, &app, "direct.test", 1, "8.8.8.8").await;
    assert!(reply.ok && reply.decision == TransparentDecisionKind::Tunnel);
    let parsed = parse_response(&payload.unwrap()).unwrap();
    assert_eq!(parsed.id, 0x1234);
    assert_eq!(parsed.rcode, 0);
    assert_eq!(parsed.answers.len(), 1);
    let fake = parsed.answers[0].address.unwrap();
    assert!(FakeIpPool::is_fake_ip(fake));
    assert_eq!(parsed.answers[0].ttl, 42);
    {
        let calls = resolver.resolve_dns_calls.lock().unwrap();
        assert_eq!(calls.len(), 1);
        assert_eq!(calls[0].0, "direct.test");
        assert_eq!(calls[0].1, 1);
        assert_eq!(calls[0].2, Some("8.8.8.8:53".parse().unwrap()));
        assert!(!calls[0].3);
    }

    // Proxy-routed domain is answered from fake-IP without local resolution.
    let (_, proxy_payload) = dns_udp_exchange(&rt, &app, "proxy.test", 1, "8.8.8.8").await;
    let proxy_response = parse_response(&proxy_payload.unwrap()).unwrap();
    assert!(FakeIpPool::is_fake_ip(
        proxy_response.answers[0].address.unwrap()
    ));
    assert_eq!(
        resolver.dns_calls(),
        1,
        "proxy route must not resolve locally"
    );
    let recent = rt.dns_recent_decisions();
    assert_eq!(recent[0].path, "fake_ip_proxy");
    assert_eq!(recent[0].domain, "proxy.test");
    assert_eq!(recent[0].outbound_label.as_deref(), Some("代理出口"));

    // CNAME chain is preserved and points at the fake address.
    let (_, alias_payload) = dns_udp_exchange(&rt, &app, "alias.test", 1, "8.8.8.8").await;
    let alias = parse_response(&alias_payload.unwrap()).unwrap();
    assert_eq!(alias.answers.len(), 2);
    assert_eq!(alias.answers[0].rtype, 5);
    assert_eq!(alias.answers[0].cname.as_deref(), Some("edge.test"));
    assert_eq!(alias.answers[1].rtype, 1);
    assert!(FakeIpPool::is_fake_ip(alias.answers[1].address.unwrap()));

    let (_, missing_payload) = dns_udp_exchange(&rt, &app, "missing.test", 1, "8.8.8.8").await;
    assert_eq!(parse_response(&missing_payload.unwrap()).unwrap().rcode, 3);

    let (_, hosts_payload) = dns_udp_exchange(&rt, &app, "hosts.test", 1, "8.8.8.8").await;
    let hosts = parse_response(&hosts_payload.unwrap()).unwrap();
    assert_eq!(hosts.answers[0].address, Some("10.7.7.7".parse().unwrap()));
    assert!(!FakeIpPool::is_fake_ip("10.7.7.7".parse().unwrap()));
    assert_eq!(rt.dns_recent_decisions()[0].path, "local_resolve");

    let (_, v6_payload) = dns_udp_exchange(&rt, &app, "v6.test", 28, "8.8.8.8").await;
    let v6 = parse_response(&v6_payload.unwrap()).unwrap();
    let v6_address = v6.answers[0].address.unwrap();
    assert!(v6_address.is_ipv6());
    assert!(FakeIpPool::is_fake_ip(v6_address));

    let (_, forwarded_payload) = dns_udp_exchange(&rt, &app, "other.test", 16, "8.8.8.8").await;
    assert_eq!(
        parse_response(&forwarded_payload.unwrap()).unwrap().rcode,
        0
    );
    assert_eq!(resolver.forward_calls.load(Ordering::SeqCst), 1);

    // Malformed compression loop gets FORMERR and never reaches a resolver.
    let loop_query = vec![
        0xab, 0xcd, 0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0, 0xc0, 0x0c, 0, 1, 0, 1,
    ];
    let (_, formerr_payload) = dns_udp_raw(&rt, &app, &loop_query, "8.8.8.8").await;
    let formerr = parse_response(&formerr_payload.unwrap()).unwrap();
    assert_eq!(formerr.id, 0xabcd);
    assert_eq!(formerr.rcode, 1);
    assert_eq!(resolver.dns_calls(), 5);

    // Blocked application DNS is rejected before the ingress touches DNS.
    let blocked = identity(&["bundle:com.example.blocked"]);
    let (blocked_reply, blocked_payload) =
        dns_udp_exchange(&rt, &blocked, "direct.test", 1, "8.8.8.8").await;
    assert!(!blocked_reply.ok);
    assert_eq!(blocked_reply.decision, TransparentDecisionKind::Reject);
    assert!(blocked_payload.is_none());
    let stats = rt.dns_ingress_stats();
    assert!(stats.fake_answers >= 4);
    assert!(stats.evidence_entries >= 3);
}

#[tokio::test]
async fn tcp_dns_ingress_serves_multiple_framed_queries_on_one_flow() {
    let resolver = Arc::new(TestResolver::default());
    resolver.record("direct.test", 0, &["10.9.9.107"], &[], 42);
    resolver.record("alias.test", 0, &["10.0.0.8"], &["edge.test"], 42);
    let config = GatewayConfig {
        enabled: true,
        mode: GatewayMode::Rule,
        default_target: RuleTarget::Direct,
        ..GatewayConfig::default()
    };
    let rt = runtime();
    rt.set_host_resolver(resolver.clone());
    rt.set_dns_config(dns_config(true, AmbiguousDomainPolicy::FailClosed));
    rt.apply(config).await.unwrap();
    let app = identity(&["bundle:com.example.app"]);
    let target = ProxyTarget::new("8.8.8.8", 53).unwrap();
    let (mut client, server_stream) = tokio::io::duplex(64 * 1024);
    let rt_task = rt.clone();
    let ident = app.clone();
    let task = tokio::spawn(async move {
        rt_task
            .serve_transparent_tcp(server_stream, target, ident)
            .await
    });
    let reply = read_reply(&mut client).await;
    assert!(reply.ok && reply.decision == TransparentDecisionKind::Tunnel);
    let first = dns_query(0x1111, "direct.test", 1);
    let second = dns_query(0x2222, "alias.test", 1);
    let mut frames = Vec::new();
    for query in [&first, &second] {
        frames.extend_from_slice(&(query.len() as u16).to_be_bytes());
        frames.extend_from_slice(query);
    }
    client.write_all(&frames).await.unwrap();
    client.flush().await.unwrap();
    for expected_id in [0x1111u16, 0x2222u16] {
        let mut len_buf = [0u8; 2];
        tokio::time::timeout(Duration::from_secs(5), client.read_exact(&mut len_buf))
            .await
            .unwrap()
            .unwrap();
        let length = usize::from(u16::from_be_bytes(len_buf));
        let mut body = vec![0u8; length];
        client.read_exact(&mut body).await.unwrap();
        let parsed = parse_response(&body).unwrap();
        assert_eq!(parsed.id, expected_id);
        assert_eq!(parsed.rcode, 0);
        assert!(parsed
            .answers
            .iter()
            .any(|answer| answer.address.is_some_and(FakeIpPool::is_fake_ip)));
    }
    drop(client);
    tokio::time::timeout(Duration::from_secs(3), task)
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let recent = rt.dns_recent_decisions();
    assert_eq!(recent.len(), 2);
    assert!(recent.iter().all(|item| item.qtype == 1));
}

#[tokio::test]
async fn fake_ip_connection_attribution_routes_shared_ip_domains_differently() {
    let echo = spawn_echo().await;
    let proxy = spawn_fixed_http_proxy(echo.addr).await;
    let outbound = http_outbound("代理出口", proxy.addr, true);
    let resolver = Arc::new(TestResolver::default());
    resolver.record("shared-a.test", 0, &["127.0.0.1"], &[], 60);
    resolver.record("shared-b.test", 0, &["127.0.0.1"], &[], 60);
    let config = GatewayConfig {
        enabled: true,
        mode: GatewayMode::Rule,
        rules: vec![
            rule(
                "a_direct",
                GatewayRuleKind::DomainSuffix,
                "shared-a.test",
                RuleTarget::Direct,
                false,
            ),
            rule(
                "b_proxy",
                GatewayRuleKind::DomainSuffix,
                "shared-b.test",
                RuleTarget::Outbound {
                    id: outbound.id.clone(),
                },
                false,
            ),
        ],
        default_target: RuleTarget::Direct,
        outbounds: vec![outbound],
        ..GatewayConfig::default()
    };
    let rt = runtime();
    rt.set_host_resolver(resolver);
    rt.set_dns_config(dns_config(true, AmbiguousDomainPolicy::FailClosed));
    rt.apply(config).await.unwrap();
    let app = identity(&["bundle:com.example.browser"]);

    let (_, a_payload) = dns_udp_exchange(&rt, &app, "shared-a.test", 1, "8.8.8.8").await;
    let fake_a = parse_response(&a_payload.unwrap()).unwrap().answers[0]
        .address
        .unwrap();
    let (_, b_payload) = dns_udp_exchange(&rt, &app, "shared-b.test", 1, "8.8.8.8").await;
    let fake_b = parse_response(&b_payload.unwrap()).unwrap().answers[0]
        .address
        .unwrap();
    assert!(FakeIpPool::is_fake_ip(fake_a) && FakeIpPool::is_fake_ip(fake_b));
    assert_ne!(
        fake_a, fake_b,
        "shared real IP must map to distinct fake IPs"
    );

    // shared-a → DIRECT real echo.
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let rt_task = rt.clone();
    let ident = app.clone();
    let port = echo.addr.port();
    let a_task = tokio::spawn(async move {
        rt_task
            .serve_transparent_tcp(
                server,
                ProxyTarget::new(fake_a.to_string(), port).unwrap(),
                ident,
            )
            .await
    });
    let a_reply = read_reply(&mut client).await;
    assert!(a_reply.ok, "{a_reply:?}");
    assert_eq!(a_reply.outbound_label.as_deref(), Some("DIRECT"));
    client.write_all(b"hello-a").await.unwrap();
    client.flush().await.unwrap();
    let mut buf = [0u8; 7];
    tokio::time::timeout(Duration::from_secs(3), client.read_exact(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf, b"hello-a");
    drop(client);
    let _ = tokio::time::timeout(Duration::from_secs(3), a_task).await;
    let snapshot = rt.connections();
    let connection_a = snapshot
        .connections
        .iter()
        .find(|conn| conn.domain.as_deref() == Some("shared-a.test"))
        .expect("attributed connection recorded");
    assert_eq!(connection_a.domain_evidence.as_deref(), Some("fake_ip"));
    assert_eq!(connection_a.dns_path.as_deref(), Some("fake_ip"));
    assert_eq!(connection_a.outbound_kind.as_deref(), Some("direct"));
    assert_eq!(connection_a.target_host, "shared-a.test");
    assert!(connection_a.resolved_ips.iter().any(|ip| ip == "127.0.0.1"));

    // shared-b → HTTP CONNECT proxy with the attributed domain authority.
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let rt_task = rt.clone();
    let ident = app.clone();
    let b_task = tokio::spawn(async move {
        rt_task
            .serve_transparent_tcp(
                server,
                ProxyTarget::new(fake_b.to_string(), port).unwrap(),
                ident,
            )
            .await
    });
    let b_reply = read_reply(&mut client).await;
    assert!(b_reply.ok, "{b_reply:?}");
    assert_eq!(b_reply.outbound_label.as_deref(), Some("代理出口"));
    client.write_all(b"hello-b").await.unwrap();
    client.flush().await.unwrap();
    let mut buf = [0u8; 7];
    tokio::time::timeout(Duration::from_secs(3), client.read_exact(&mut buf))
        .await
        .unwrap()
        .unwrap();
    assert_eq!(&buf, b"hello-b");
    drop(client);
    let _ = tokio::time::timeout(Duration::from_secs(3), b_task).await;
    let seen = proxy.seen.lock().unwrap().clone();
    assert!(
        seen.iter()
            .any(|line| line.starts_with(&format!("CONNECT shared-b.test:{port} "))),
        "proxy must receive the attributed domain: {seen:?}"
    );
    let snapshot = rt.connections();
    let connection_b = snapshot
        .connections
        .iter()
        .find(|conn| conn.domain.as_deref() == Some("shared-b.test"))
        .expect("proxy connection recorded");
    assert_eq!(connection_b.outbound_label.as_deref(), Some("代理出口"));
    assert_eq!(connection_b.domain_evidence.as_deref(), Some("fake_ip"));
}

#[tokio::test]
async fn real_ip_shared_evidence_fails_closed_and_unknown_fake_ip_is_rejected() {
    let echo = spawn_echo().await;
    let proxy = spawn_fixed_http_proxy(echo.addr).await;
    let outbound = http_outbound("代理出口", proxy.addr, true);
    let resolver = Arc::new(TestResolver::default());
    resolver.record("shared-a.test", 0, &["127.0.0.1"], &[], 60);
    resolver.record("shared-b.test", 0, &["127.0.0.1"], &[], 60);
    let config = GatewayConfig {
        enabled: true,
        mode: GatewayMode::Rule,
        rules: vec![
            rule(
                "a_direct",
                GatewayRuleKind::DomainSuffix,
                "shared-a.test",
                RuleTarget::Direct,
                false,
            ),
            rule(
                "b_proxy",
                GatewayRuleKind::DomainSuffix,
                "shared-b.test",
                RuleTarget::Outbound {
                    id: outbound.id.clone(),
                },
                false,
            ),
        ],
        default_target: RuleTarget::Direct,
        outbounds: vec![outbound],
        ..GatewayConfig::default()
    };
    let rt = runtime();
    rt.set_host_resolver(resolver);
    rt.set_dns_config(dns_config(false, AmbiguousDomainPolicy::FailClosed));
    rt.apply(config).await.unwrap();
    let app = identity(&["bundle:com.example.browser"]);
    let (_, a_payload) = dns_udp_exchange(&rt, &app, "shared-a.test", 1, "8.8.8.8").await;
    assert_eq!(
        parse_response(&a_payload.unwrap()).unwrap().answers[0].address,
        Some("127.0.0.1".parse().unwrap())
    );
    let (_, b_payload) = dns_udp_exchange(&rt, &app, "shared-b.test", 1, "8.8.8.8").await;
    assert!(parse_response(&b_payload.unwrap()).unwrap().answers[0]
        .address
        .is_some());

    let accepted_before = echo.accepted.load(Ordering::SeqCst);
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let rt_task = rt.clone();
    let ident = app.clone();
    let port = echo.addr.port();
    let task = tokio::spawn(async move {
        rt_task
            .serve_transparent_tcp(server, ProxyTarget::new("127.0.0.1", port).unwrap(), ident)
            .await
    });
    let reply = read_reply(&mut client).await;
    assert!(!reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::FailClosed);
    assert_eq!(reply.detail.as_deref(), Some("domain_ambiguous"));
    drop(client);
    let _ = tokio::time::timeout(Duration::from_secs(3), task).await;
    assert_eq!(
        echo.accepted.load(Ordering::SeqCst),
        accepted_before,
        "ambiguous shared IP must not dial any backend"
    );
    let snapshot = rt.connections();
    assert!(snapshot
        .connections
        .iter()
        .any(|conn| conn.status == ConnectionStatus::Failed
            && conn.failure.as_ref().and_then(|f| f.message.as_deref())
                == Some("domain_ambiguous")));

    // Explicit user policy allows falling back to IP/app/default rules.
    rt.set_dns_config(dns_config(false, AmbiguousDomainPolicy::UseDefaultRules));
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let rt_task = rt.clone();
    let ident = app.clone();
    let task = tokio::spawn(async move {
        rt_task
            .serve_transparent_tcp(server, ProxyTarget::new("127.0.0.1", port).unwrap(), ident)
            .await
    });
    let reply = read_reply(&mut client).await;
    assert!(reply.ok, "{reply:?}");
    drop(client);
    let _ = tokio::time::timeout(Duration::from_secs(3), task).await;

    // Fake IP with no mapping never dials the 198.18/16 destination.
    rt.set_dns_config(dns_config(true, AmbiguousDomainPolicy::FailClosed));
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let rt_task = rt.clone();
    let task = tokio::spawn(async move {
        rt_task
            .serve_transparent_tcp(
                server,
                ProxyTarget::new("198.18.250.250", 443).unwrap(),
                identity(&["bundle:com.example.browser"]),
            )
            .await
    });
    let reply = read_reply(&mut client).await;
    assert!(!reply.ok);
    assert_eq!(reply.decision, TransparentDecisionKind::FailClosed);
    assert_eq!(reply.detail.as_deref(), Some("fake_ip_unmapped"));
    drop(client);
    let _ = tokio::time::timeout(Duration::from_secs(3), task).await;
}

#[tokio::test]
async fn transparent_real_ip_shared_evidence_with_uniform_routes_uses_ip_rules() {
    let echo = spawn_echo().await;
    let resolver = Arc::new(TestResolver::default());
    resolver.record("shared-a.test", 0, &["127.0.0.1"], &[], 60);
    resolver.record("shared-b.test", 0, &["127.0.0.1"], &[], 60);
    let config = GatewayConfig {
        enabled: true,
        mode: GatewayMode::Rule,
        rules: vec![
            rule(
                "a_direct",
                GatewayRuleKind::DomainSuffix,
                "shared-a.test",
                RuleTarget::Direct,
                false,
            ),
            rule(
                "b_direct",
                GatewayRuleKind::DomainSuffix,
                "shared-b.test",
                RuleTarget::Direct,
                false,
            ),
        ],
        default_target: RuleTarget::Direct,
        ..GatewayConfig::default()
    };
    let rt = runtime();
    rt.set_host_resolver(resolver);
    rt.set_dns_config(dns_config(false, AmbiguousDomainPolicy::FailClosed));
    rt.apply(config).await.unwrap();
    let app = identity(&["bundle:com.example.browser"]);
    let (_, a_payload) = dns_udp_exchange(&rt, &app, "shared-a.test", 1, "8.8.8.8").await;
    assert_eq!(
        parse_response(&a_payload.unwrap()).unwrap().answers[0].address,
        Some("127.0.0.1".parse().unwrap())
    );
    let (_, b_payload) = dns_udp_exchange(&rt, &app, "shared-b.test", 1, "8.8.8.8").await;
    assert!(parse_response(&b_payload.unwrap()).unwrap().answers[0]
        .address
        .is_some());

    let accepted_before = echo.accepted.load(Ordering::SeqCst);
    let (mut client, server) = tokio::io::duplex(64 * 1024);
    let rt_task = rt.clone();
    let ident = app.clone();
    let port = echo.addr.port();
    let task = tokio::spawn(async move {
        rt_task
            .serve_transparent_tcp(server, ProxyTarget::new("127.0.0.1", port).unwrap(), ident)
            .await
    });
    let reply = read_reply(&mut client).await;
    assert!(reply.ok, "{reply:?}");
    assert_eq!(reply.decision, TransparentDecisionKind::Tunnel);
    drop(client);
    let _ = tokio::time::timeout(Duration::from_secs(3), task).await;
    assert!(
        echo.accepted.load(Ordering::SeqCst) > accepted_before,
        "a transparent flow with uniform shared-IP routes must still reach the direct target"
    );
}

#[tokio::test]
async fn dns_ingress_rejects_blocked_domain_and_skips_cidr_dns_resolution() {
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let closed_addr = closed.local_addr().unwrap();
    drop(closed);
    let disabled = http_outbound("禁用节点", closed_addr, false);
    let resolver = Arc::new(TestResolver::default());
    resolver.record("direct.test", 0, &["10.9.9.107"], &[], 60);
    resolver.record("blocked.test", 0, &["10.0.0.9"], &[], 60);
    let config = GatewayConfig {
        enabled: true,
        mode: GatewayMode::Rule,
        rules: vec![
            rule(
                "cidr_all",
                GatewayRuleKind::IpCidr,
                "0.0.0.0/0",
                RuleTarget::Reject,
                false,
            ),
            rule(
                "blocked_domain",
                GatewayRuleKind::DomainSuffix,
                "blocked.test",
                RuleTarget::Reject,
                false,
            ),
            rule(
                "down_rule",
                GatewayRuleKind::DomainSuffix,
                "down.test",
                RuleTarget::Outbound {
                    id: disabled.id.clone(),
                },
                false,
            ),
        ],
        default_target: RuleTarget::Direct,
        outbounds: vec![disabled],
        ..GatewayConfig::default()
    };
    let rt = runtime();
    rt.set_host_resolver(resolver.clone());
    rt.set_dns_config(dns_config(true, AmbiguousDomainPolicy::FailClosed));
    rt.apply(config).await.unwrap();
    let app = identity(&["bundle:com.example.app"]);

    let (_, blocked_payload) = dns_udp_exchange(&rt, &app, "blocked.test", 1, "8.8.8.8").await;
    let blocked = parse_response(&blocked_payload.unwrap()).unwrap();
    assert_eq!(blocked.rcode, 5, "domain REJECT returns DNS REFUSED");
    assert_eq!(resolver.dns_calls(), 0);
    assert_eq!(resolver.resolve_calls.load(Ordering::SeqCst), 0);
    assert_eq!(rt.dns_recent_decisions()[0].path, "rejected");
    assert!(rt.dns_ingress_stats().rejected >= 1);

    // The CIDR rule without no-resolve must not trigger DNS resolution during
    // DNS classification; direct.test falls through to the default rule.
    let (_, direct_payload) = dns_udp_exchange(&rt, &app, "direct.test", 1, "8.8.8.8").await;
    let direct = parse_response(&direct_payload.unwrap()).unwrap();
    assert_eq!(direct.rcode, 0);
    assert!(FakeIpPool::is_fake_ip(direct.answers[0].address.unwrap()));
    assert_eq!(resolver.resolve_calls.load(Ordering::SeqCst), 0);
    assert_eq!(resolver.dns_calls(), 1);

    // Disabled outbound fails closed with SERVFAIL and no upstream leak.
    let (_, down_payload) = dns_udp_exchange(&rt, &app, "down.test", 1, "8.8.8.8").await;
    assert_eq!(parse_response(&down_payload.unwrap()).unwrap().rcode, 2);
    assert_eq!(resolver.dns_calls(), 1);
}
