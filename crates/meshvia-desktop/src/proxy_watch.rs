//! Bounded automatic discovery of local proxy exits.
//!
//! The watcher observes only what the platform already reports: loopback
//! listeners, the configured system proxy, interfaces and default routes. It
//! never scans a LAN or the public internet. A candidate is displayed only
//! after a real HTTP CONNECT or SOCKS5 handshake; discovering it never
//! authorizes, enables or selects it. Adoption is an explicit user action in
//! the desktop layer.
//!
//! Resource use is bounded: at most `MAX_CANDIDATES` endpoints, two protocol
//! probes each, a fixed probe timeout, one verification at a time, and a
//! health refresh interval with debounce. Interface, system-proxy and listener
//! changes advance a fingerprint; only a stable fingerprint is verified.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use meshvia_gateway::macos::{self, SystemCommandRunner};
use meshvia_gateway::proxy::{self, ProxyHandshake, ProxyProbe, ProxyTarget};
use meshvia_gateway::runtime::{GatewayConfig, GatewayOutboundKind, GatewayRuntime};
use meshvia_gateway::snapshot::{NetworkSnapshot, ProxyEndpoint};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use tokio::task::JoinSet;

const MAX_CANDIDATES: usize = 32;
const MAX_ADOPTED_PROBES: usize = 8;
const PROBE_TIMEOUT: Duration = Duration::from_millis(1_500);
const HEALTH_INTERVAL_MS: u64 = 60_000;
const DISCOVERY_TARGET: (&str, u16) = ("example.com", 443);

