//! Network conflict detection over a typed snapshot.
//!
//! Detection separates confirmed facts (a configured proxy endpoint refuses
//! TCP) from inferences (two VPN interfaces have overlapping routes; the
//! owner is unknown). Multiple VPNs running at once is not, by itself, a
//! fault.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use meshvia_types::IpFamily;
use serde::{Deserialize, Serialize};
use tokio::net::TcpStream;

use crate::snapshot::{InterfaceKind, NetworkSnapshot, ProxyEndpoint, RouteDestination};

const PROXY_PROBE_TIMEOUT: Duration = Duration::from_millis(400);

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictSeverity {
    Info,
    Low,
    Medium,
    High,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictConfidence {
    /// A direct observation proves the fact (for example a refused TCP
    /// connection to a configured proxy endpoint).
    Confirmed,
    /// The snapshot directly shows it, but the consequence depends on intent.
    Observed,
    /// Derived from route/process data without platform ownership APIs.
    Inferred,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictCode {
    MultipleDefaultRouteOwners,
    VpnOverlappingRoutes,
    HostRouteShadow,
    SystemProxyDeadEndpoint,
    EnvironmentProxyMismatch,
    DnsResolverConflict,
    MeshUnderlayEntersOtherVpn,
    ControlPlaneProxyPresent,
    GatewayProxyRecursion,
    ThirdPartyVpnStaleRoute,
    PhysicalEgressChanged,
    SystemProxyChanged,
    InterfaceLost,
    DnsResolverChanged,
    StaleRouteAfterNetworkChange,
}

impl ConflictCode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::MultipleDefaultRouteOwners => "multiple_default_route_owners",
            Self::VpnOverlappingRoutes => "vpn_overlapping_routes",
            Self::HostRouteShadow => "host_route_shadow",
            Self::SystemProxyDeadEndpoint => "system_proxy_dead_endpoint",
            Self::EnvironmentProxyMismatch => "environment_proxy_mismatch",
            Self::DnsResolverConflict => "dns_resolver_conflict",
            Self::MeshUnderlayEntersOtherVpn => "mesh_underlay_enters_other_vpn",
            Self::ControlPlaneProxyPresent => "control_plane_proxy_present",
            Self::GatewayProxyRecursion => "gateway_proxy_recursion",
            Self::ThirdPartyVpnStaleRoute => "third_party_vpn_stale_route",
            Self::PhysicalEgressChanged => "physical_egress_changed",
            Self::SystemProxyChanged => "system_proxy_changed",
            Self::InterfaceLost => "interface_lost",
            Self::DnsResolverChanged => "dns_resolver_changed",
            Self::StaleRouteAfterNetworkChange => "stale_route_after_network_change",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkConflict {
    pub code: ConflictCode,
    pub severity: ConflictSeverity,
    pub confidence: ConflictConfidence,
    pub summary: String,
    pub evidence: Vec<String>,
    pub affected: Vec<String>,
    pub remedy: String,
    pub requires_authorization: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ConflictContext {
    /// Interfaces owned by MeshVia itself. An underlay interface not in this
    /// set but of kind `utun` is entering another tunnel stack.
    pub mesh_owned_interfaces: Vec<String>,
    /// Local ports MeshVia uses for proxy/TUN ingress. A system proxy pointing
    /// at one of them while MeshVia's egress uses that same proxy is a loop.
    pub gateway_inbound_ports: Vec<u16>,
}

#[allow(clippy::too_many_arguments)]
fn conflict(
    code: ConflictCode,
    severity: ConflictSeverity,
    confidence: ConflictConfidence,
    summary: impl Into<String>,
    evidence: Vec<String>,
    affected: Vec<String>,
    remedy: impl Into<String>,
    requires_authorization: bool,
) -> NetworkConflict {
    NetworkConflict {
        code,
        severity,
        confidence,
        summary: summary.into(),
        evidence: evidence.into_iter().take(8).collect(),
        affected: affected.into_iter().take(8).collect(),
        remedy: remedy.into(),
        requires_authorization,
    }
}

pub async fn detect(snapshot: &NetworkSnapshot, context: &ConflictContext) -> Vec<NetworkConflict> {
    let mut conflicts = Vec::new();
    detect_default_routes(snapshot, &mut conflicts);
    detect_route_overlaps(snapshot, &mut conflicts);
    detect_proxy_conflicts(snapshot, context, &mut conflicts).await;
    detect_dns_conflicts(snapshot, &mut conflicts);
    detect_underlay(snapshot, context, &mut conflicts);
    conflicts.sort_by(|left, right| {
        right
            .severity
            .cmp(&left.severity)
            .then_with(|| left.code.cmp(&right.code))
    });
    conflicts
}

fn detect_default_routes(snapshot: &NetworkSnapshot, conflicts: &mut Vec<NetworkConflict>) {
    for family in [IpFamily::V4, IpFamily::V6] {
        let defaults: Vec<_> = snapshot
            .default_routes
            .iter()
            .filter(|route| route.family == family)
            .collect();
        let owners: BTreeSet<&str> = defaults
            .iter()
            .map(|route| route.interface.as_str())
            .collect();
        if defaults.len() > 1 && owners.len() > 1 {
            conflicts.push(conflict(
                ConflictCode::MultipleDefaultRouteOwners,
                ConflictSeverity::Medium,
                ConflictConfidence::Inferred,
                format!(
                    "{:?} has {} default routes on {} interfaces",
                    family,
                    defaults.len(),
                    owners.len()
                ),
                defaults
                    .iter()
                    .map(|route| {
                        format!(
                            "default via {} dev {} flags {}",
                            route.gateway.as_deref().unwrap_or("-"),
                            route.interface,
                            route.flags.join("")
                        )
                    })
                    .collect(),
                owners.iter().map(|owner| (*owner).to_owned()).collect(),
                "Inspect which default route is active; do not remove a route owned by another VPN.",
                false,
            ));
        }
    }
}

fn detect_route_overlaps(snapshot: &NetworkSnapshot, conflicts: &mut Vec<NetworkConflict>) {
    struct Prefix {
        interface: String,
        family: IpFamily,
        address: IpAddr,
        prefix_len: u8,
        label: String,
    }
    let mut prefixes = Vec::new();
    let mut hosts = Vec::new();
    for route in &snapshot.routes {
        match &route.destination {
            RouteDestination::Prefix {
                address,
                prefix_len,
            } if !is_low_signal_route(*address) => prefixes.push(Prefix {
                interface: route.interface.clone(),
                family: route.family,
                address: *address,
                prefix_len: *prefix_len,
                label: format!("{address}/{prefix_len} dev {}", route.interface),
            }),
            RouteDestination::Host { address } if !is_low_signal_route(*address) => hosts.push((
                *address,
                route.family,
                route.interface.clone(),
                route.flags.join(""),
            )),
            RouteDestination::Host { .. } => {}
            RouteDestination::Prefix { .. } => {}
            _ => {}
        }
    }
    // Group by interface pair. One route pair per line produced dozens of
    // low-value conflicts on a machine with several VPNs; the interface pair
    // is the actionable unit.
    let mut overlaps: BTreeMap<(String, String), Vec<String>> = BTreeMap::new();
    for left in 0..prefixes.len() {
        for right in (left + 1)..prefixes.len() {
            let a = &prefixes[left];
            let b = &prefixes[right];
            if a.family != b.family || a.interface == b.interface {
                continue;
            }
            if !prefixes_overlap(a.address, a.prefix_len, b.address, b.prefix_len) {
                continue;
            }
            let utun_involved = [&a.interface, &b.interface]
                .iter()
                .any(|interface| snapshot.interface_kind(interface) == InterfaceKind::Utun);
            if !utun_involved {
                continue;
            }
            let (first, second) = if a.interface < b.interface {
                (a.interface.clone(), b.interface.clone())
            } else {
                (b.interface.clone(), a.interface.clone())
            };
            overlaps
                .entry((first, second))
                .or_default()
                .push(format!("{} overlaps {}", a.label, b.label));
        }
    }
    for ((first, second), evidence) in overlaps.into_iter().take(16) {
        let total = evidence.len();
        conflicts.push(conflict(
            ConflictCode::VpnOverlappingRoutes,
            ConflictSeverity::Low,
            ConflictConfidence::Inferred,
            format!("{total} overlapping route pair(s) on {first} and {second}"),
            evidence,
            vec![first, second],
            "Confirm which VPN should own this prefix before installing a MeshVia route.",
            false,
        ));
    }
    for (address, family, interface, flags) in hosts {
        for prefix in &prefixes {
            if prefix.family != family
                || prefix.interface == interface
                || !prefix_contains(prefix.address, prefix.prefix_len, address)
            {
                continue;
            }
            if conflicts.len() >= 64 {
                return;
            }
            conflicts.push(conflict(
                ConflictCode::HostRouteShadow,
                ConflictSeverity::Low,
                ConflictConfidence::Inferred,
                format!(
                    "host route {address} is inside {} but uses another interface",
                    prefix.label
                ),
                vec![
                    format!("{address} dev {interface} flags {flags}"),
                    prefix.label.clone(),
                ],
                vec![interface.clone(), prefix.interface.clone()],
                "Check whether the host route is intentional; do not overwrite it.",
                false,
            ));
        }
    }
}

async fn detect_proxy_conflicts(
    snapshot: &NetworkSnapshot,
    context: &ConflictContext,
    conflicts: &mut Vec<NetworkConflict>,
) {
    let mut unique: BTreeMap<String, (&'static str, &ProxyEndpoint)> = BTreeMap::new();
    for (kind, endpoint) in snapshot.system_proxy.endpoints() {
        unique.entry(endpoint.label()).or_insert((kind, endpoint));
    }
    for (label, (kind, endpoint)) in unique {
        if endpoint.host == "*" || endpoint.host.is_empty() {
            continue;
        }
        if context.gateway_inbound_ports.contains(&endpoint.port) && endpoint.is_loopback() {
            conflicts.push(conflict(
                ConflictCode::GatewayProxyRecursion,
                ConflictSeverity::High,
                ConflictConfidence::Confirmed,
                format!(
                    "system {} proxy points at MeshVia's own inbound port {}",
                    kind, endpoint.port
                ),
                vec![format!("{kind} proxy = {label}")],
                vec!["system-proxy".to_owned(), "gateway-inbound".to_owned()],
                "Reject this policy: MeshVia cannot egress through its own proxy ingress.",
                true,
            ));
            continue;
        }
        let reachable = tokio::time::timeout(
            PROXY_PROBE_TIMEOUT,
            TcpStream::connect((endpoint.host.as_str(), endpoint.port)),
        )
        .await
        .map(|result| result.is_ok())
        .unwrap_or(false);
        if !reachable {
            conflicts.push(conflict(
                ConflictCode::SystemProxyDeadEndpoint,
                ConflictSeverity::High,
                ConflictConfidence::Confirmed,
                format!("system {kind} proxy {label} is not accepting TCP"),
                vec![format!(
                    "TCP connect to {label} failed within {} ms",
                    PROXY_PROBE_TIMEOUT.as_millis()
                )],
                vec![
                    "system-proxy".to_owned(),
                    "user-applications".to_owned(),
                    "control-plane".to_owned(),
                ],
                "Fix or disable the system proxy; MeshVia control-plane policy stays independent.",
                false,
            ));
        }
    }

    let mut system_labels: BTreeSet<String> = snapshot
        .system_proxy
        .endpoints()
        .map(|(_, endpoint)| endpoint.label())
        .collect();
    let mut environment_labels: BTreeSet<String> = [
        snapshot.process_proxy.http.as_ref(),
        snapshot.process_proxy.https.as_ref(),
        snapshot.process_proxy.all.as_ref(),
    ]
    .into_iter()
    .flatten()
    .map(ProxyEndpoint::label)
    .collect();
    if !system_labels.is_empty() && !environment_labels.is_empty() {
        let only_system: BTreeSet<_> = system_labels
            .difference(&environment_labels)
            .cloned()
            .collect();
        let only_environment: BTreeSet<_> = environment_labels
            .difference(&system_labels)
            .cloned()
            .collect();
        if !only_system.is_empty() && !only_environment.is_empty() {
            conflicts.push(conflict(
                ConflictCode::EnvironmentProxyMismatch,
                ConflictSeverity::Low,
                ConflictConfidence::Observed,
                "process proxy environment and system proxy differ".to_owned(),
                vec![
                    format!(
                        "system: {}",
                        only_system.into_iter().collect::<Vec<_>>().join(", ")
                    ),
                    format!(
                        "environment: {}",
                        only_environment.into_iter().collect::<Vec<_>>().join(", ")
                    ),
                ],
                vec!["control-plane".to_owned(), "user-applications".to_owned()],
                "Inspect the control-plane policy; different clients may use different egress.",
                false,
            ));
        }
    }
    system_labels.clear();
    environment_labels.clear();

    if !snapshot.process_proxy.variables.is_empty() {
        let policy = snapshot
            .mesh
            .as_ref()
            .map(|mesh| mesh.control_plane_policy.as_str())
            .unwrap_or("unknown");
        conflicts.push(conflict(
            ConflictCode::ControlPlaneProxyPresent,
            ConflictSeverity::Info,
            ConflictConfidence::Observed,
            format!(
                "proxy environment is present ({}) and the control-plane policy is {policy}",
                snapshot.process_proxy.variables.join(",")
            ),
            snapshot
                .process_proxy
                .variables
                .iter()
                .map(|name| format!("{name} is set in the MeshVia process"))
                .collect(),
            vec!["control-plane".to_owned()],
            "Direct policy ignores these variables; environment/explicit are explicit opt-ins.",
            false,
        ));
    }
}

fn detect_dns_conflicts(snapshot: &NetworkSnapshot, conflicts: &mut Vec<NetworkConflict>) {
    let global: Vec<_> = snapshot
        .dns_resolvers
        .iter()
        .filter(|resolver| resolver.domains.is_empty())
        .collect();
    let server_sets: BTreeSet<String> = global
        .iter()
        .map(|resolver| {
            resolver
                .nameservers
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(",")
        })
        .collect();
    if global.len() > 1 && server_sets.len() > 1 {
        conflicts.push(conflict(
            ConflictCode::DnsResolverConflict,
            ConflictSeverity::Medium,
            ConflictConfidence::Inferred,
            "multiple global DNS resolver sets are configured".to_owned(),
            global
                .iter()
                .map(|resolver| {
                    format!(
                        "resolver #{}: {}",
                        resolver.id,
                        resolver
                            .nameservers
                            .iter()
                            .map(ToString::to_string)
                            .collect::<Vec<_>>()
                            .join(",")
                    )
                })
                .collect(),
            vec!["dns".to_owned()],
            "Verify which resolver answers global queries; do not overwrite scoped resolvers.",
            false,
        ));
    }
    let mut scoped: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for resolver in &snapshot.dns_resolvers {
        if resolver.domains.is_empty() {
            continue;
        }
        let key = resolver.domains.join(",");
        scoped.entry(key).or_default().insert(
            resolver
                .nameservers
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(","),
        );
    }
    for (domains, servers) in scoped {
        if servers.len() > 1 {
            conflicts.push(conflict(
                ConflictCode::DnsResolverConflict,
                ConflictSeverity::Medium,
                ConflictConfidence::Inferred,
                format!("scoped DNS for {domains} has conflicting resolver sets"),
                servers
                    .iter()
                    .map(|servers| format!("{domains}: {servers}"))
                    .collect(),
                vec!["dns".to_owned(), domains.clone()],
                "Decide which resolver owns this split-DNS domain before MeshVia adds a rule.",
                false,
            ));
        }
    }
}

fn detect_underlay(
    snapshot: &NetworkSnapshot,
    context: &ConflictContext,
    conflicts: &mut Vec<NetworkConflict>,
) {
    let Some(mesh) = &snapshot.mesh else {
        return;
    };
    let Some(underlay) = &mesh.underlay_interface else {
        return;
    };
    if underlay == "auto" || underlay == "system" {
        return;
    }
    if context
        .mesh_owned_interfaces
        .iter()
        .any(|owned| owned == underlay)
    {
        return;
    }
    if snapshot.interface_kind(underlay) == InterfaceKind::Utun {
        conflicts.push(conflict(
            ConflictCode::MeshUnderlayEntersOtherVpn,
            ConflictSeverity::High,
            ConflictConfidence::Inferred,
            format!(
                "Mesh underlay is bound to {underlay}, a tunnel interface not owned by MeshVia"
            ),
            vec![format!("configured underlay interface = {underlay}")],
            vec!["mesh-underlay".to_owned(), "control-plane".to_owned()],
            "Bind the underlay to the physical interface or explicitly approve nesting.",
            true,
        ));
    }
}

/// Compare two snapshots and report changes as typed observations. These are
/// not automatically faults; they identify what a route transaction must
/// reconcile or what requires re-verification.
pub fn diff(previous: &NetworkSnapshot, current: &NetworkSnapshot) -> Vec<NetworkConflict> {
    let mut changes = Vec::new();
    if previous.generation >= current.generation {
        return changes;
    }
    for family in [IpFamily::V4, IpFamily::V6] {
        let before = previous.default_route(family);
        let after = current.default_route(family);
        let before_interface = before.map(|route| route.interface.as_str());
        let after_interface = after.map(|route| route.interface.as_str());
        if before_interface != after_interface {
            changes.push(conflict(
                ConflictCode::PhysicalEgressChanged,
                ConflictSeverity::Info,
                ConflictConfidence::Observed,
                format!(
                    "{:?} default route changed from {} to {}",
                    family,
                    before_interface.unwrap_or("none"),
                    after_interface.unwrap_or("none")
                ),
                vec![
                    format!("previous default = {}", before_interface.unwrap_or("none")),
                    format!("current default = {}", after_interface.unwrap_or("none")),
                ],
                vec!["route-manager".to_owned()],
                "Re-verify the egress before keeping a full-tunnel route installed.",
                false,
            ));
        }
    }
    let previous_proxy: Vec<String> = previous
        .system_proxy
        .endpoints()
        .map(|(_, endpoint)| endpoint.label())
        .collect();
    let current_proxy: Vec<String> = current
        .system_proxy
        .endpoints()
        .map(|(_, endpoint)| endpoint.label())
        .collect();
    if previous_proxy != current_proxy {
        changes.push(conflict(
            ConflictCode::SystemProxyChanged,
            ConflictSeverity::Info,
            ConflictConfidence::Observed,
            "system proxy endpoints changed".to_owned(),
            vec![
                format!("previous: {}", previous_proxy.join(", ")),
                format!("current: {}", current_proxy.join(", ")),
            ],
            vec!["system-proxy".to_owned()],
            "Re-evaluate proxy discovery and control-plane policy.",
            false,
        ));
    }
    let previous_dns: BTreeSet<String> = previous
        .dns_resolvers
        .iter()
        .map(|resolver| {
            format!(
                "{}:{}",
                resolver.domains.join(","),
                resolver
                    .nameservers
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            )
        })
        .collect();
    let current_dns: BTreeSet<String> = current
        .dns_resolvers
        .iter()
        .map(|resolver| {
            format!(
                "{}:{}",
                resolver.domains.join(","),
                resolver
                    .nameservers
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(",")
            )
        })
        .collect();
    if previous_dns != current_dns {
        changes.push(conflict(
            ConflictCode::DnsResolverChanged,
            ConflictSeverity::Info,
            ConflictConfidence::Observed,
            "DNS resolver configuration changed".to_owned(),
            vec![format!(
                "{} resolver records before, {} after",
                previous_dns.len(),
                current_dns.len()
            )],
            vec!["dns".to_owned()],
            "Reconcile only MeshVia-owned DNS settings.",
            false,
        ));
    }
    let current_interfaces: BTreeSet<&str> = current
        .interfaces
        .iter()
        .map(|interface| interface.name.as_str())
        .collect();
    let lost: Vec<&str> = previous
        .interfaces
        .iter()
        .map(|interface| interface.name.as_str())
        .filter(|name| !current_interfaces.contains(name))
        .collect();
    if !lost.is_empty() {
        changes.push(conflict(
            ConflictCode::InterfaceLost,
            ConflictSeverity::Medium,
            ConflictConfidence::Observed,
            format!("network interface(s) disappeared: {}", lost.join(", ")),
            lost.iter()
                .map(|name| format!("{name} was present before"))
                .collect(),
            lost.iter().map(|name| (*name).to_owned()).collect(),
            "Withdraw routes owned by MeshVia on the lost interface; leave foreign routes alone.",
            false,
        ));
        let stale: Vec<String> = current
            .routes
            .iter()
            .filter(|route| lost.iter().any(|name| *name == route.interface))
            .map(|route| format!("route via vanished interface {}", route.interface))
            .collect();
        if !stale.is_empty() {
            changes.push(conflict(
                ConflictCode::StaleRouteAfterNetworkChange,
                ConflictSeverity::High,
                ConflictConfidence::Observed,
                "routes still reference an interface that disappeared".to_owned(),
                stale,
                vec!["route-manager".to_owned()],
                "Investigate the stale route before installing a new default route.",
                false,
            ));
        }
    }
    changes
}

fn is_low_signal_route(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(address) => {
            address.is_loopback() || address.is_link_local() || address.is_multicast()
        }
        IpAddr::V6(address) => {
            address.is_loopback()
                || address.is_multicast()
                || (address.segments()[0] & 0xffc0) == 0xfe80
        }
    }
}

fn prefixes_overlap(a: IpAddr, a_len: u8, b: IpAddr, b_len: u8) -> bool {
    match (a, b) {
        (IpAddr::V4(a), IpAddr::V4(b)) => {
            let a_len = a_len.min(32);
            let b_len = b_len.min(32);
            let mask = if a_len < b_len { a_len } else { b_len };
            mask_v4(a, mask) == mask_v4(b, mask)
        }
        (IpAddr::V6(a), IpAddr::V6(b)) => {
            let a_len = a_len.min(128);
            let b_len = b_len.min(128);
            let mask = if a_len < b_len { a_len } else { b_len };
            mask_v6(a, mask) == mask_v6(b, mask)
        }
        _ => false,
    }
}

fn prefix_contains(network: IpAddr, prefix_len: u8, address: IpAddr) -> bool {
    match (network, address) {
        (IpAddr::V4(network), IpAddr::V4(address)) => {
            mask_v4(network, prefix_len.min(32)) == mask_v4(address, prefix_len.min(32))
        }
        (IpAddr::V6(network), IpAddr::V6(address)) => {
            mask_v6(network, prefix_len.min(128)) == mask_v6(address, prefix_len.min(128))
        }
        _ => false,
    }
}

fn mask_v4(address: Ipv4Addr, prefix_len: u8) -> u32 {
    let bits = u32::from(address);
    let mask = if prefix_len == 0 {
        0
    } else {
        u32::MAX << (32 - u32::from(prefix_len))
    };
    bits & mask
}

fn mask_v6(address: Ipv6Addr, prefix_len: u8) -> u128 {
    let bits = u128::from(address);
    let mask = if prefix_len == 0 {
        0
    } else {
        u128::MAX << (128 - u32::from(prefix_len))
    };
    bits & mask
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::snapshot::{
        DefaultRoute, InterfaceInfo, MeshObservation, ProxyEnvironment, RouteEntry,
        SnapshotGeneration, SystemProxyConfig,
    };

    fn base_snapshot() -> NetworkSnapshot {
        NetworkSnapshot {
            generation: SnapshotGeneration(1),
            observed_at_ms: 1,
            platform: "test".to_owned(),
            interfaces: vec![
                InterfaceInfo {
                    name: "en0".to_owned(),
                    kind: InterfaceKind::Wifi,
                    up: true,
                    running: true,
                    mtu: Some(1500),
                    addresses: Vec::new(),
                },
                InterfaceInfo {
                    name: "utun9".to_owned(),
                    kind: InterfaceKind::Utun,
                    up: true,
                    running: true,
                    mtu: Some(1500),
                    addresses: Vec::new(),
                },
                InterfaceInfo {
                    name: "utun10".to_owned(),
                    kind: InterfaceKind::Utun,
                    up: true,
                    running: true,
                    mtu: Some(1500),
                    addresses: Vec::new(),
                },
            ],
            routes: Vec::new(),
            default_routes: vec![DefaultRoute {
                family: IpFamily::V4,
                gateway: Some("192.168.1.1".to_owned()),
                interface: "en0".to_owned(),
                flags: vec!["U".to_owned(), "G".to_owned()],
            }],
            dns_resolvers: Vec::new(),
            system_proxy: SystemProxyConfig::default(),
            process_proxy: ProxyEnvironment::default(),
            proxy_listeners: Vec::new(),
            vpn_providers: Vec::new(),
            mesh: None,
            limitations: Vec::new(),
        }
    }

    #[tokio::test]
    async fn a_single_vpn_default_is_not_a_conflict() {
        let snapshot = base_snapshot();
        let conflicts = detect(&snapshot, &ConflictContext::default()).await;
        assert!(conflicts.is_empty());
    }

    #[tokio::test]
    async fn two_default_owners_are_reported_as_inferred() {
        let mut snapshot = base_snapshot();
        snapshot.default_routes.push(DefaultRoute {
            family: IpFamily::V4,
            gateway: Some("198.18.0.1".to_owned()),
            interface: "utun9".to_owned(),
            flags: vec!["U".to_owned(), "G".to_owned()],
        });
        let conflicts = detect(&snapshot, &ConflictContext::default()).await;
        let found = conflicts
            .iter()
            .find(|conflict| conflict.code == ConflictCode::MultipleDefaultRouteOwners)
            .expect("multiple defaults must be reported");
        assert_eq!(found.confidence, ConflictConfidence::Inferred);
        assert!(!found.requires_authorization);
    }

    #[tokio::test]
    async fn a_dead_system_proxy_is_confirmed() {
        let mut snapshot = base_snapshot();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        drop(listener);
        snapshot.system_proxy = SystemProxyConfig {
            http: Some(ProxyEndpoint {
                host: "127.0.0.1".to_owned(),
                port,
            }),
            observed: true,
            ..SystemProxyConfig::default()
        };
        let conflicts = detect(&snapshot, &ConflictContext::default()).await;
        let found = conflicts
            .iter()
            .find(|conflict| conflict.code == ConflictCode::SystemProxyDeadEndpoint)
            .expect("dead proxy must be confirmed");
        assert_eq!(found.confidence, ConflictConfidence::Confirmed);
        assert_eq!(found.severity, ConflictSeverity::High);
    }

    #[tokio::test]
    async fn a_live_system_proxy_is_not_dead() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut snapshot = base_snapshot();
        snapshot.system_proxy = SystemProxyConfig {
            http: Some(ProxyEndpoint {
                host: "127.0.0.1".to_owned(),
                port,
            }),
            observed: true,
            ..SystemProxyConfig::default()
        };
        let conflicts = detect(&snapshot, &ConflictContext::default()).await;
        assert!(conflicts
            .iter()
            .all(|conflict| conflict.code != ConflictCode::SystemProxyDeadEndpoint));
    }

    #[tokio::test]
    async fn a_system_proxy_pointing_at_gateway_ingress_is_recursion() {
        let mut snapshot = base_snapshot();
        snapshot.system_proxy = SystemProxyConfig {
            http: Some(ProxyEndpoint {
                host: "127.0.0.1".to_owned(),
                port: 7890,
            }),
            observed: true,
            ..SystemProxyConfig::default()
        };
        let context = ConflictContext {
            gateway_inbound_ports: vec![7890],
            ..ConflictContext::default()
        };
        let conflicts = detect(&snapshot, &context).await;
        assert!(conflicts
            .iter()
            .any(|conflict| conflict.code == ConflictCode::GatewayProxyRecursion));
    }

    #[tokio::test]
    async fn overlapping_utun_routes_are_low_confidence() {
        let mut snapshot = base_snapshot();
        snapshot.routes = vec![
            RouteEntry {
                destination: RouteDestination::Prefix {
                    address: "10.0.0.0".parse().unwrap(),
                    prefix_len: 8,
                },
                gateway: None,
                interface: "utun9".to_owned(),
                flags: vec!["U".to_owned()],
                family: IpFamily::V4,
            },
            RouteEntry {
                destination: RouteDestination::Prefix {
                    address: "10.10.0.0".parse().unwrap(),
                    prefix_len: 16,
                },
                gateway: None,
                interface: "utun10".to_owned(),
                flags: vec!["U".to_owned()],
                family: IpFamily::V4,
            },
        ];
        let conflicts = detect(&snapshot, &ConflictContext::default()).await;
        let found = conflicts
            .iter()
            .find(|conflict| conflict.code == ConflictCode::VpnOverlappingRoutes)
            .expect("overlap must be reported");
        assert_eq!(found.confidence, ConflictConfidence::Inferred);
    }

    #[tokio::test]
    async fn mesh_underlay_on_a_foreign_utun_is_high_risk() {
        let mut snapshot = base_snapshot();
        snapshot.mesh = Some(MeshObservation {
            underlay_interface: Some("utun9".to_owned()),
            controller_hosts: vec!["controller.example".to_owned()],
            control_plane_policy: "direct".to_owned(),
        });
        let conflicts = detect(&snapshot, &ConflictContext::default()).await;
        assert!(conflicts
            .iter()
            .any(|conflict| conflict.code == ConflictCode::MeshUnderlayEntersOtherVpn));
        let context = ConflictContext {
            mesh_owned_interfaces: vec!["utun9".to_owned()],
            ..ConflictContext::default()
        };
        let conflicts = detect(&snapshot, &context).await;
        assert!(conflicts
            .iter()
            .all(|conflict| conflict.code != ConflictCode::MeshUnderlayEntersOtherVpn));
    }

    #[tokio::test]
    async fn link_local_and_loopback_routes_are_not_vpn_conflicts() {
        let mut snapshot = base_snapshot();
        snapshot.routes = vec![
            RouteEntry {
                destination: RouteDestination::Prefix {
                    address: "fe80::".parse().unwrap(),
                    prefix_len: 64,
                },
                gateway: None,
                interface: "awdl0".to_owned(),
                flags: vec!["U".to_owned()],
                family: IpFamily::V6,
            },
            RouteEntry {
                destination: RouteDestination::Host {
                    address: "127.0.0.1".parse().unwrap(),
                },
                gateway: None,
                interface: "lo0".to_owned(),
                flags: vec!["U".to_owned()],
                family: IpFamily::V4,
            },
        ];
        let conflicts = detect(&snapshot, &ConflictContext::default()).await;
        assert!(conflicts.is_empty());
    }

    #[test]
    fn diff_reports_egress_change_and_stale_routes() {
        let previous = base_snapshot();
        let mut current = base_snapshot();
        current.generation = SnapshotGeneration(2);
        current.default_routes[0].interface = "en5".to_owned();
        current
            .interfaces
            .retain(|interface| interface.name != "utun9");
        current.routes.push(RouteEntry {
            destination: RouteDestination::Prefix {
                address: "10.0.0.0".parse().unwrap(),
                prefix_len: 8,
            },
            gateway: None,
            interface: "utun9".to_owned(),
            flags: vec!["U".to_owned()],
            family: IpFamily::V4,
        });
        let changes = diff(&previous, &current);
        assert!(changes
            .iter()
            .any(|change| change.code == ConflictCode::PhysicalEgressChanged));
        assert!(changes
            .iter()
            .any(|change| change.code == ConflictCode::InterfaceLost));
        assert!(changes
            .iter()
            .any(|change| change.code == ConflictCode::StaleRouteAfterNetworkChange));
    }

    #[test]
    fn prefix_math_is_family_safe() {
        assert!(prefixes_overlap(
            "10.0.0.0".parse().unwrap(),
            8,
            "10.1.0.0".parse().unwrap(),
            16
        ));
        assert!(!prefixes_overlap(
            "10.0.0.0".parse().unwrap(),
            8,
            "11.0.0.0".parse().unwrap(),
            8
        ));
        assert!(!prefixes_overlap(
            "10.0.0.0".parse().unwrap(),
            8,
            "::1".parse().unwrap(),
            128
        ));
        assert!(prefix_contains(
            "10.0.0.0".parse().unwrap(),
            8,
            "10.255.1.1".parse().unwrap()
        ));
    }
}
