//! Connection trace: DNS, route lookup, proxy decision and a real TCP attempt.
//!
//! A trace reports what was observed. If the platform cannot report a route or
//! the connection was made through a proxy, the result says so instead of
//! presenting an inferred physical path as fact.

use std::net::IpAddr;
use std::time::{Duration, Instant};

use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};

use crate::macos::CommandRunner;
use crate::proxy::{self, NativeProxyConfig, ProxyProtocol, ProxyTarget};
use crate::snapshot::{NetworkSnapshot, ProxyEndpoint, SnapshotGeneration};

const MAX_RESOLVED: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TraceRequest {
    pub host: String,
    pub port: u16,
    pub proxy_mode: TraceProxyMode,
    pub timeout_ms: u64,
}

impl TraceRequest {
    pub fn parse(value: &str, default_port: u16) -> Result<Self, MeshError> {
        let (host, port) = if let Some(rest) = value.strip_prefix('[') {
            let (host, tail) = rest.split_once(']').ok_or_else(|| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "invalid IPv6 target")
            })?;
            let port = match tail.strip_prefix(':') {
                Some(port) => port.parse().map_err(|_| {
                    MeshError::with_context(ErrorCode::InvalidConfiguration, "invalid target port")
                })?,
                None => default_port,
            };
            (host.to_owned(), port)
        } else if let Some((host, port)) = value.rsplit_once(':') {
            let port = port.parse::<u16>().map_err(|_| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "target port must be numeric; bracket IPv6 addresses",
                )
            })?;
            (host.to_owned(), port)
        } else {
            (value.to_owned(), default_port)
        };
        if host.is_empty()
            || host.len() > 253
            || host.chars().any(char::is_control)
            || host.chars().any(char::is_whitespace)
            || port == 0
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "trace target must be HOST:PORT",
            ));
        }
        Ok(Self {
            host,
            port,
            proxy_mode: TraceProxyMode::Direct,
            timeout_ms: 5_000,
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceProxyMode {
    Direct,
    Environment,
    System,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ProxyDecision {
    Direct,
    HttpConnect {
        endpoint: ProxyEndpoint,
        source: ProxySource,
    },
    Socks5 {
        endpoint: ProxyEndpoint,
        source: ProxySource,
    },
    PacConfigured {
        source: ProxySource,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProxySource {
    System,
    Environment,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RouteObservation {
    pub gateway: Option<String>,
    pub interface: String,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TraceStage {
    Resolve,
    Route,
    Proxy,
    Tcp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum TraceOutcome {
    Connected { stage: TraceStage, latency_ms: u64 },
    Failed { stage: TraceStage, reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionTrace {
    pub generation: SnapshotGeneration,
    pub target: String,
    pub resolved: Vec<IpAddr>,
    pub selected: Option<IpAddr>,
    pub route: Option<RouteObservation>,
    pub egress_interface: Option<String>,
    pub proxy: ProxyDecision,
    pub outcome: TraceOutcome,
    pub limitations: Vec<String>,
    pub observed_at_ms: u64,
}

pub fn plan_proxy(
    snapshot: &NetworkSnapshot,
    mode: TraceProxyMode,
    host: &str,
    port: u16,
) -> ProxyDecision {
    if mode == TraceProxyMode::Direct {
        return ProxyDecision::Direct;
    }
    if mode == TraceProxyMode::System {
        if snapshot.system_proxy.pac_url.is_some() {
            return ProxyDecision::PacConfigured {
                source: ProxySource::System,
            };
        }
        if let Some(endpoint) = select_by_scheme(
            port,
            snapshot.system_proxy.https.as_ref(),
            snapshot.system_proxy.http.as_ref(),
        ) {
            if bypasses(&snapshot.system_proxy.bypass, host) {
                return ProxyDecision::Direct;
            }
            return ProxyDecision::HttpConnect {
                endpoint: endpoint.clone(),
                source: ProxySource::System,
            };
        }
        if let Some(endpoint) = snapshot.system_proxy.socks.as_ref() {
            return ProxyDecision::Socks5 {
                endpoint: endpoint.clone(),
                source: ProxySource::System,
            };
        }
        return ProxyDecision::Direct;
    }
    // Environment mode uses this process's observed variables only.
    if let Some(endpoint) = select_by_scheme(
        port,
        snapshot.process_proxy.https.as_ref(),
        snapshot.process_proxy.http.as_ref(),
    ) {
        return ProxyDecision::HttpConnect {
            endpoint: endpoint.clone(),
            source: ProxySource::Environment,
        };
    }
    if let Some(endpoint) = snapshot.process_proxy.all.as_ref() {
        return match snapshot.process_proxy.all_scheme {
            Some(crate::snapshot::ProxyScheme::Socks5 | crate::snapshot::ProxyScheme::Socks5h) => {
                ProxyDecision::Socks5 {
                    endpoint: endpoint.clone(),
                    source: ProxySource::Environment,
                }
            }
            Some(crate::snapshot::ProxyScheme::Http | crate::snapshot::ProxyScheme::Https) => {
                ProxyDecision::HttpConnect {
                    endpoint: endpoint.clone(),
                    source: ProxySource::Environment,
                }
            }
            None => ProxyDecision::Direct,
        };
    }
    ProxyDecision::Direct
}

fn select_by_scheme<'a>(
    port: u16,
    https: Option<&'a ProxyEndpoint>,
    http: Option<&'a ProxyEndpoint>,
) -> Option<&'a ProxyEndpoint> {
    if port == 443 {
        https.or(http)
    } else {
        http.or(https)
    }
}

fn bypasses(bypass: &[String], host: &str) -> bool {
    let host = host.to_ascii_lowercase();
    bypass.iter().any(|entry| {
        let entry = entry.trim().to_ascii_lowercase();
        if entry == "*" {
            return true;
        }
        let entry = entry.trim_start_matches('.');
        if let Some((network, prefix)) = entry.split_once('/') {
            if let (Ok(network), Ok(prefix)) = (network.parse::<IpAddr>(), prefix.parse::<u8>()) {
                if let Ok(host) = host.parse::<IpAddr>() {
                    let route = crate::exit_node::RoutePrefix::new(network, prefix);
                    if let Ok(route) = route {
                        return route.contains(host);
                    }
                }
            }
            return false;
        }
        host == entry || host.ends_with(&format!(".{entry}"))
    })
}

pub async fn trace(
    snapshot: &NetworkSnapshot,
    request: &TraceRequest,
    runner: &dyn CommandRunner,
) -> Result<ConnectionTrace, MeshError> {
    let started = Instant::now();
    let timeout = Duration::from_millis(request.timeout_ms.clamp(100, 30_000));
    let mut limitations = Vec::new();
    let mut resolved = Vec::new();
    if let Ok(address) = request.host.parse::<IpAddr>() {
        resolved.push(address);
    } else {
        match tokio::time::timeout(
            timeout,
            tokio::net::lookup_host((request.host.as_str(), request.port)),
        )
        .await
        {
            Ok(Ok(addresses)) => {
                for address in addresses {
                    if resolved.len() < MAX_RESOLVED && !resolved.contains(&address.ip()) {
                        resolved.push(address.ip());
                    }
                }
            }
            Ok(Err(error)) => {
                return Ok(ConnectionTrace {
                    generation: snapshot.generation,
                    target: format!("{}:{}", request.host, request.port),
                    resolved,
                    selected: None,
                    route: None,
                    egress_interface: None,
                    proxy: plan_proxy(snapshot, request.proxy_mode, &request.host, request.port),
                    outcome: TraceOutcome::Failed {
                        stage: TraceStage::Resolve,
                        reason: error.to_string(),
                    },
                    limitations,
                    observed_at_ms: now_ms(),
                })
            }
            Err(_) => {
                return Ok(ConnectionTrace {
                    generation: snapshot.generation,
                    target: format!("{}:{}", request.host, request.port),
                    resolved,
                    selected: None,
                    route: None,
                    egress_interface: None,
                    proxy: plan_proxy(snapshot, request.proxy_mode, &request.host, request.port),
                    outcome: TraceOutcome::Failed {
                        stage: TraceStage::Resolve,
                        reason: "DNS resolution timed out".to_owned(),
                    },
                    limitations,
                    observed_at_ms: now_ms(),
                })
            }
        }
    }
    let Some(selected) = resolved.first().copied() else {
        return Ok(ConnectionTrace {
            generation: snapshot.generation,
            target: format!("{}:{}", request.host, request.port),
            resolved,
            selected: None,
            route: None,
            egress_interface: None,
            proxy: plan_proxy(snapshot, request.proxy_mode, &request.host, request.port),
            outcome: TraceOutcome::Failed {
                stage: TraceStage::Resolve,
                reason: "the resolver returned no address".to_owned(),
            },
            limitations,
            observed_at_ms: now_ms(),
        });
    };
    let proxy_decision = plan_proxy(snapshot, request.proxy_mode, &request.host, request.port);
    let route = if matches!(&proxy_decision, ProxyDecision::Direct) {
        match runner
            .run("/sbin/route", &["-n", "get", &selected.to_string()])
            .await
        {
            Ok(output) if output.status == 0 => parse_route_get(&output.stdout),
            _ => {
                limitations.push("the kernel route lookup was unavailable".to_owned());
                None
            }
        }
    } else {
        limitations.push(
            "the connection uses a proxy; the final egress is determined by the proxy, not this host's route table"
                .to_owned(),
        );
        None
    };
    if route.is_none() && matches!(&proxy_decision, ProxyDecision::Direct) {
        limitations.push("egress interface is unknown for this trace".to_owned());
    }
    let egress_interface = route.as_ref().map(|route| route.interface.clone());
    let target = match ProxyTarget::new(request.host.clone(), request.port) {
        Ok(target) => target,
        Err(error) => {
            return Ok(ConnectionTrace {
                generation: snapshot.generation,
                target: format!("{}:{}", request.host, request.port),
                resolved,
                selected: Some(selected),
                route,
                egress_interface,
                proxy: proxy_decision,
                outcome: TraceOutcome::Failed {
                    stage: TraceStage::Resolve,
                    reason: error
                        .context
                        .unwrap_or_else(|| error.code.name().to_owned()),
                },
                limitations,
                observed_at_ms: now_ms(),
            })
        }
    };
    let (stage, result): (TraceStage, Result<(), String>) = match &proxy_decision {
        ProxyDecision::Direct => {
            let result = tokio::time::timeout(
                timeout,
                meshvia_connect::platform::connect_tcp_addr(std::net::SocketAddr::new(
                    selected,
                    request.port,
                )),
            )
            .await
            .map(|result| result.map(|_| ()).map_err(|error| error.to_string()))
            .unwrap_or_else(|_| Err("direct TCP connect timed out".to_owned()));
            (TraceStage::Tcp, result)
        }
        ProxyDecision::HttpConnect { endpoint, .. } => {
            let config = NativeProxyConfig {
                protocol: ProxyProtocol::HttpConnect,
                endpoint: endpoint.clone(),
                secret_reference: None,
                server_name: None,
                tls_insecure: false,
            };
            let result = proxy::connect(&config, &target, timeout)
                .await
                .map(|_| ())
                .map_err(|error| {
                    error
                        .context
                        .unwrap_or_else(|| error.code.name().to_owned())
                });
            (TraceStage::Proxy, result)
        }
        ProxyDecision::Socks5 { endpoint, .. } => {
            let config = NativeProxyConfig {
                protocol: ProxyProtocol::Socks5,
                endpoint: endpoint.clone(),
                secret_reference: None,
                server_name: None,
                tls_insecure: false,
            };
            let result = proxy::connect(&config, &target, timeout)
                .await
                .map(|_| ())
                .map_err(|error| {
                    error
                        .context
                        .unwrap_or_else(|| error.code.name().to_owned())
                });
            (TraceStage::Proxy, result)
        }
        ProxyDecision::PacConfigured { .. } => (
            TraceStage::Proxy,
            Err("PAC execution is not implemented; refusing to guess the path".to_owned()),
        ),
    };
    let outcome = match result {
        Ok(()) => TraceOutcome::Connected {
            stage,
            latency_ms: started.elapsed().as_millis() as u64,
        },
        Err(reason) => TraceOutcome::Failed { stage, reason },
    };
    Ok(ConnectionTrace {
        generation: snapshot.generation,
        target: format!("{}:{}", request.host, request.port),
        resolved,
        selected: Some(selected),
        route,
        egress_interface,
        proxy: proxy_decision,
        outcome,
        limitations,
        observed_at_ms: now_ms(),
    })
}

pub fn parse_route_get(text: &str) -> Option<RouteObservation> {
    let mut gateway = None;
    let mut interface = None;
    let mut detail = String::new();
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("gateway:") {
            let value = value.trim();
            if !value.is_empty() {
                gateway = Some(value.to_owned());
            }
        } else if let Some(value) = line.strip_prefix("interface:") {
            let value = value.trim();
            if !value.is_empty() {
                interface = Some(value.to_owned());
            }
        } else if let Some(value) = line.strip_prefix("destination:") {
            detail = value.trim().to_owned();
        }
    }
    interface.map(|interface| RouteObservation {
        gateway,
        interface,
        detail,
    })
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::macos::CommandOutput;
    use async_trait::async_trait;
    use std::net::SocketAddr;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::TcpListener;

    struct FixtureRunner;

    #[async_trait]
    impl CommandRunner for FixtureRunner {
        async fn run(&self, _program: &str, _args: &[&str]) -> Result<CommandOutput, MeshError> {
            Ok(CommandOutput {
                status: 0,
                stdout: "   route to: 1.1.1.1\ndestination: default\n       mask: default\n    gateway: 192.168.1.1\n  interface: en0\n"
                    .to_owned(),
            })
        }
    }

    fn snapshot() -> NetworkSnapshot {
        NetworkSnapshot {
            generation: SnapshotGeneration(9),
            observed_at_ms: 1,
            platform: "test".to_owned(),
            interfaces: Vec::new(),
            routes: Vec::new(),
            default_routes: Vec::new(),
            dns_resolvers: Vec::new(),
            system_proxy: Default::default(),
            process_proxy: Default::default(),
            proxy_listeners: Vec::new(),
            vpn_providers: Vec::new(),
            mesh: None,
            limitations: Vec::new(),
        }
    }

    #[test]
    fn parses_route_get() {
        let observation = parse_route_get(
            "   route to: 1.1.1.1\ndestination: default\n    gateway: 192.168.1.1\n  interface: en0\n",
        )
        .unwrap();
        assert_eq!(observation.interface, "en0");
        assert_eq!(observation.gateway.as_deref(), Some("192.168.1.1"));
    }

    #[test]
    fn proxy_plan_prefers_the_matching_scheme() {
        let mut snapshot = snapshot();
        snapshot.system_proxy.https = Some(ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 7898,
        });
        snapshot.system_proxy.http = Some(ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 7899,
        });
        match plan_proxy(&snapshot, TraceProxyMode::System, "example.com", 443) {
            ProxyDecision::HttpConnect { endpoint, .. } => assert_eq!(endpoint.port, 7898),
            other => panic!("unexpected decision: {other:?}"),
        }
        match plan_proxy(&snapshot, TraceProxyMode::System, "example.com", 80) {
            ProxyDecision::HttpConnect { endpoint, .. } => assert_eq!(endpoint.port, 7899),
            other => panic!("unexpected decision: {other:?}"),
        }
        match plan_proxy(&snapshot, TraceProxyMode::System, "example.com", 443) {
            ProxyDecision::HttpConnect { .. } => {}
            other => panic!("unexpected decision: {other:?}"),
        }
    }

    #[test]
    fn pac_is_reported_not_bypassed() {
        let mut snapshot = snapshot();
        snapshot.system_proxy.pac_url = Some("http://127.0.0.1/proxy.pac".to_owned());
        assert!(matches!(
            plan_proxy(&snapshot, TraceProxyMode::System, "example.com", 443),
            ProxyDecision::PacConfigured { .. }
        ));
    }

    #[test]
    fn environment_mode_uses_environment_endpoints() {
        let mut snapshot = snapshot();
        snapshot.process_proxy.all = Some(ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 1080,
        });
        snapshot.process_proxy.all_scheme = Some(crate::snapshot::ProxyScheme::Socks5);
        assert!(matches!(
            plan_proxy(&snapshot, TraceProxyMode::Environment, "example.com", 443),
            ProxyDecision::Socks5 { .. }
        ));
        assert!(matches!(
            plan_proxy(&snapshot, TraceProxyMode::Direct, "example.com", 443),
            ProxyDecision::Direct
        ));
    }

    #[test]
    fn bypass_list_matches_domains_and_cidrs() {
        assert!(bypasses(&["example.com".to_owned()], "api.example.com"));
        assert!(!bypasses(&["example.com".to_owned()], "notexample.com"));
        assert!(bypasses(&["127.0.0.0/8".to_owned()], "127.0.0.1"));
        assert!(bypasses(&["*".to_owned()], "anything"));
    }

    #[tokio::test]
    async fn direct_trace_reports_a_real_tcp_connection() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            let _ = listener.accept().await;
        });
        let mut request =
            TraceRequest::parse(&format!("127.0.0.1:{}", address.port()), 443).unwrap();
        request.proxy_mode = TraceProxyMode::Direct;
        let trace = trace(&snapshot(), &request, &FixtureRunner).await.unwrap();
        assert!(matches!(
            trace.outcome,
            TraceOutcome::Connected {
                stage: TraceStage::Tcp,
                ..
            }
        ));
        assert_eq!(trace.egress_interface.as_deref(), Some("en0"));
    }

    #[tokio::test]
    async fn trace_through_a_local_http_proxy_is_a_proxy_path() {
        let echo = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let echo_address = echo.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = echo.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buffer = [0u8; 16];
                    if let Ok(read) = stream.read(&mut buffer).await {
                        let _ = stream.write_all(&buffer[..read]).await;
                    }
                });
            }
        });
        let proxy = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy_address = proxy.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = proxy.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut headers = Vec::new();
                    let mut byte = [0u8; 1];
                    while !headers.ends_with(b"\r\n\r\n") {
                        if stream.read_exact(&mut byte).await.is_err() {
                            return;
                        }
                        headers.push(byte[0]);
                    }
                    let text = String::from_utf8_lossy(&headers).into_owned();
                    let Some(target) = text
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .and_then(|value| value.parse::<SocketAddr>().ok())
                    else {
                        return;
                    };
                    let Ok(mut upstream) = tokio::net::TcpStream::connect(target).await else {
                        return;
                    };
                    let _ = stream
                        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                        .await;
                    let _ = tokio::io::copy_bidirectional(&mut stream, &mut upstream).await;
                });
            }
        });
        let mut snapshot = snapshot();
        snapshot.system_proxy.https = Some(ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: proxy_address.port(),
        });
        let mut request =
            TraceRequest::parse(&format!("127.0.0.1:{}", echo_address.port()), 443).unwrap();
        request.proxy_mode = TraceProxyMode::System;
        let trace = trace(&snapshot, &request, &FixtureRunner).await.unwrap();
        assert!(matches!(
            trace.outcome,
            TraceOutcome::Connected {
                stage: TraceStage::Proxy,
                ..
            }
        ));
        assert!(matches!(trace.proxy, ProxyDecision::HttpConnect { .. }));
    }

    #[tokio::test]
    async fn an_unresolvable_target_fails_at_dns_without_guessing() {
        let request = TraceRequest::parse("meshvia-trace.invalid:443", 443).unwrap();
        let trace = trace(&snapshot(), &request, &FixtureRunner).await.unwrap();
        assert!(matches!(
            trace.outcome,
            TraceOutcome::Failed {
                stage: TraceStage::Resolve,
                ..
            }
        ));
    }
}
