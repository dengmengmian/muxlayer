//! On-demand, bounded network checks. Evidence is allowlisted at collection.
use serde::Serialize;
use serde_json::{json, Value};
use std::net::SocketAddr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Normal,
    Warning,
    Error,
    Skipped,
    Unknown,
}
use State::*;

#[derive(Debug, Clone, Serialize)]
pub struct Check {
    pub key: &'static str,
    pub state: State,
    pub reason: &'static str,
    pub action: Option<&'static str>,
    pub evidence: Value,
}
impl Check {
    pub fn new(
        key: &'static str,
        state: State,
        reason: &'static str,
        action: Option<&'static str>,
        evidence: Value,
    ) -> Self {
        Self {
            key,
            state,
            reason,
            action,
            evidence,
        }
    }
    pub fn unknown(key: &'static str, reason: &'static str) -> Self {
        Self::new(key, Unknown, reason, None, json!({}))
    }
}

use crate::{
    config::{Profile, RuntimeMode, Target},
    service::NetworkService,
};
use meshvia_gateway::{inbound::RouteDecision, proxy::ProxyTarget, runtime::GatewayState};
use std::time::{Duration, Instant};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    time::timeout,
};

const HOSTS: [&str; 2] = ["example.com", "www.apple.com"];
const LIMIT: Duration = Duration::from_secs(5);

async fn http_code(stream: impl AsyncRead + Unpin) -> std::io::Result<u16> {
    use tokio::io::{AsyncBufReadExt, BufReader};
    let mut line = String::new();
    BufReader::new(stream.take(1024))
        .read_line(&mut line)
        .await?;
    let mut parts = line.split_ascii_whitespace();
    if line.ends_with("\r\n") && matches!(parts.next(), Some("HTTP/1.1" | "HTTP/1.0")) {
        if let Some(code) = parts
            .next()
            .and_then(|s| s.parse::<u16>().ok())
            .filter(|c| (100..600).contains(c))
        {
            return Ok(code);
        }
    }
    Err(std::io::ErrorKind::InvalidData.into())
}

async fn listener(address: SocketAddr) -> Check {
    if !address.ip().is_loopback() || address.port() == 0 {
        return Check::unknown("local", "unavailable");
    }
    let socks = async {
        let mut s = TcpStream::connect(address).await?;
        s.write_all(&[5, 1, 0]).await?;
        let mut response = [0; 2];
        s.read_exact(&mut response).await?;
        Ok::<_, std::io::Error>(response == [5, 0])
    };
    let http = async {
        let mut s = TcpStream::connect(address).await?;
        let host = HOSTS[0];
        s.write_all(format!("CONNECT {host}:443 HTTP/1.1\r\nHost: {host}:443\r\n\r\n").as_bytes())
            .await?;
        http_code(s).await
    };
    let (s, h) = tokio::join!(timeout(LIMIT, socks), timeout(LIMIT, http));
    let ok = matches!(s, Ok(Ok(true)));
    let code = h.as_ref().ok().and_then(|v| v.as_ref().ok()).copied();
    let (state, reason, action) = if matches!(&s,Ok(Err(e)) if e.kind()==std::io::ErrorKind::PermissionDenied)
    {
        (Unknown, "permission", None)
    } else if !ok {
        (Error, "protocol", Some("startup"))
    } else if code == Some(200) {
        (Normal, "listening", None)
    } else {
        (Unknown, "connectUnverified", Some("connections"))
    };
    Check::new(
        "local",
        state,
        reason,
        action,
        json!({"listen":address,"SOCKS5":ok,"HTTP CONNECT":code,"target":HOSTS[0],"socks_error":failure(s),"http_error":failure(h)}),
    )
}
fn failure<T>(result: Result<std::io::Result<T>, tokio::time::error::Elapsed>) -> Option<String> {
    match result {
        Err(_) => Some("timeout".into()),
        Ok(Err(e)) => Some(format!("{:?}", e.kind())),
        _ => None,
    }
}
async fn local(service: &NetworkService) -> Check {
    let status = service.runtime().status().await;
    match (status.state, status.listen) {
        (GatewayState::Running, Some(address)) => listener(address).await,
        (GatewayState::Disabled, _) => Check::new(
            "local",
            Warning,
            "stopped",
            Some("start"),
            json!({"service":status.state}),
        ),
        (GatewayState::Failed, _) => Check::new(
            "local",
            Error,
            "localFailed",
            Some("startup"),
            json!({"service":status.state,"error":status.error.map(|e|e.code.name())}),
        ),
        _ => Check::unknown("local", "changing"),
    }
}

