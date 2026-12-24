//! Serializable coexistence status for the desktop UI and dynamic
//! reconciliation signatures.

use meshvia_gateway::mode::TunConflictKind;
use meshvia_gateway::snapshot::SystemProxyConfig;
use serde::{Deserialize, Serialize};

use crate::network_inventory::{
    DetectedProvider, InventoryDnsResolver, InventoryInterface, LocalProxyListener,
    NetworkInventory, PreservedDnsSuffix, ResourceOwner,
};
use crate::route_coordinator::{
    ConflictEvidence, PhysicalDefault, PreservedRoute, RoutePlan, RoutePlanRequest,
};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoexistenceFindingView {
    pub scenario: String,
    pub classification: String,
    pub detail: Option<String>,
    pub blocking: bool,
    pub summary: String,
    pub evidence: Vec<ConflictEvidence>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReconcileStatus {
    /// `idle` (not running), `stable`, `changed`, `conflict_stopped`, `error`.
    pub state: String,
    pub last_checked_at_ms: u64,
    pub last_event: Option<String>,
    pub checks: u64,
}

impl Default for ReconcileStatus {
    fn default() -> Self {
        Self {
            state: "idle".to_owned(),
            last_checked_at_ms: 0,
            last_event: None,
            checks: 0,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct OwnedResourceView {
    pub interface: Option<String>,
    pub journal_present: bool,
    pub journal_pending: bool,
    pub journal_stage: Option<String>,
    pub routes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CoexistenceView {
    pub strategy: String,
    pub classification: String,
    pub detail: Option<String>,
    pub summary: String,
    pub observed_at_ms: u64,
    pub inventory_generation: u64,
    pub capture_routes: Vec<String>,
    pub physical_egress: Vec<PhysicalDefault>,
    pub preserved_routes: Vec<PreservedRoute>,
    pub interfaces: Vec<InventoryInterface>,
    pub detected_vpns: Vec<DetectedProvider>,
    pub local_proxies: Vec<LocalProxyListener>,
    pub preserved_dns: Vec<PreservedDnsSuffix>,
    pub dns_resolvers: Vec<InventoryDnsResolver>,
    pub fallback_system_dns: Vec<String>,
    pub system_proxy: SystemProxyConfig,
    pub findings: Vec<CoexistenceFindingView>,
    pub own: OwnedResourceView,
    pub limitations: Vec<String>,
    pub reconcile: ReconcileStatus,
}

pub fn conflict_kind_label(kind: &TunConflictKind) -> &'static str {
    match kind {
        TunConflictKind::NoConflict => "no_conflict",
        TunConflictKind::Partial(_) => "partial",
        TunConflictKind::Explicit(_) => "explicit",
        TunConflictKind::Unconfirmed(_) => "unconfirmed",
    }
}

pub fn conflict_kind_detail(kind: &TunConflictKind) -> Option<String> {
    match kind {
        TunConflictKind::NoConflict => None,
        TunConflictKind::Partial(detail)
        | TunConflictKind::Explicit(detail)
        | TunConflictKind::Unconfirmed(detail) => Some(detail.clone()),
    }
}

pub fn build_view(
    plan: &RoutePlan,
    inventory: &NetworkInventory,
    reconcile: ReconcileStatus,
) -> CoexistenceView {
    let summary = if plan.is_blocked() {
        plan.findings
            .iter()
            .find(|finding| finding.is_blocking())
            .map(|finding| finding.summary.clone())
            .unwrap_or_else(|| "检测到网络接管冲突，已按安全策略拒绝启动".to_owned())
    } else {
        format!(
            "路由协调通过：MuxLayer 计划接管 {}；保留 {} 条第三方/局域网路由、{} 个 DNS 后缀，未发现全局接管冲突",
            if plan.capture_strings().is_empty() {
                "未配置".to_owned()
            } else {
                plan.capture_strings().join(", ")
            },
            plan.preserved.len(),
            plan.preserved_dns.len()
        )
    };
    CoexistenceView {
        strategy: plan.strategy.as_str().to_owned(),
        classification: conflict_kind_label(&plan.classification).to_owned(),
        detail: plan.detail(),
        summary,
        observed_at_ms: inventory.observed_at_ms,
        inventory_generation: plan.inventory_generation,
        capture_routes: plan.capture_strings(),
        physical_egress: plan.physical_defaults.clone(),
        preserved_routes: plan.preserved.clone(),
        interfaces: inventory
            .interfaces
            .iter()
            .filter(|interface| {
                interface.role.is_tunnel_like()
                    || interface.owner == ResourceOwner::MuxLayer
                    || interface.provider_hint.is_some()
            })
            .cloned()
            .collect(),
        detected_vpns: inventory.providers.clone(),
        local_proxies: inventory
            .local_proxies
            .iter()
            .filter(|listener| listener.loopback)
            .cloned()
            .collect(),
        preserved_dns: plan.preserved_dns.clone(),
        dns_resolvers: inventory.dns_resolvers.clone(),
        fallback_system_dns: plan.fallback_system_dns.clone(),
        system_proxy: inventory.system_proxy.clone(),
        findings: plan
            .findings
            .iter()
            .map(|finding| CoexistenceFindingView {
                scenario: finding.scenario.as_str().to_owned(),
                classification: conflict_kind_label(&finding.classification).to_owned(),
                detail: conflict_kind_detail(&finding.classification),
                blocking: finding.is_blocking(),
                summary: finding.summary.clone(),
                evidence: finding.evidence.clone(),
            })
            .collect(),
        own: OwnedResourceView {
            interface: inventory.own.active_ifname.clone(),
            journal_present: inventory.own.journal_present,
            journal_pending: inventory.own.journal_pending,
            journal_stage: inventory.own.journal_stage.clone(),
            routes: inventory.own.owned_routes.clone(),
        },
        limitations: inventory.limitations.clone(),
        reconcile,
    }
}

/// Stable signature of the parts of a plan that dynamic reconciliation must
/// react to. Kept free of timestamps so identical states compare equal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutePlanSignature {
    pub classification: Option<String>,
    pub capture: Vec<String>,
    pub physical: Vec<(String, String, Option<String>)>,
    pub bypass: Vec<(String, String, String)>,
    pub preserved: Vec<(String, String)>,
    pub preserved_dns: Vec<(String, Vec<String>)>,
}

pub fn plan_signature(plan: &RoutePlan) -> RoutePlanSignature {
    RoutePlanSignature {
        classification: plan.detail(),
        capture: plan.capture_strings(),
        physical: plan
            .physical_defaults
            .iter()
            .map(|item| {
                (
                    if item.family == meshvia_types::IpFamily::V4 {
                        "v4".to_owned()
                    } else {
                        "v6".to_owned()
                    },
                    item.interface.clone(),
                    item.gateway.clone(),
                )
            })
            .collect(),
        bypass: plan
            .bypass
            .iter()
            .map(|item| {
                (
                    item.address.clone(),
                    item.interface.clone(),
                    item.gateway.clone(),
                )
            })
            .collect(),
        preserved: plan
            .preserved
            .iter()
            .map(|item| (item.interface.clone(), item.destination.clone()))
            .collect(),
        preserved_dns: plan
            .preserved_dns
            .iter()
            .map(|item| (item.suffix.clone(), item.servers.clone()))
            .collect(),
    }
}

/// Compares a previous signature with a fresh one and reports the first
/// actionable change. `None` means nothing relevant changed.
pub fn reconcile_change(
    previous: &RoutePlanSignature,
    fresh: &RoutePlanSignature,
) -> Option<ReconcileChange> {
    if fresh.classification.is_some() {
        return Some(ReconcileChange::Conflict);
    }
    if previous.physical != fresh.physical {
        return Some(ReconcileChange::PhysicalEgressChanged);
    }
    if previous.capture != fresh.capture || previous.bypass != fresh.bypass {
        return Some(ReconcileChange::PlanDrift);
    }
    if previous.preserved_dns != fresh.preserved_dns {
        return Some(ReconcileChange::DnsChanged);
    }
    if previous.preserved != fresh.preserved {
        return Some(ReconcileChange::PreservedRoutesChanged);
    }
    None
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ReconcileChange {
    Conflict,
    PhysicalEgressChanged,
    PlanDrift,
    DnsChanged,
    PreservedRoutesChanged,
}

impl ReconcileChange {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Conflict => "third_party_conflict",
            Self::PhysicalEgressChanged => "physical_egress_changed",
            Self::PlanDrift => "route_plan_drift",
            Self::DnsChanged => "dns_resolvers_changed",
            Self::PreservedRoutesChanged => "preserved_routes_changed",
        }
    }

    /// Changes that invalidate the already-installed bypass/capture routes or
    /// indicate a competing takeover require stopping our own session.
    pub const fn requires_stop(self) -> bool {
        matches!(
            self,
            Self::Conflict | Self::PhysicalEgressChanged | Self::PlanDrift
        )
    }
}

/// Builds the request for a profile. Kept here so the host and tests share one
/// definition of which profile fields influence coexistence.
pub fn request_for_profile(
    strategy: crate::config::CoexistenceStrategy,
    selective_capture: &[String],
    excluded_ips: Vec<std::net::IpAddr>,
    fake_ip: bool,
    dns_split_suffixes: &[String],
) -> RoutePlanRequest {
    RoutePlanRequest {
        strategy,
        selective_capture: selective_capture.to_vec(),
        excluded_ips,
        fake_ip,
        dns_split_suffixes: dns_split_suffixes.to_vec(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::CoexistenceStrategy;
    use crate::network_inventory::OwnResources;
    use crate::route_coordinator::{RouteCoordinator, RoutePlanRequest};

    fn inventory_with_default(interface: &str) -> NetworkInventory {
        let snapshot = meshvia_gateway::snapshot::NetworkSnapshot {
            generation: meshvia_gateway::snapshot::SnapshotGeneration(1),
            observed_at_ms: 1,
            platform: "test".to_owned(),
            interfaces: vec![meshvia_gateway::snapshot::InterfaceInfo {
                name: interface.to_owned(),
                kind: meshvia_gateway::snapshot::InterfaceKind::Wifi,
                up: true,
                running: true,
                mtu: Some(1500),
                addresses: Vec::new(),
            }],
            routes: Vec::new(),
            default_routes: vec![meshvia_gateway::snapshot::DefaultRoute {
                family: meshvia_types::IpFamily::V4,
                gateway: Some("10.9.9.1".to_owned()),
                interface: interface.to_owned(),
                flags: vec!["U".to_owned(), "G".to_owned()],
            }],
            dns_resolvers: Vec::new(),
            system_proxy: SystemProxyConfig::default(),
            process_proxy: Default::default(),
            proxy_listeners: Vec::new(),
            vpn_providers: Vec::new(),
            mesh: None,
            limitations: Vec::new(),
        };
        crate::network_inventory::build_inventory(&snapshot, &OwnResources::default())
    }

    fn request() -> RoutePlanRequest {
        RoutePlanRequest {
            strategy: CoexistenceStrategy::Auto,
            ..RoutePlanRequest::default()
        }
    }

    #[test]
    fn view_exposes_real_evidence_and_no_conflict_summary() {
        let inventory = inventory_with_default("en1");
        let plan = RouteCoordinator::plan(&inventory, &request());
        let view = build_view(&plan, &inventory, ReconcileStatus::default());
        assert_eq!(view.classification, "no_conflict");
        assert_eq!(view.capture_routes, vec!["0.0.0.0/1", "128.0.0.0/1"]);
        assert_eq!(view.physical_egress.len(), 1);
        assert!(view.findings.iter().any(|finding| {
            finding.scenario == "no_physical_default_for_family" && !finding.blocking
        }));
        assert_eq!(view.reconcile.state, "idle");
    }

    #[test]
    fn signature_change_detects_physical_egress_and_dns_changes() {
        let first_inventory = inventory_with_default("en1");
        let first = plan_signature(&RouteCoordinator::plan(&first_inventory, &request()));
        let second = plan_signature(&RouteCoordinator::plan(
            &inventory_with_default("en5"),
            &request(),
        ));
        assert_eq!(
            reconcile_change(&first, &second),
            Some(ReconcileChange::PhysicalEgressChanged)
        );

        let stable = plan_signature(&RouteCoordinator::plan(&first_inventory, &request()));
        assert_eq!(reconcile_change(&first, &stable), None);

        let mut with_dns = first_inventory.clone();
        with_dns.preserved_dns = vec![PreservedDnsSuffix {
            suffix: "ts.net".to_owned(),
            servers: vec!["100.100.100.100".to_owned()],
            interface: Some("utun6".to_owned()),
        }];
        let dns_plan = plan_signature(&RouteCoordinator::plan(&with_dns, &request()));
        // Preserved route list is empty in both; the DNS list differs.
        assert!(matches!(
            reconcile_change(&first, &dns_plan),
            Some(ReconcileChange::DnsChanged | ReconcileChange::PreservedRoutesChanged)
        ));
    }
}