#[derive(Debug, Clone, Serialize)]
pub struct DiscoveredProxy {
    /// Stable identity derived from the endpoint. Re-registration of the same
    /// listener never creates a second candidate.
    pub id: String,
    pub label: String,
    pub endpoint: ProxyEndpoint,
    /// `listener:<process>` and/or `system_proxy:<scheme>`.
    pub sources: Vec<String>,
    /// Protocols that passed a real handshake. Empty means discovered but not
    /// independently usable; the UI must not present it as available.
    pub protocols: Vec<String>,
    pub available: bool,
    /// The listener answered with an authentication challenge. It is reachable
    /// but unusable without credentials, so the UI must not show it as a
    /// failed or unavailable node.
    pub requires_auth: bool,
    pub latency_ms: Option<u64>,
    pub detail: String,
    /// The configured outbound this candidate was explicitly adopted into, if
    /// any. Discovery never fills this field by itself.
    pub adopted_outbound: Option<String>,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GatewayDiscoveryView {
    pub generation: u64,
    pub candidates: Vec<DiscoveredProxy>,
    pub detail: String,
    pub limitations: Vec<String>,
    pub updated_at_ms: u64,
}

struct WatchState {
    generation: u64,
    applied_fingerprint: String,
    pending_fingerprint: Option<String>,
    candidates: Vec<DiscoveredProxy>,
    detail: String,
    limitations: Vec<String>,
    next_health_at_ms: u64,
    updated_at_ms: u64,
}

pub struct ProxyWatcher {
    state: Mutex<WatchState>,
}

impl ProxyWatcher {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            state: Mutex::new(WatchState {
                generation: 0,
                applied_fingerprint: String::new(),
                pending_fingerprint: None,
                candidates: Vec::new(),
                detail: "proxy discovery has not run yet".to_owned(),
                limitations: limitations(),
                next_health_at_ms: 0,
                updated_at_ms: 0,
            }),
        })
    }

    /// One bounded observation. The caller drives the cadence; this function
    /// never sleeps and never starts a second concurrent verification.
    pub async fn tick(
        &self,
        gateway: Arc<GatewayRuntime>,
        config: GatewayConfig,
        self_listen: Option<SocketAddr>,
    ) {
        let now = now_ms();
        let (applied, pending, next_health) = {
            let state = self.state.lock().await;
            (
                state.applied_fingerprint.clone(),
                state.pending_fingerprint.clone(),
                state.next_health_at_ms,
            )
        };
        let snapshot = match macos::collect(&SystemCommandRunner, None).await {
            Ok(snapshot) => snapshot,
            Err(error) => {
                let mut state = self.state.lock().await;
                state.detail = format!("network observation failed: {}", error.code.name());
                state.updated_at_ms = now_ms();
                return;
            }
        };
        let inputs = candidate_inputs(&snapshot, self_listen);
        let fingerprint = input_fingerprint(&inputs, &snapshot);

        if fingerprint != applied {
            if pending.as_deref() != Some(fingerprint.as_str()) {
                // Debounce: require the same observation on two consecutive
                // ticks before opening any probe connection.
                let mut state = self.state.lock().await;
                state.pending_fingerprint = Some(fingerprint);
                state.updated_at_ms = now_ms();
                return;
            }
        } else {
            if now < next_health {
                let mut state = self.state.lock().await;
                state.pending_fingerprint = None;
                state.updated_at_ms = now_ms();
                return;
            }
        }

        let endpoints: Vec<ProxyEndpoint> =
            inputs.iter().map(|input| input.endpoint.clone()).collect();
        let target = ProxyTarget::new(DISCOVERY_TARGET.0, DISCOVERY_TARGET.1)
            .expect("the fixed discovery target is valid");
        let probes = proxy::verify_endpoints(&endpoints, &target, PROBE_TIMEOUT).await;
        let candidates = build_candidates(&inputs, &probes, now_ms());

        // Adopted outbounds are refreshed with a real probe of their own
        // configured protocol. This updates the single registry health that
        // the gateway view already displays.
        refresh_adopted(gateway, &config).await;

        let mut state = self.state.lock().await;
        let changed = candidate_signature(&state.candidates) != candidate_signature(&candidates);
        let detail = summarize_change(&state.candidates, &candidates);
        if changed {
            state.generation = state.generation.saturating_add(1);
        }
        state.candidates = candidates;
        state.detail = detail;
        state.applied_fingerprint = fingerprint;
        state.pending_fingerprint = None;
        state.limitations = limitations();
        state.next_health_at_ms = now_ms().saturating_add(HEALTH_INTERVAL_MS);
        state.updated_at_ms = now_ms();
    }

    pub async fn view(&self, config: &GatewayConfig) -> GatewayDiscoveryView {
        let state = self.state.lock().await;
        let candidates = state
            .candidates
            .iter()
            .map(|candidate| {
                let adopted_outbound = config
                    .outbounds
                    .iter()
                    .find(|outbound| {
                        outbound.endpoint == candidate.endpoint
                            && matches!(
                                outbound.kind,
                                GatewayOutboundKind::HttpConnect | GatewayOutboundKind::Socks5
                            )
                            && candidate
                                .protocols
                                .iter()
                                .any(|protocol| protocol == outbound.kind.as_str())
                    })
                    .map(|outbound| outbound.id.clone());
                DiscoveredProxy {
                    adopted_outbound,
                    ..candidate.clone()
                }
            })
            .collect();
        GatewayDiscoveryView {
            generation: state.generation,
            candidates,
            detail: state.detail.clone(),
            limitations: state.limitations.clone(),
            updated_at_ms: state.updated_at_ms,
        }
    }

    pub async fn candidate(&self, id: &str) -> Option<DiscoveredProxy> {
        self.state
            .lock()
            .await
            .candidates
            .iter()
            .find(|candidate| candidate.id == id)
            .cloned()
    }
}

#[derive(Debug, Clone)]
struct CandidateInput {
    endpoint: ProxyEndpoint,
    label: String,
    sources: Vec<String>,
    /// A known proxy process or the configured system proxy. An unrecognized
    /// process is shown only after a real handshake proves it is a proxy.
    plausible: bool,
}

/// Process names are hints, never authorization. They keep a known provider
/// visible before it answers a handshake, while unrecognized services are
/// filtered out to avoid presenting every local TCP listener as a proxy.
const PROXY_PROCESS_HINTS: &[&str] = &[
    "efanapp",
    "outline",
    "clash",
    "mihomo",
    "surge",
    "shadowsocks",
    "ss-local",
    "sslocal",
    "ss-server",
    "v2ray",
    "xray",
    "sing-box",
    "hysteria",
    "trojan",
    "privoxy",
    "tinyproxy",
    "proxy",
    "vpn",
];