fn access_result(attempts: &[Value]) -> Check {
    let good = attempts
        .iter()
        .filter(|v| {
            v["http"]
                .as_u64()
                .is_some_and(|status| (200..400).contains(&status))
                && v["tls"] == true
        })
        .count();
    let (state, reason, action) = if attempts.len() < 2 {
        (Unknown, "unavailable", None)
    } else if good == attempts.len() {
        (Normal, "accessible", None)
    } else if good > 0 {
        (Warning, "partial", Some("proxy"))
    } else if attempts.iter().any(|v| v["http"].is_number()) {
        (Warning, "restricted", Some("connections"))
    } else if attempts
        .iter()
        .any(|v| v["error"] == "PermissionDenied" || v["error"] == "permission_denied")
    {
        (Unknown, "permission", None)
    } else if attempts.iter().all(|v| v["error"] == "timeout") {
        (Error, "accessTimeout", Some("proxy"))
    } else {
        (Error, "forward", Some("proxy"))
    };
    Check::new("access", state, reason, action, json!({"targets":attempts}))
}

/// Reuse authenticated TLS probes. Only use the second independent destination
/// on failure, and check the local network once per failing batch.
pub(crate) async fn monitor(health: std::sync::Arc<meshvia_gateway::runtime::recovery::Recovery>) {
    use meshvia_gateway::runtime::recovery::Observation::*;
    let (epoch, routes) = health.batch(crate::util::now_ms());
    let mut pending = tokio::task::JoinSet::new();
    for route in routes {
        pending.spawn(async move {
            let mut reason = "forwarding";
            for host in HOSTS {
                let attempt = through(&route, host).await;
                if attempt["tls"] == true {
                    return (
                        route.outbound.id,
                        Verified(attempt["total_ms"].as_u64().unwrap_or_default()),
                    );
                }
                match attempt["error"].as_str() {
                    Some("authentication") => return (route.outbound.id, Failed("authentication")),
                    Some("dns_resolution_failed") => {
                        return (route.outbound.id, Inconclusive("dns"))
                    }
                    Some("permission_denied") => {
                        return (route.outbound.id, Inconclusive("permission"))
                    }
                    Some("timeout" | "connection_timeout") => reason = "timeout",
                    _ => {}
                }
            }
            (route.outbound.id, Failed(reason))
        });
    }
    let mut failed = vec![];
    while let Some(outcome) = pending.join_next().await {
        match outcome {
            Ok((id, Failed(reason))) if reason != "authentication" => failed.push((id, reason)),
            Ok((id, result)) => health.record(epoch, &id, result, crate::util::now_ms()),
            Err(error) => eprintln!("[network] health task failed: {error}"),
        }
    }
    if failed.is_empty() {
        return;
    }
    let (a, b) = tokio::join!(direct(HOSTS[0]), direct(HOSTS[1]));
    for (id, reason) in failed {
        let outcome = if a["peer"].is_string() || b["peer"].is_string() {
            Failed(reason)
        } else if a["stage"] == "system_dns" && b["stage"] == "system_dns" {
            Inconclusive("dns")
        } else {
            Inconclusive("offline")
        };
        health.record(epoch, &id, outcome, crate::util::now_ms());
    }
}

async fn through(route: &RouteDecision, host: &str) -> Value {
    let start = Instant::now();
    let Ok(target) = ProxyTarget::new(host, 443) else {
        return json!({"error":"target"});
    };
    let mut v = json!({"target":host,"node":safe_label(&route.outbound.label),"protocol":route.outbound.kind,"stage":"proxy"});
    let result = timeout(Duration::from_secs(9), async {
        let stream = route.connector.connect(&target).await.map_err(|e| {
            let detail = e.context.as_deref().unwrap_or_default();
            if detail.contains("rejected the supplied credentials")
                || detail.contains("requires authentication")
            {
                "authentication".to_owned()
            } else {
                e.code.name().to_string()
            }
        })?;
        v["tunnel_ms"] = json!(start.elapsed().as_millis());
        v["stage"] = json!("tls");
        let name = rustls_pki_types::ServerName::try_from(host.to_string())
            .map_err(|_| "name".to_string())?;
        let tls = tokio_rustls::TlsConnector::from(crate::dns::dot_tls_config());
        let handshake = Instant::now();
        let mut stream = tls
            .connect(name, stream)
            .await
            .map_err(|e| format!("{:?}", e.kind()))?;
        v["tls"] = json!(true);
        v["tls_ms"] = json!(handshake.elapsed().as_millis());
        v["stage"] = json!("http");
        stream
            .write_all(
                format!("HEAD / HTTP/1.1\r\nHost: {host}\r\nConnection: close\r\n\r\n").as_bytes(),
            )
            .await
            .map_err(|e| format!("{:?}", e.kind()))?;
        http_code(stream)
            .await
            .map_err(|e| format!("{:?}", e.kind()))
    })
    .await;
    match result {
        Ok(Ok(code)) => v["http"] = json!(code),
        Ok(Err(code)) => v["error"] = json!(code),
        Err(_) => v["error"] = json!("timeout"),
    }
    v["total_ms"] = json!(start.elapsed().as_millis());
    v
}