fn process_is_proxy(process: &str) -> bool {
    let lower = process.to_ascii_lowercase();
    PROXY_PROCESS_HINTS.iter().any(|hint| lower.contains(hint))
}

fn candidate_inputs(
    snapshot: &NetworkSnapshot,
    self_listen: Option<SocketAddr>,
) -> Vec<CandidateInput> {
    let mut by_endpoint: BTreeMap<String, CandidateInput> = BTreeMap::new();
    for listener in &snapshot.proxy_listeners {
        if !listener.loopback {
            continue;
        }
        if self_listen.is_some_and(|listen| listen == listener.address) {
            // A proxy loop must not be presented as its own exit.
            continue;
        }
        if listener.process.to_ascii_lowercase().contains("meshvia") {
            continue;
        }
        let endpoint = ProxyEndpoint {
            host: listener.address.ip().to_string(),
            port: listener.address.port(),
        };
        let source = format!("listener:{}", listener.process);
        let process = listener.process.trim();
        let plausible = process_is_proxy(process);
        by_endpoint
            .entry(endpoint.label())
            .and_modify(|input| {
                input.plausible |= plausible;
                if !input.sources.contains(&source) {
                    input.sources.push(source.clone());
                }
            })
            .or_insert_with(|| CandidateInput {
                label: if process.is_empty() {
                    endpoint.label()
                } else {
                    format!("{process} {}", endpoint.label())
                },
                endpoint,
                sources: vec![source],
                plausible,
            });
    }
    for (scheme, endpoint) in snapshot.system_proxy.endpoints() {
        if endpoint.port == 0 {
            continue;
        }
        if self_listen.is_some_and(|listen| {
            listen.port() == endpoint.port
                && (endpoint.host == "localhost"
                    || endpoint
                        .host
                        .parse::<std::net::IpAddr>()
                        .map(|ip| ip.is_loopback())
                        .unwrap_or(false))
        }) {
            continue;
        }
        let source = format!("system_proxy:{scheme}");
        by_endpoint
            .entry(endpoint.label())
            .and_modify(|input| {
                input.plausible = true;
                if !input.sources.contains(&source) {
                    input.sources.push(source.clone());
                }
            })
            .or_insert_with(|| CandidateInput {
                label: format!("system proxy {scheme} {}", endpoint.label()),
                endpoint: endpoint.clone(),
                sources: vec![source],
                plausible: true,
            });
    }
    let mut inputs: Vec<CandidateInput> = by_endpoint.into_values().collect();
    // Plausible proxies are kept first so the 32-entry bound can never hide
    // efanapp/Outline behind unrelated services with lower port numbers.
    inputs.sort_by_key(|input| (!input.plausible, input.endpoint.label()));
    inputs.truncate(MAX_CANDIDATES);
    inputs
        .into_iter()
        .map(|mut input| {
            input.label = truncate(&input.label, 64);
            input.sources.sort();
            input
        })
        .collect()
}

fn input_fingerprint(inputs: &[CandidateInput], snapshot: &NetworkSnapshot) -> String {
    let mut hasher = Sha256::new();
    for input in inputs {
        hasher.update(input.endpoint.label().as_bytes());
        hasher.update([0]);
        for source in &input.sources {
            hasher.update(source.as_bytes());
            hasher.update([0]);
        }
    }
    for interface in &snapshot.interfaces {
        hasher.update(interface.name.as_bytes());
        hasher.update([interface.up as u8, interface.running as u8]);
        for address in &interface.addresses {
            hasher.update(address.address.to_string().as_bytes());
            hasher.update([address.prefix_len]);
        }
    }
    for route in &snapshot.default_routes {
        hasher.update(route.interface.as_bytes());
        hasher.update(route.gateway.as_deref().unwrap_or("").as_bytes());
    }
    for (scheme, endpoint) in snapshot.system_proxy.endpoints() {
        hasher.update(scheme.as_bytes());
        hasher.update(endpoint.label().as_bytes());
    }
    hex::encode(hasher.finalize())
}