fn safe_label(label: &str) -> String {
    if label.contains(['@', '/', '?', '=', '&', '#']) || label.chars().any(char::is_control) {
        "…".to_owned()
    } else {
        label.chars().take(100).collect()
    }
}

async fn proxy_checks(service: &NetworkService, profile: &Profile, send: &(impl Fn(Check) + Sync)) {
    let runtime = service.runtime();
    let bypass = profile.runtime.mode == RuntimeMode::Direct;
    let skip = |reason| {
        for key in ["node", "access"] {
            send(Check::new(key, Skipped, reason, None, json!({})))
        }
    };
    let Some(routes) = runtime.diagnostic_routes() else {
        send(Check::new(
            "rules",
            Unknown,
            "inactive",
            Some("rules"),
            json!({"mode":profile.runtime.mode,"rules":profile.rules.len()}),
        ));
        skip(if bypass { "direct" } else { "inactive" });
        return;
    };
    let recovery = runtime.recovery_view();
    let rules = async {
        let Ok(target) = ProxyTarget::new(HOSTS[0], 443) else {
            return Check::unknown("rules", "unavailable");
        };
        let mut evidence = json!({"mode":profile.runtime.mode,"target":target.host,"default":safe_label(&profile.runtime.default_target.label(profile)),"app_policies":profile.app_policies.len()});
        evidence["recovery"] = json!(&recovery);
        let result = timeout(LIMIT, routes.rules.route(&target)).await;
        match result {
            Ok(Ok(d)) => {
                evidence["rule"] = json!(safe_label(&d.rule.label));
                evidence["priority"] = json!(profile
                    .rules
                    .iter()
                    .position(|r| r.id == d.rule.id)
                    .map(|i| i + 1));
                evidence["expected"] = json!(safe_label(&d.outbound.label));
                Check::new("rules", Normal, "preview", None, evidence)
            }
            Ok(Err(f)) => {
                use meshvia_gateway::inbound::RouteFailureKind::*;
                evidence["error"] = json!(f.error.code.name());
                evidence["rule"] = json!(f.rule.map(|r| safe_label(&r.label)));
                if f.kind == RuleRejected {
                    Check::new("rules", Warning, "rejected", Some("rules"), evidence)
                } else {
                    Check::new("rules", Unknown, "ruleUnknown", Some("rules"), evidence)
                }
            }
            Err(_) => Check::unknown("rules", "timeout"),
        }
    };
    let path = async {
        if bypass {
            skip("direct");
            return;
        }
        if let Some(view) = &recovery {
            if matches!(view.state, "fallback" | "blocked") && view.unavailable > 0 {
                send(Check::new(
                    "node",
                    Warning,
                    view.state,
                    Some("proxy"),
                    json!({"mode":profile.runtime.mode,"recovery":view}),
                ));
                send(Check::new("access", Skipped, view.state, None, json!({})));
                return;
            }
        }
        let route = match &routes.default {
            Ok(route) if route.outbound.kind != "direct" => route,
            Ok(_) => {
                skip(if profile.nodes.is_empty() {
                    "noNodes"
                } else {
                    "noProxy"
                });
                return;
            }
            Err(f) => {
                send(Check::new(
                    "node",
                    if matches!(profile.runtime.default_target, Target::Reject) {
                        Skipped
                    } else {
                        Warning
                    },
                    "noRoute",
                    Some("proxy"),
                    json!({"error":f.error.code.name()}),
                ));
                send(Check::new("access", Skipped, "dependency", None, json!({})));
                return;
            }
        };
        // Both requests use the same frozen outbound. A tunnel alone proves
        // neither authentication nor delivery (notably for encrypted streams).
        let (a, b) = tokio::join!(through(route, HOSTS[0]), through(route, HOSTS[1]));
        let attempts = [a, b];
        let node = json!({"node":safe_label(&route.outbound.label),"protocol":route.outbound.kind,"attempts":attempts});
        let opened = attempts.iter().any(|v| v["tunnel_ms"].is_number());
        let tls = attempts.iter().any(|v| v["tls"] == true);
        let subscription = crate::compile::compile_profile(profile)
            .ok()
            .and_then(|compiled| {
                profile.nodes.iter().find(|node| {
                    compiled.node_outbound_ids.get(&node.id) == Some(&route.outbound.id)
                })
            })
            .and_then(|node| node.subscription_id.as_deref())
            .and_then(|id| profile.subscription(id));
        let (state, reason) = if tls {
            if recovery
                .as_ref()
                .is_some_and(|view| view.state == "switched")
            {
                (Normal, "switched")
            } else if subscription
                .and_then(|sub| sub.usage.as_ref()?.expire_at)
                .is_some_and(|ts| ts > 0 && ts as u64 <= crate::util::now_ms() / 1000)
            {
                (Warning, "expired")
            } else if let Some(error) = subscription.and_then(|sub| sub.last_error.as_deref()) {
                (
                    Warning,
                    if error == "订阅请求失败" {
                        "unreachable"
                    } else {
                        "cached"
                    },
                )
            } else {
                (Normal, "nodeVerified")
            }
        } else if attempts.iter().any(|v| v["error"] == "authentication") {
            (Warning, "authentication")
        } else if opened {
            (Unknown, "tunnelOnly")
        } else if attempts.iter().any(|v| v["error"] == "permission_denied") {
            (Unknown, "permission")
        } else if attempts
            .iter()
            .all(|v| v["error"] == "timeout" || v["error"] == "connection_timeout")
        {
            (Warning, "nodeTimeout")
        } else {
            (Warning, "nodeFailed")
        };
        send(Check::new(
            "node",
            state,
            reason,
            if tls { None } else { Some("proxy") },
            node,
        ));
        if opened {
            send(access_result(&attempts))
        } else {
            send(Check::new("access", Skipped, "dependency", None, json!({})))
        }
    };
    tokio::join!(async { send(rules.await) }, path);
}

async fn direct(host: &str) -> Value {
    let start = Instant::now();
    let mut evidence = json!({"target":host,"port":443,"stage":"system_dns"});
    let result = timeout(LIMIT, async {
        let addresses = tokio::net::lookup_host((host, 443))
            .await?
            .take(8)
            .collect::<Vec<_>>();
        evidence["addresses"] = json!(addresses);
        evidence["stage"] = json!("tcp");
        let tcp = Instant::now();
        let stream = TcpStream::connect(&addresses[..]).await?;
        evidence["tcp_ms"] = json!(tcp.elapsed().as_millis());
        evidence["peer"] = json!(stream.peer_addr()?);
        Ok::<_, std::io::Error>(())
    })
    .await;
    evidence["total_ms"] = json!(start.elapsed().as_millis());
    evidence["error"] = json!(failure(result));
    evidence
}

async fn dns_test(service: &NetworkService, host: &str) -> Value {
    let dns = service.dns();
    let config = dns.config();
    let record = |number: u16, kind: &'static str, enabled: bool| {
        let dns = dns.clone();
        async move {
            if !enabled {
                return None;
            }
            let start = Instant::now();
            let mut item = json!({"type":kind});
            match timeout(LIMIT, dns.resolve_record(host, number, None, false)).await {
                Ok(Ok(answer)) => {
                    item["cached"] = json!(answer.cached);
                    item["source"] = json!(safe_label(&answer.source));
                    item["addresses"] = json!(answer.addresses);
                    item["rcode"] = json!(answer.rcode);
                }
                Ok(Err(error)) => item["error"] = json!(error.code),
                Err(_) => item["error"] = json!("timeout"),
            }
            item["ms"] = json!(start.elapsed().as_millis());
            Some(item)
        }
    };
    let (v4, v6) = tokio::join!(record(1, "A", config.ipv4), record(28, "AAAA", config.ipv6));
    let records = [v4, v6].into_iter().flatten().collect::<Vec<_>>();
    json!({"query":host,"records":records})
}