fn endpoint_has_verified_probe(probes: &[ProxyProbe], endpoint: &ProxyEndpoint) -> bool {
    probes.iter().any(|probe| {
        probe.endpoint.host == endpoint.host
            && probe.endpoint.port == endpoint.port
            && probe.handshake == ProxyHandshake::Available
            && probe.tcp_connect_supported
    })
}

fn build_candidates(
    inputs: &[CandidateInput],
    probes: &[ProxyProbe],
    now_ms: u64,
) -> Vec<DiscoveredProxy> {
    inputs
        .iter()
        .filter(|input| input.plausible || endpoint_has_verified_probe(probes, &input.endpoint))
        .map(|input| {
            let mut protocols = BTreeSet::new();
            let mut latency_ms: Option<u64> = None;
            let mut details = Vec::new();
            let mut requires_auth = false;
            for probe in probes.iter().filter(|probe| {
                probe.endpoint.host == input.endpoint.host
                    && probe.endpoint.port == input.endpoint.port
            }) {
                if probe.handshake == ProxyHandshake::Available && probe.tcp_connect_supported {
                    protocols.insert(probe.protocol.as_str().to_owned());
                    latency_ms = Some(
                        latency_ms
                            .unwrap_or(u64::MAX)
                            .min(probe.latency_ms.unwrap_or(u64::MAX)),
                    );
                } else {
                    // A 407 proves the listener is a proxy; only the
                    // credentials are missing. Reporting it as "unavailable"
                    // would send the user to the wrong fix.
                    if matches!(
                        probe.handshake,
                        ProxyHandshake::AuthenticationRequired
                            | ProxyHandshake::AuthenticationFailed
                    ) {
                        requires_auth = true;
                    }
                    if !details.contains(&probe.detail) {
                        details.push(probe.detail.clone());
                    }
                }
            }
            let protocols: Vec<String> = protocols.into_iter().collect();
            let available = !protocols.is_empty();
            let detail = if available {
                format!("real handshake: {}", protocols.join(", "))
            } else if requires_auth {
                "需要认证：该监听是代理，但缺少可用的用户名和密码".to_owned()
            } else {
                format!(
                    "no verified HTTP CONNECT or SOCKS5 handshake{}",
                    details
                        .first()
                        .map(|detail| format!(": {detail}"))
                        .unwrap_or_default()
                )
            };
            let digest = Sha256::digest(input.endpoint.label().as_bytes());
            DiscoveredProxy {
                id: format!("pc_{}", hex::encode(&digest[..8])),
                label: input.label.clone(),
                endpoint: input.endpoint.clone(),
                sources: input.sources.clone(),
                protocols,
                available,
                requires_auth,
                latency_ms: latency_ms.filter(|latency| *latency != u64::MAX),
                detail: truncate(&detail, 240),
                adopted_outbound: None,
                updated_at_ms: now_ms,
            }
        })
        .collect()
}

fn candidate_signature(candidates: &[DiscoveredProxy]) -> Vec<(String, bool, Vec<String>)> {
    candidates
        .iter()
        .map(|candidate| {
            (
                candidate.id.clone(),
                candidate.available,
                candidate.protocols.clone(),
            )
        })
        .collect()
}

fn summarize_change(before: &[DiscoveredProxy], after: &[DiscoveredProxy]) -> String {
    let before: BTreeMap<&str, (bool, &[String])> = before
        .iter()
        .map(|candidate| {
            (
                candidate.label.as_str(),
                (candidate.available, candidate.protocols.as_slice()),
            )
        })
        .collect();
    let after_map: BTreeMap<&str, (bool, &[String])> = after
        .iter()
        .map(|candidate| {
            (
                candidate.label.as_str(),
                (candidate.available, candidate.protocols.as_slice()),
            )
        })
        .collect();
    let added: Vec<&str> = after_map
        .keys()
        .filter(|label| !before.contains_key(*label))
        .copied()
        .collect();
    let removed: Vec<&str> = before
        .keys()
        .filter(|label| !after_map.contains_key(*label))
        .copied()
        .collect();
    let changed: Vec<&str> = after_map
        .iter()
        .filter(|(label, state)| {
            before
                .get(*label)
                .is_some_and(|previous| previous != *state)
        })
        .map(|(label, _)| *label)
        .collect();
    if added.is_empty() && removed.is_empty() && changed.is_empty() {
        return "no proxy changes".to_owned();
    }
    format!(
        "added [{}]; removed [{}]; changed [{}]",
        added.join(", "),
        removed.join(", "),
        changed.join(", ")
    )
}

async fn refresh_adopted(gateway: Arc<GatewayRuntime>, config: &GatewayConfig) {
    let target = match ProxyTarget::new(DISCOVERY_TARGET.0, DISCOVERY_TARGET.1) {
        Ok(target) => target,
        Err(_) => return,
    };
    let mut tasks = JoinSet::new();
    for outbound in config
        .outbounds
        .iter()
        .filter(|outbound| {
            matches!(
                outbound.kind,
                GatewayOutboundKind::HttpConnect | GatewayOutboundKind::Socks5
            )
        })
        .take(MAX_ADOPTED_PROBES)
    {
        let config = config.clone();
        let id = outbound.id.clone();
        let target = target.clone();
        let gateway = gateway.clone();
        tasks.spawn(async move {
            let _ = gateway.probe_outbound(&config, Some(&id), &target).await;
        });
    }
    while tasks.join_next().await.is_some() {}
}

fn limitations() -> Vec<String> {
    vec![
        "only loopback listeners and the configured system proxy are observed; no LAN or public scan"
            .to_owned(),
        "a successful protocol handshake proves connectivity, not authorization or enablement"
            .to_owned(),
        "third-party configuration and private keys are not read".to_owned(),
        "the gateway's own listener is excluded to avoid presenting a proxy loop as an exit"
            .to_owned(),
    ]
}