pub async fn run(service: &NetworkService, profile: &Profile, send: impl Fn(Check) + Sync) {
    let dns = async {
        let (a, b) = tokio::join!(dns_test(service, HOSTS[0]), dns_test(service, HOSTS[1]));
        let results = [a, b];
        let cfg = &profile.dns;
        let records = results
            .iter()
            .filter_map(|v| v["records"].as_array())
            .collect::<Vec<_>>();
        let count = records
            .iter()
            .filter(|rows| {
                rows.iter().any(|v| {
                    v["rcode"] == 0 && v["addresses"].as_array().is_some_and(|a| !a.is_empty())
                })
            })
            .count();
        let unsupported = records.iter().flat_map(|r| r.iter()).any(|v| {
            matches!(
                v["error"].as_str(),
                Some("dns_via_outbound_unsupported" | "permission_denied")
            )
        });
        let partial = records
            .iter()
            .flat_map(|r| r.iter())
            .any(|v| v["error"].is_string() || v["rcode"] != 0);
        let (state, reason) = match count {
            2 if !partial => (Normal, "resolved"),
            1 | 2 => (Warning, "someDns"),
            _ if unsupported || (!cfg.ipv4 && !cfg.ipv6) => (Unknown, "unavailable"),
            _ => (Error, "resolution"),
        };
        let servers = cfg
            .servers
            .iter()
            .map(|s| {
                let host = url::Url::parse(&s.address)
                    .ok()
                    .and_then(|u| u.host_str().map(str::to_owned))
                    .unwrap_or_else(|| safe_label(&s.address));
                json!({"protocol":s.protocol,"host":host})
            })
            .collect::<Vec<_>>();
        send(Check::new(
            "dns",
            state,
            reason,
            if state == Normal { None } else { Some("dns") },
            json!({"A":cfg.ipv4,"AAAA":cfg.ipv6,"servers":servers,"fake_ip":cfg.fake_ip,"split":cfg.split.len(),"queries":results}),
        ));
    };
    let links = async {
        let (a, b, environment) = tokio::join!(
            direct(HOSTS[0]),
            direct(HOSTS[1]),
            timeout(LIMIT, service.tun_coexistence_status())
        );
        let probes = [a, b];
        let count = probes.iter().filter(|v| v["peer"].is_string()).count();
        let (state, reason) = match count {
            2 => (Normal, "online"),
            1 => (Warning, "someDirect"),
            _ if probes.iter().any(|v| v["error"] == "PermissionDenied") => (Unknown, "permission"),
            _ if probes.iter().all(|v| v["stage"] == "system_dns") => (Unknown, "dnsRequired"),
            _ => (Warning, "offline"),
        };
        let mut evidence = json!({"tcp":probes});
        match environment {
            Ok(Ok(view)) => {
                evidence["physical_default"] = json!(view.physical_egress);
                evidence["interfaces"] =
                    json!(view.interfaces.iter().filter(|i| i.up).collect::<Vec<_>>());
                let findings=view.findings.iter().map(|f|json!({"scenario":f.scenario,"class":f.classification,"blocking":f.blocking,"routes":f.evidence.iter().map(|e|json!({"interface":e.interface,"prefix":e.destination_prefix,"existing":e.existing_next_hop,"planned":e.planned_next_hop,"owner":e.owner,"conflict":e.conflict_type})).collect::<Vec<_>>()})).collect::<Vec<_>>();
                let (s, r) = match view.classification.as_str() {
                    "no_conflict" if !view.physical_egress.is_empty() => (Normal, "compatible"),
                    "partial" | "explicit" => (Warning, "conflict"),
                    _ => (Unknown, "uncertain"),
                };
                send(Check::new(
                    "compatibility",
                    s,
                    r,
                    if s == Normal { None } else { Some("takeover") },
                    json!({"vpn":view.detected_vpns.iter().filter(|p|p.running).map(|p|safe_label(&p.name)).collect::<Vec<_>>(),"system_proxy_observed":view.system_proxy.observed,"pac":view.system_proxy.pac_url.is_some(),"strategy":view.strategy,"classification":view.classification,"findings":findings,"preserved":view.preserved_routes,"capture":view.capture_routes,"dns":view.dns_resolvers,"private_dns":view.preserved_dns,"reconcile":view.reconcile.state}),
                ));
            }
            Ok(Err(e)) => send(Check::new(
                "compatibility",
                Unknown,
                "uncertain",
                Some("takeover"),
                json!({"error":e.code}),
            )),
            Err(_) => send(Check::unknown("compatibility", "timeout")),
        }
        send(Check::new("internet", state, reason, None, evidence));
    };
    tokio::join!(
        links,
        dns,
        async { send(local(service).await) },
        proxy_checks(service, profile, &send)
    );
}
#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::TcpListener,
    };
    #[tokio::test]
    async fn diagnosis_reports_dns_record_type_source_and_response_code() {
        let dir = std::env::temp_dir().join(format!(
            "muxlayer-check-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir(&dir).unwrap();
        let service = NetworkService::open_with(
            &dir,
            std::sync::Arc::new(crate::secret::MemorySecretStore::default()),
            meshvia_desktop::SystemProxyManager::new(&dir),
        )
        .unwrap();
        let mut config = service.dns().config();
        config
            .hosts
            .insert("example.test".into(), vec!["192.0.2.1".into()]);
        config.ipv6 = false;
        service.dns().update_config(config);
        let answer = dns_test(&service, "example.test").await;
        drop(service);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(answer["records"][0]["type"], "A");
        assert_eq!(answer["records"][0]["rcode"], 0);
        assert_eq!(answer["records"][0]["addresses"][0], "192.0.2.1");
        assert_eq!(answer["records"].as_array().unwrap().len(), 1);
    }
    #[test]
    fn diagnosis_permission_errors_are_not_forwarding_failures() {
        let denied = json!({"stage":"tls","error":"PermissionDenied"});
        assert_eq!(access_result(&[denied.clone(), denied]).state, Unknown);
    }
    #[test]
    fn multiple_targets_and_protocol_stages_bound_the_conclusion() {
        let ok = json!({"http":200,"tls":true});
        let timeout = json!({"stage":"tls","error":"timeout"});
        assert_eq!(access_result(&[ok.clone(), timeout.clone()]).state, Warning);
        assert_eq!(access_result(&[timeout.clone(), timeout]).state, Error);
        assert_eq!(access_result(&[ok.clone(), ok]).state, Normal);
        assert_eq!(
            access_result(&[json!({"http":403}), json!({"http":500})]).state,
            Warning
        );
        assert_eq!(access_result(&[]).state, Unknown);
    }
    #[tokio::test]
    async fn local_checker_requires_two_real_protocol_replies() {
        for success in [false, true] {
            let socket = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
            let address = socket.local_addr().unwrap();
            let server = tokio::spawn(async move {
                for _ in 0..2 {
                    let (mut stream, _) = socket.accept().await.unwrap();
                    let mut data = [0; 256];
                    let n = stream.read(&mut data).await.unwrap();
                    if data[..n].starts_with(b"CONNECT ") {
                        stream
                            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                            .await
                            .unwrap();
                    } else {
                        assert_eq!(&data[..n], &[5, 1, 0]);
                        stream
                            .write_all(if success { &[5, 0] } else { &[5, 255] })
                            .await
                            .unwrap();
                    }
                }
            });
            let result = listener(address).await;
            assert_eq!(result.state, if success { Normal } else { Error });
            server.await.unwrap();
        }
    }
}

#[cfg(test)]
#[tokio::test]
async fn diagnosis_no_nodes_is_a_normal_direct_route() {
    let dir = std::env::temp_dir().join(format!(
        "muxlayer-empty-check-{}-{}",
        std::process::id(),
        crate::util::now_ms()
    ));
    let service = NetworkService::open_with(
        &dir,
        std::sync::Arc::new(crate::secret::MemorySecretStore::default()),
        meshvia_desktop::SystemProxyManager::new(&dir),
    )
    .unwrap();
    service.connect_local_only().await.unwrap();
    let checks = std::sync::Mutex::new(vec![]);
    proxy_checks(&service, &service.get_active_profile().unwrap(), &|v| {
        checks.lock().unwrap().push(v)
    })
    .await;
    service.set_connected(false, false).await.unwrap();
    drop(service);
    std::fs::remove_dir_all(dir).unwrap();
    let checks = checks.into_inner().unwrap();
    assert!(checks
        .iter()
        .any(|c| c.key == "node" && c.reason == "noNodes" && c.state == Skipped));
    assert!(checks
        .iter()
        .any(|c| c.key == "rules" && c.evidence["recovery"]["state"] == "direct"));
}