fn truncate(value: &str, limit: usize) -> String {
    if value.chars().count() <= limit {
        return value.to_owned();
    }
    value.chars().take(limit).collect()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use meshvia_gateway::proxy::ProxyProtocol;

    fn probe(protocol: ProxyProtocol, endpoint: &ProxyEndpoint, available: bool) -> ProxyProbe {
        ProxyProbe {
            protocol,
            endpoint: endpoint.clone(),
            target: ProxyTarget::new("example.com", 443).unwrap(),
            handshake: if available {
                ProxyHandshake::Available
            } else {
                ProxyHandshake::Rejected
            },
            tcp_reachable: true,
            tcp_connect_supported: available,
            udp_supported: None,
            latency_ms: Some(if available { 4 } else { 200 }),
            detail: if available {
                "accepted".to_owned()
            } else {
                "rejected".to_owned()
            },
            observed_at_ms: 1,
        }
    }

    fn input(endpoint: ProxyEndpoint, process: &str) -> CandidateInput {
        CandidateInput {
            label: format!("{process} {}", endpoint.label()),
            sources: vec![format!("listener:{process}")],
            endpoint,
            plausible: process_is_proxy(process),
        }
    }

    #[test]
    fn unrecognized_services_are_hidden_unless_a_handshake_proves_them() {
        let efanapp = ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 7898,
        };
        let nginx = ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 18082,
        };
        let api = ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 10001,
        };
        let inputs = vec![
            input(efanapp.clone(), "efanapp"),
            input(nginx.clone(), "nginx"),
            input(api.clone(), "api"),
        ];
        let probes = vec![probe(ProxyProtocol::Socks5, &api, true)];
        let candidates = build_candidates(&inputs, &probes, 1);
        assert_eq!(candidates.len(), 2);
        assert!(candidates.iter().any(|c| c.endpoint.port == 7898));
        assert!(candidates.iter().any(|c| c.endpoint.port == 10001));
        assert!(!candidates.iter().any(|c| c.endpoint.port == 18082));
    }

    #[test]
    fn candidates_require_a_real_handshake_and_group_by_endpoint() {
        let endpoint = ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 7898,
        };
        let other = ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 1080,
        };
        let inputs = vec![
            input(endpoint.clone(), "efanapp"),
            input(other.clone(), "outline"),
        ];
        let probes = vec![
            probe(ProxyProtocol::Socks5, &endpoint, true),
            probe(ProxyProtocol::HttpConnect, &endpoint, false),
            probe(ProxyProtocol::Socks5, &other, false),
        ];
        let candidates = build_candidates(&inputs, &probes, 1);
        assert_eq!(candidates[0].protocols, vec!["socks5"]);
        assert!(candidates[0].available);
        assert_eq!(candidates[0].latency_ms, Some(4));
        assert!(!candidates[1].available);
        assert!(candidates[1].protocols.is_empty());
        assert!(candidates[1].detail.contains("no verified"));
    }

    #[test]
    fn candidate_ids_are_stable_and_do_not_depend_on_the_process_name() {
        let endpoint = ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 7898,
        };
        let first = build_candidates(
            &[input(endpoint.clone(), "efanapp")],
            &[probe(ProxyProtocol::Socks5, &endpoint, true)],
            1,
        );
        let second = build_candidates(
            &[input(endpoint.clone(), "renamed")],
            &[probe(ProxyProtocol::Socks5, &endpoint, true)],
            2,
        );
        assert_eq!(first[0].id, second[0].id);
    }

    #[test]
    fn change_diff_reports_added_removed_and_changed() {
        let first = ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 7898,
        };
        let second = ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 1080,
        };
        let before = build_candidates(
            &[input(first.clone(), "efanapp")],
            &[probe(ProxyProtocol::Socks5, &first, true)],
            1,
        );
        let after = build_candidates(
            &[
                input(first.clone(), "efanapp"),
                input(second.clone(), "new"),
            ],
            &[
                probe(ProxyProtocol::Socks5, &first, false),
                probe(ProxyProtocol::Socks5, &second, true),
            ],
            2,
        );
        let detail = summarize_change(&before, &after);
        assert!(detail.contains("added"));
        assert!(detail.contains(&second.label()));
        assert!(detail.contains("changed"));
        assert!(candidate_signature(&before) != candidate_signature(&after));
    }

    #[test]
    fn the_gateway_listener_and_meshvia_processes_are_excluded() {
        let snapshot = NetworkSnapshot {
            generation: Default::default(),
            observed_at_ms: 0,
            platform: "test".to_owned(),
            interfaces: Vec::new(),
            routes: Vec::new(),
            default_routes: Vec::new(),
            dns_resolvers: Vec::new(),
            system_proxy: Default::default(),
            process_proxy: Default::default(),
            proxy_listeners: vec![
                meshvia_gateway::snapshot::ProxyListener {
                    pid: 1,
                    process: "meshvia-client".to_owned(),
                    address: "127.0.0.1:12345".parse().unwrap(),
                    loopback: true,
                },
                meshvia_gateway::snapshot::ProxyListener {
                    pid: 2,
                    process: "efanapp".to_owned(),
                    address: "127.0.0.1:7898".parse().unwrap(),
                    loopback: true,
                },
                meshvia_gateway::snapshot::ProxyListener {
                    pid: 3,
                    process: "lan-proxy".to_owned(),
                    address: "192.168.1.10:8080".parse().unwrap(),
                    loopback: false,
                },
                meshvia_gateway::snapshot::ProxyListener {
                    pid: 4,
                    process: "netdisk_service".to_owned(),
                    address: "127.0.0.1:10000".parse().unwrap(),
                    loopback: true,
                },
                meshvia_gateway::snapshot::ProxyListener {
                    pid: 5,
                    process: "Python".to_owned(),
                    address: "127.0.0.1:18098".parse().unwrap(),
                    loopback: true,
                },
            ],
            vpn_providers: Vec::new(),
            mesh: None,
            limitations: Vec::new(),
        };
        let inputs = candidate_inputs(&snapshot, Some("127.0.0.1:12345".parse().unwrap()));
        assert_eq!(inputs.len(), 3);
        // A known proxy provider stays ahead of unrelated services even when
        // its port sorts later.
        assert_eq!(inputs[0].endpoint.port, 7898);
        assert_eq!(inputs[0].sources, vec!["listener:efanapp"]);
        assert!(!inputs.iter().any(|input| input.endpoint.port == 12345));
        assert!(!inputs.iter().any(|input| input.endpoint.port == 8080));
    }
}
