//! Multi-network route coordination for Native TUN.
//!
//! The coordinator never edits the routing table itself. It turns a real
//! [`NetworkInventory`] into a bounded route plan that the existing
//! privileged helper applies transactionally:
//!
//! - MuxLayer adds only its own split-default (or explicitly selected)
//!   capture routes, plus explicit bypass host routes for upstream/DNS hosts;
//! - any more specific third-party route keeps winning by longest-prefix
//!   match and is preserved untouched;
//! - real conflicts (another global/split-default takeover, exact prefix
//!   collision, tunnel address overlap, Fake-IP overlap, own residual
//!   transaction, unreadable tables) are refused with typed evidence.

use std::net::IpAddr;

use meshvia_gateway::mode::TunConflictKind;
use meshvia_types::IpFamily;
use serde::{Deserialize, Serialize};

use crate::config::{parse_capture_cidr, CoexistenceStrategy};
use crate::network_inventory::{
    address_in_fake_ip_space, address_in_tunnel_space, prefix_contains, prefix_overlap,
    InterfaceRole, InventoryRoute, NetworkInventory, OwnershipConfidence, PreservedDnsSuffix,
    ResourceOwner, RouteScope,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ConflictScenario {
    NoThirdPartyNetwork,
    IdleSystemUtun,
    Ipv6ScopedDefault,
    MeshRoutesPreserved,
    MeshViaRoutesPreserved,
    EnterpriseSplitVpnPreserved,
    LanPrivatePreserved,
    DnsSuffixPreserved,
    ThirdPartyGlobalTun,
    TailscaleExitNode,
    SplitDefaultTakeover,
    CaptureRangeOverlap,
    AddressRangeOverlap,
    FakeIpAddressOverlap,
    DnsResolverOverlap,
    OwnResidualTransaction,
    OwnJournalUnreadable,
    UnknownRouteOwnership,
    RoutingTableUnreadable,
    InterfaceTableUnreadable,
    DnsTableUnreadable,
    NoPhysicalDefaultForFamily,
    PhysicalDefaultUnknown,
    ExclusiveModeThirdPartyRoutes,
}

impl ConflictScenario {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::NoThirdPartyNetwork => "no_third_party_network",
            Self::IdleSystemUtun => "idle_system_utun",
            Self::Ipv6ScopedDefault => "ipv6_scoped_default",
            Self::MeshRoutesPreserved => "mesh_routes_preserved",
            Self::MeshViaRoutesPreserved => "meshvia_routes_preserved",
            Self::EnterpriseSplitVpnPreserved => "enterprise_split_vpn_preserved",
            Self::LanPrivatePreserved => "lan_private_preserved",
            Self::DnsSuffixPreserved => "dns_suffix_preserved",
            Self::ThirdPartyGlobalTun => "third_party_global_tun",
            Self::TailscaleExitNode => "tailscale_exit_node",
            Self::SplitDefaultTakeover => "split_default_takeover",
            Self::CaptureRangeOverlap => "capture_range_overlap",
            Self::AddressRangeOverlap => "address_range_overlap",
            Self::FakeIpAddressOverlap => "fake_ip_address_overlap",
            Self::DnsResolverOverlap => "dns_resolver_overlap",
            Self::OwnResidualTransaction => "own_residual_transaction",
            Self::OwnJournalUnreadable => "own_journal_unreadable",
            Self::UnknownRouteOwnership => "unknown_route_ownership",
            Self::RoutingTableUnreadable => "routing_table_unreadable",
            Self::InterfaceTableUnreadable => "interface_table_unreadable",
            Self::DnsTableUnreadable => "dns_table_unreadable",
            Self::NoPhysicalDefaultForFamily => "no_physical_default_for_family",
            Self::PhysicalDefaultUnknown => "physical_default_unknown",
            Self::ExclusiveModeThirdPartyRoutes => "exclusive_mode_third_party_routes",
        }
    }
}

/// Typed evidence for one conflict/preservation decision. Every routing
/// finding carries the real observed facts and the planned side.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictEvidence {
    pub interface: String,
    pub family: Option<IpFamily>,
    pub destination_prefix: String,
    pub scope: RouteScope,
    pub existing_next_hop: Option<String>,
    pub planned_next_hop: Option<String>,
    pub owner: ResourceOwner,
    pub ownership_confidence: OwnershipConfidence,
    pub provider_hint: Option<String>,
    pub conflict_type: String,
    pub coexist_condition: Option<String>,
    pub user_action: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConflictFinding {
    pub scenario: ConflictScenario,
    pub classification: TunConflictKind,
    pub summary: String,
    pub evidence: Vec<ConflictEvidence>,
}

impl ConflictFinding {
    pub fn is_blocking(&self) -> bool {
        !matches!(self.classification, TunConflictKind::NoConflict)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CaptureOrigin {
    AutoSplitDefault,
    Selective,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedRoute {
    pub family: IpFamily,
    pub destination: String,
    pub network: IpAddr,
    pub prefix_len: u8,
    pub origin: CaptureOrigin,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PlannedBypass {
    pub address: String,
    pub family: IpFamily,
    pub interface: String,
    pub gateway: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PreservedRoute {
    pub interface: String,
    pub family: IpFamily,
    pub destination: String,
    pub owner: ResourceOwner,
    pub ownership_confidence: OwnershipConfidence,
    pub provider_hint: Option<String>,
    pub scenario: ConflictScenario,
    pub reason: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PhysicalDefault {
    pub family: IpFamily,
    pub interface: String,
    pub gateway: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RoutePlanRequest {
    pub strategy: CoexistenceStrategy,
    pub selective_capture: Vec<String>,
    pub excluded_ips: Vec<IpAddr>,
    pub fake_ip: bool,
    /// Suffixes configured in MuxLayer's own DNS split rules.
    pub dns_split_suffixes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoutePlan {
    pub strategy: CoexistenceStrategy,
    pub inventory_generation: u64,
    pub classification: TunConflictKind,
    pub findings: Vec<ConflictFinding>,
    pub capture: Vec<PlannedRoute>,
    pub bypass: Vec<PlannedBypass>,
    pub preserved: Vec<PreservedRoute>,
    pub physical_defaults: Vec<PhysicalDefault>,
    pub include_ipv6: bool,
    pub preserved_dns: Vec<PreservedDnsSuffix>,
    pub fallback_system_dns: Vec<String>,
}

impl RoutePlan {
    pub fn is_blocked(&self) -> bool {
        !matches!(self.classification, TunConflictKind::NoConflict)
    }

    pub fn detail(&self) -> Option<String> {
        match &self.classification {
            TunConflictKind::NoConflict => None,
            TunConflictKind::Partial(detail)
            | TunConflictKind::Explicit(detail)
            | TunConflictKind::Unconfirmed(detail) => Some(detail.clone()),
        }
    }

    pub fn capture_targets(&self) -> Vec<(IpAddr, u8)> {
        self.capture
            .iter()
            .map(|route| (route.network, route.prefix_len))
            .collect()
    }

    pub fn capture_strings(&self) -> Vec<String> {
        self.capture
            .iter()
            .map(|route| route.destination.clone())
            .collect()
    }
}

fn classification_rank(kind: &TunConflictKind) -> u8 {
    match kind {
        TunConflictKind::NoConflict => 0,
        TunConflictKind::Unconfirmed(_) => 1,
        TunConflictKind::Partial(_) => 2,
        TunConflictKind::Explicit(_) => 3,
    }
}

fn family_prefix_len(address: IpAddr) -> u8 {
    if address.is_ipv4() {
        32
    } else {
        128
    }
}

fn default_prefix_label(family: IpFamily) -> &'static str {
    match family {
        IpFamily::V4 => "0.0.0.0/0",
        IpFamily::V6 => "::/0",
    }
}

fn normalize_suffix(raw: &str) -> Option<String> {
    let suffix = raw
        .trim()
        .trim_start_matches('.')
        .trim_end_matches('.')
        .to_ascii_lowercase();
    if suffix.is_empty() || suffix.len() > 253 {
        None
    } else {
        Some(suffix)
    }
}

fn suffixes_overlap(a: &str, b: &str) -> bool {
    a == b || a.ends_with(&format!(".{b}")) || b.ends_with(&format!(".{a}"))
}

/// Check the union, not the sum of prefix sizes. Nested or duplicate routes
/// must not hide a gap. The ordinary /0 and /1 guards are independent.
fn combined_split_default(
    inventory: &NetworkInventory,
    family: IpFamily,
) -> Option<ConflictFinding> {
    let last = match family {
        IpFamily::V4 => u128::from(u32::MAX),
        IpFamily::V6 => u128::MAX,
    };
    let mut ranges = Vec::new();
    for route in &inventory.routes {
        if route.family != family
            || route.scope != RouteScope::Global
            || route.owner == ResourceOwner::MuxLayer
            || route.self_address_route
            || !inventory
                .interface(&route.interface)
                .map(|iface| iface.role)
                .unwrap_or_else(|| {
                    crate::network_inventory::interface_role(
                        &route.interface,
                        meshvia_gateway::snapshot::InterfaceKind::Other,
                    )
                })
                .is_tunnel_like()
        {
            continue;
        }
        let (Some(network), Some(prefix)) = (route.network, route.prefix_len) else {
            continue;
        };
        let width = family_prefix_len(network);
        if prefix <= 1 || prefix > width {
            continue;
        }
        // A network can start at a multicast address (e.g. 224/3).
        // Ignore broadcast/multicast entries, not ordinary covering prefixes.
        if route.low_signal && (prefix == width || route.flags.contains(['b', 'm'])) {
            continue;
        }
        let start = match (network, family) {
            (IpAddr::V4(ip), IpFamily::V4) => u128::from(u32::from(ip)),
            (IpAddr::V6(ip), IpFamily::V6) => u128::from(ip),
            _ => continue,
        };
        let end = start | ((1u128 << (width - prefix)) - 1);
        ranges.push((start, end, route));
    }
    ranges.sort_unstable_by_key(|(start, end, _)| (*start, std::cmp::Reverse(*end)));
    let mut next = 0;
    let mut cover: Vec<&InventoryRoute> = Vec::new();
    for (start, end, route) in ranges {
        if start > next {
            return None;
        }
        if end < next {
            continue;
        }
        cover.push(route);
        if end == last {
            let label = if family == IpFamily::V4 {
                "IPv4"
            } else {
                "IPv6"
            };
            return Some(finding(
                ConflictScenario::SplitDefaultTakeover,
                TunConflictKind::Explicit(format!("third_party_split_default:{label}")),
                format!(
                    "第三方隧道的 {} 条路由合计覆盖全部 {label} 地址，无法同时开启原生 TUN",
                    cover.len()
                ),
                cover
                    .iter()
                    .take(8)
                    .map(|item| {
                        evidence(
                            &item.interface,
                            Some(family),
                            item.destination.clone(),
                            item.scope,
                            item.gateway.clone(),
                            Some("MuxLayer 原生 TUN".to_owned()),
                            item.owner,
                            item.ownership_confidence,
                            item.provider_hint.clone(),
                            "third_party_split_default",
                            None,
                            "可保留第三方隧道并使用本地代理",
                        )
                    })
                    .collect(),
            ));
        }
        next = end + 1;
    }
    None
}

pub struct RouteCoordinator;

impl RouteCoordinator {
    pub fn plan(inventory: &NetworkInventory, request: &RoutePlanRequest) -> RoutePlan {
        let mut findings: Vec<ConflictFinding> = Vec::new();
        let mut preserved: Vec<PreservedRoute> = Vec::new();
        let mut preserved_keys: Vec<(String, IpFamily, String)> = Vec::new();
        let mut capture: Vec<PlannedRoute> = Vec::new();
        let mut bypass: Vec<PlannedBypass> = Vec::new();
        let mut physical_defaults: Vec<PhysicalDefault> = Vec::new();

        if inventory.routing_table_unreadable {
            findings.push(finding(
                ConflictScenario::RoutingTableUnreadable,
                TunConflictKind::Unconfirmed("routing_table_unreadable".to_owned()),
                "路由表无法读取，无法确认第三方网络状态；已按安全策略拒绝启动".to_owned(),
                vec![evidence(
                    "",
                    None,
                    "routing-table".to_owned(),
                    RouteScope::Global,
                    None,
                    None,
                    ResourceOwner::Unknown,
                    OwnershipConfidence::Unknown,
                    None,
                    "unreadable_routing_table",
                    None,
                    "修复系统命令执行权限或重启后重试",
                )],
            ));
        }
        if inventory.interface_table_unreadable {
            findings.push(finding(
                ConflictScenario::InterfaceTableUnreadable,
                TunConflictKind::Unconfirmed("interface_table_unreadable".to_owned()),
                "网卡列表无法读取，无法确认现有 utun；已按安全策略拒绝启动".to_owned(),
                vec![evidence(
                    "",
                    None,
                    "interfaces".to_owned(),
                    RouteScope::Global,
                    None,
                    None,
                    ResourceOwner::Unknown,
                    OwnershipConfidence::Unknown,
                    None,
                    "unreadable_interface_table",
                    None,
                    "修复 ifconfig 执行权限后重试",
                )],
            ));
        }
        if inventory.dns_table_unreadable {
            findings.push(finding(
                ConflictScenario::DnsTableUnreadable,
                TunConflictKind::Unconfirmed("dns_table_unreadable".to_owned()),
                "系统 DNS 解析器配置无法读取，无法确认第三方分流 DNS；已拒绝启动".to_owned(),
                vec![evidence(
                    "",
                    None,
                    "dns-resolvers".to_owned(),
                    RouteScope::Global,
                    None,
                    None,
                    ResourceOwner::Unknown,
                    OwnershipConfidence::Unknown,
                    None,
                    "unreadable_dns_table",
                    None,
                    "检查 scutil --dns 是否可用后重试",
                )],
            ));
        }

        // Own residual transaction: a pending journal without a live own
        // session must be recovered before a new session can plan routes.
        if inventory.own.journal_pending && inventory.own.active_ifname.is_none() {
            let stage = inventory
                .own
                .journal_stage
                .clone()
                .unwrap_or_else(|| "pending".to_owned());
            findings.push(finding(
                ConflictScenario::OwnResidualTransaction,
                TunConflictKind::Explicit(format!("own_residual_transaction:{stage}")),
                "检测到 MuxLayer 自己的未完成路由事务，需要先完成恢复".to_owned(),
                vec![evidence(
                    inventory
                        .own
                        .journal_ifname
                        .as_deref()
                        .unwrap_or(""),
                    None,
                    inventory
                        .own
                        .owned_routes
                        .first()
                        .cloned()
                        .unwrap_or_else(|| "native-tun-journal".to_owned()),
                    RouteScope::Global,
                    None,
                    Some("原生 TUN 接管".to_owned()),
                    ResourceOwner::MuxLayer,
                    OwnershipConfidence::Confirmed,
                    None,
                    "own_residual_transaction",
                    Some("恢复完成后即可重新规划并启动".to_owned()),
                    "运行 Watchdog/恢复脚本（scripts/recover-network.sh --apply）清理自己的残留事务",
                )],
            ));
        }

        // Global defaults per family: only globally-scoped defaults count.
        // Interface-scoped (IFSCOPE) and link-local defaults are never treated
        // as global takeovers.
        let mut physical_by_family: Vec<(IpFamily, PhysicalDefault)> = Vec::new();
        for family in [IpFamily::V4, IpFamily::V6] {
            let globals = inventory.effective_defaults(family);
            let mut physical: Option<PhysicalDefault> = None;
            for route in &globals {
                match route.interface_role {
                    InterfaceRole::TunnelLike => {
                        let scenario = if route.provider_hint.as_deref() == Some("tailscale") {
                            ConflictScenario::TailscaleExitNode
                        } else {
                            ConflictScenario::ThirdPartyGlobalTun
                        };
                        findings.push(finding(
                            scenario,
                            TunConflictKind::Explicit(format!(
                                "third_party_global_default:{}",
                                route.interface
                            )),
                            format!(
                                "{:?} 全局默认路由由 {} 接管，与原生 TUN 真实冲突",
                                family, route.interface
                            ),
                            vec![evidence(
                                &route.interface,
                                Some(family),
                                default_prefix_label(family).to_owned(),
                                RouteScope::Global,
                                route.gateway.clone(),
                                Some("MuxLayer 原生 TUN".to_owned()),
                                route.owner,
                                route.ownership_confidence,
                                route.provider_hint.clone(),
                                if scenario == ConflictScenario::TailscaleExitNode {
                                    "tailscale_exit_node_global_default".to_owned()
                                } else {
                                    "third_party_global_default".to_owned()
                                },
                                None,
                                "先断开该 VPN 的 Exit Node/全局接管后再启动；MuxLayer 不会自动停止它",
                            )],
                        ));
                    }
                    InterfaceRole::Loopback => {
                        findings.push(finding(
                            ConflictScenario::ThirdPartyGlobalTun,
                            TunConflictKind::Explicit(format!(
                                "default_route_on_loopback:{}",
                                route.interface
                            )),
                            format!("{:?} 全局默认路由指向回环接口", family),
                            vec![evidence(
                                &route.interface,
                                Some(family),
                                default_prefix_label(family).to_owned(),
                                RouteScope::Global,
                                route.gateway.clone(),
                                Some("MuxLayer 原生 TUN".to_owned()),
                                route.owner,
                                route.ownership_confidence,
                                None,
                                "default_route_on_loopback",
                                None,
                                "检查系统路由配置后再启动",
                            )],
                        ));
                    }
                    InterfaceRole::Physical => {
                        if physical.is_none() {
                            physical = Some(PhysicalDefault {
                                family,
                                interface: route.interface.clone(),
                                gateway: route.gateway.clone(),
                            });
                        }
                    }
                    InterfaceRole::VirtualOther => {
                        findings.push(finding(
                            ConflictScenario::PhysicalDefaultUnknown,
                            TunConflictKind::Unconfirmed(format!(
                                "default_route_owner_unknown:{}",
                                route.interface
                            )),
                            format!(
                                "{:?} 全局默认路由位于无法确认归属的接口 {}",
                                family, route.interface
                            ),
                            vec![evidence(
                                &route.interface,
                                Some(family),
                                default_prefix_label(family).to_owned(),
                                RouteScope::Global,
                                route.gateway.clone(),
                                Some("MuxLayer 原生 TUN".to_owned()),
                                route.owner,
                                route.ownership_confidence,
                                route.provider_hint.clone(),
                                "unknown_default_owner",
                                None,
                                "确认该接口对应的网络软件并显式处理后再启动",
                            )],
                        ));
                    }
                }
            }
            if let Some(default) = physical {
                physical_defaults.push(default.clone());
                physical_by_family.push((family, default));
            }
        }

        // Build capture routes.
        let physical_v4 = physical_by_family
            .iter()
            .find(|(family, _)| *family == IpFamily::V4)
            .map(|(_, default)| default);
        let physical_v6 = physical_by_family
            .iter()
            .find(|(family, _)| *family == IpFamily::V6)
            .map(|(_, default)| default);
        let mut include_ipv6 = false;
        match request.strategy {
            CoexistenceStrategy::Auto | CoexistenceStrategy::Exclusive => {
                if physical_v4.is_some() {
                    capture.push(planned_route(
                        IpFamily::V4,
                        "0.0.0.0".parse().unwrap(),
                        1,
                        CaptureOrigin::AutoSplitDefault,
                    ));
                    capture.push(planned_route(
                        IpFamily::V4,
                        "128.0.0.0".parse().unwrap(),
                        1,
                        CaptureOrigin::AutoSplitDefault,
                    ));
                } else if !inventory.routing_table_unreadable {
                    findings.push(finding(
                        ConflictScenario::NoPhysicalDefaultForFamily,
                        TunConflictKind::Explicit("no_physical_default:v4".to_owned()),
                        "没有可用的物理 IPv4 默认出口，无法建立原生 TUN 接管".to_owned(),
                        vec![evidence(
                            "",
                            Some(IpFamily::V4),
                            "0.0.0.0/0".to_owned(),
                            RouteScope::Global,
                            None,
                            Some("MuxLayer 原生 TUN".to_owned()),
                            ResourceOwner::System,
                            OwnershipConfidence::Confirmed,
                            None,
                            "no_physical_default",
                            None,
                            "先连接可用的 IPv4 网络后重试",
                        )],
                    ));
                }
                if physical_v6.is_some() {
                    include_ipv6 = true;
                    capture.push(planned_route(
                        IpFamily::V6,
                        "::".parse().unwrap(),
                        1,
                        CaptureOrigin::AutoSplitDefault,
                    ));
                    capture.push(planned_route(
                        IpFamily::V6,
                        "8000::".parse().unwrap(),
                        1,
                        CaptureOrigin::AutoSplitDefault,
                    ));
                } else {
                    findings.push(finding(
                        ConflictScenario::NoPhysicalDefaultForFamily,
                        TunConflictKind::NoConflict,
                        "当前没有物理 IPv6 默认出口，本轮只接管 IPv4，不写入 IPv6 路由".to_owned(),
                        vec![evidence(
                            "",
                            Some(IpFamily::V6),
                            "::/0".to_owned(),
                            RouteScope::Global,
                            None,
                            None,
                            ResourceOwner::System,
                            OwnershipConfidence::Confirmed,
                            None,
                            "ipv6_not_captured",
                            Some("IPv6 默认出口出现后可重新规划".to_owned()),
                            "无需操作",
                        )],
                    ));
                }
            }
            CoexistenceStrategy::Selective => {
                if request.selective_capture.is_empty() {
                    findings.push(finding(
                        ConflictScenario::CaptureRangeOverlap,
                        TunConflictKind::Explicit("selective_capture_empty".to_owned()),
                        "选择性接管未配置目标范围".to_owned(),
                        vec![evidence(
                            "",
                            None,
                            "selective_capture".to_owned(),
                            RouteScope::Global,
                            None,
                            Some("MuxLayer 原生 TUN".to_owned()),
                            ResourceOwner::MuxLayer,
                            OwnershipConfidence::Confirmed,
                            None,
                            "selective_capture_empty",
                            None,
                            "在设置中添加至少一个 CIDR 目标范围",
                        )],
                    ));
                }
                for raw in &request.selective_capture {
                    match parse_capture_cidr(raw) {
                        Ok((network, prefix_len)) => {
                            let family = if network.is_ipv4() {
                                IpFamily::V4
                            } else {
                                IpFamily::V6
                            };
                            let has_physical = match family {
                                IpFamily::V4 => physical_v4.is_some(),
                                IpFamily::V6 => physical_v6.is_some(),
                            };
                            if !has_physical {
                                findings.push(finding(
                                    ConflictScenario::NoPhysicalDefaultForFamily,
                                    TunConflictKind::Explicit(format!(
                                        "no_physical_default:{}",
                                        if family == IpFamily::V4 { "v4" } else { "v6" }
                                    )),
                                    format!(
                                        "选择性范围 {network}/{prefix_len} 没有对应的物理默认出口"
                                    ),
                                    vec![evidence(
                                        "",
                                        Some(family),
                                        format!("{network}/{prefix_len}"),
                                        RouteScope::Global,
                                        None,
                                        Some("MuxLayer 原生 TUN".to_owned()),
                                        ResourceOwner::System,
                                        OwnershipConfidence::Confirmed,
                                        None,
                                        "no_physical_default",
                                        None,
                                        "移除该范围或先连接对应地址族的物理网络",
                                    )],
                                ));
                                continue;
                            }
                            if family == IpFamily::V6 {
                                include_ipv6 = true;
                            }
                            if !capture.iter().any(|item| {
                                item.network == network && item.prefix_len == prefix_len
                            }) {
                                capture.push(planned_route(
                                    family,
                                    network,
                                    prefix_len,
                                    CaptureOrigin::Selective,
                                ));
                            }
                        }
                        Err(message) => {
                            findings.push(finding(
                                ConflictScenario::CaptureRangeOverlap,
                                TunConflictKind::Explicit("invalid_selective_capture".to_owned()),
                                format!("选择性接管范围 {raw:?} 无效：{message}"),
                                vec![evidence(
                                    "",
                                    None,
                                    raw.clone(),
                                    RouteScope::Global,
                                    None,
                                    Some("MuxLayer 原生 TUN".to_owned()),
                                    ResourceOwner::MuxLayer,
                                    OwnershipConfidence::Confirmed,
                                    None,
                                    "invalid_capture_prefix",
                                    None,
                                    "修正配置中的 CIDR",
                                )],
                            ));
                        }
                    }
                }
            }
        }

        // Upstream/DNS bypass endpoints must stay on the physical path.
        for address in &request.excluded_ips {
            if address.is_loopback() || address.is_unspecified() || address.is_multicast() {
                continue;
            }
            let family = if address.is_ipv4() {
                IpFamily::V4
            } else {
                IpFamily::V6
            };
            // Only an address covered by one of our capture routes can ever
            // enter the TUN; other families/ranges stay on their normal path.
            let capture_covering: Vec<&PlannedRoute> = capture
                .iter()
                .filter(|item| {
                    item.family == family
                        && prefix_contains(item.network, item.prefix_len, *address)
                })
                .collect();
            if capture_covering.is_empty() {
                continue;
            }
            let max_capture_len = capture_covering
                .iter()
                .map(|item| item.prefix_len)
                .max()
                .unwrap_or(0);
            // An existing more specific route already keeps this endpoint off
            // our TUN (LAN route, Tailscale DNS host route, split VPN route).
            let already_off_tun = inventory.non_own_routes().any(|route| {
                route.scope == RouteScope::Global
                    && route.family == family
                    && route.network.is_some()
                    && route.prefix_len.is_some()
                    && route.prefix_len.unwrap_or(0) > max_capture_len
                    && prefix_contains(
                        route.network.unwrap(),
                        route.prefix_len.unwrap_or(0),
                        *address,
                    )
            });
            if already_off_tun {
                continue;
            }
            let Some(physical) = physical_by_family
                .iter()
                .find(|(item, _)| *item == family)
                .map(|(_, default)| default.clone())
            else {
                findings.push(finding(
                    ConflictScenario::NoPhysicalDefaultForFamily,
                    TunConflictKind::Explicit(format!(
                        "no_physical_default_for_bypass:{}",
                        if family == IpFamily::V4 { "v4" } else { "v6" }
                    )),
                    format!(
                        "上游/引导 DNS 端点 {address} 需要物理 {} 默认出口，但当前不存在",
                        if family == IpFamily::V4 {
                            "IPv4"
                        } else {
                            "IPv6"
                        }
                    ),
                    vec![evidence(
                        "",
                        Some(family),
                        format!("{address}/{}", family_prefix_len(*address)),
                        RouteScope::Global,
                        None,
                        Some("物理默认网关".to_owned()),
                        ResourceOwner::System,
                        OwnershipConfidence::Confirmed,
                        None,
                        "bypass_requires_physical_default",
                        None,
                        "连接对应地址族的物理网络，或移除使用该地址的节点/DNS 配置",
                    )],
                ));
                continue;
            };
            let host_prefix = family_prefix_len(*address);
            match &physical.gateway {
                Some(gateway) => bypass.push(PlannedBypass {
                    address: address.to_string(),
                    family,
                    interface: physical.interface.clone(),
                    gateway: gateway.clone(),
                }),
                None => findings.push(finding(
                    ConflictScenario::NoPhysicalDefaultForFamily,
                    TunConflictKind::Explicit(format!(
                        "physical_default_missing_gateway:{}",
                        physical.interface
                    )),
                    format!(
                        "物理默认出口 {} 没有可用网关，无法为 {address} 写入直连旁路路由",
                        physical.interface
                    ),
                    vec![evidence(
                        &physical.interface,
                        Some(family),
                        default_prefix_label(family).to_owned(),
                        RouteScope::Global,
                        None,
                        Some(format!("{address}/{host_prefix} via 物理网关")),
                        ResourceOwner::System,
                        OwnershipConfidence::Confirmed,
                        None,
                        "physical_default_missing_gateway",
                        None,
                        "检查物理接口默认网关后再启动",
                    )],
                )),
            }
        }

        // Existing route analysis.
        for family in [IpFamily::V4, IpFamily::V6] {
            if let Some(conflict) = combined_split_default(inventory, family) {
                findings.push(conflict);
            }
        }
        let mut idle_tunnel_interfaces: Vec<String> = Vec::new();
        let mut traffic_tunnel_interfaces: Vec<String> = Vec::new();
        let mut scoped_v6_defaults: Vec<&crate::network_inventory::InventoryDefaultRoute> =
            Vec::new();
        for route in &inventory.default_routes {
            if route.family == IpFamily::V6
                && matches!(
                    route.scope,
                    RouteScope::InterfaceScoped | RouteScope::LinkLocal
                )
                && route.interface_role == InterfaceRole::TunnelLike
            {
                scoped_v6_defaults.push(route);
            }
        }

        for route in inventory.routes.iter() {
            if route.low_signal || route.owner == ResourceOwner::MuxLayer {
                continue;
            }
            let family = route.family;
            if route.scope != RouteScope::Global {
                continue;
            }
            let Some(network) = route.network else {
                // Non-low-signal unparsed destination: overlap is not
                // provable, so it must not be silently ignored.
                findings.push(finding(
                    ConflictScenario::UnknownRouteOwnership,
                    TunConflictKind::Unconfirmed(format!(
                        "route_destination_unparsed:{}",
                        route.interface
                    )),
                    format!(
                        "接口 {} 上存在无法解析的路由目标 {}",
                        route.interface, route.destination
                    ),
                    vec![evidence(
                        &route.interface,
                        Some(family),
                        route.destination.clone(),
                        route.scope,
                        route.gateway.clone(),
                        Some("MuxLayer 原生 TUN".to_owned()),
                        route.owner,
                        route.ownership_confidence,
                        route.provider_hint.clone(),
                        "route_destination_unparsed",
                        None,
                        "检查该接口对应软件的路由配置后再启动",
                    )],
                ));
                continue;
            };
            let prefix_len = route.prefix_len.unwrap_or(0);
            if route.self_address_route {
                continue;
            }
            let role = inventory
                .interface(&route.interface)
                .map(|interface| interface.role)
                .unwrap_or(InterfaceRole::VirtualOther);

            // Split-default routes (half-internet /1 or broader) on another
            // interface are a real competing takeover.
            if prefix_len <= 1 {
                let scenario = if route.provider_hint.as_deref() == Some("tailscale") {
                    ConflictScenario::TailscaleExitNode
                } else {
                    ConflictScenario::SplitDefaultTakeover
                };
                findings.push(finding(
                    scenario,
                    TunConflictKind::Explicit(format!(
                        "third_party_split_default:{}:{}",
                        route.interface, route.destination
                    )),
                    format!(
                        "接口 {} 已写入分流默认路由 {}，与原生 TUN 的全局接管冲突",
                        route.interface, route.destination
                    ),
                    vec![evidence(
                        &route.interface,
                        Some(family),
                        route.destination.clone(),
                        route.scope,
                        route.gateway.clone(),
                        Some("MuxLayer /1 分裂默认路由".to_owned()),
                        route.owner,
                        route.ownership_confidence,
                        route.provider_hint.clone(),
                        "third_party_split_default",
                        None,
                        "先断开该全局 TUN/Exit Node，或改用不重叠的目标范围后再启动",
                    )],
                ));
                continue;
            }

            let mut collides = false;
            for item in &capture {
                if item.family != family
                    || !prefix_overlap(network, prefix_len, item.network, item.prefix_len)
                {
                    continue;
                }
                if prefix_len == item.prefix_len {
                    collides = true;
                    findings.push(finding(
                        ConflictScenario::CaptureRangeOverlap,
                        TunConflictKind::Explicit(format!(
                            "capture_prefix_collision:{}:{}",
                            item.destination, route.interface
                        )),
                        format!(
                            "计划接管的前缀 {} 已由 {} 上的路由占用",
                            item.destination, route.interface
                        ),
                        vec![evidence(
                            &route.interface,
                            Some(family),
                            route.destination.clone(),
                            route.scope,
                            route.gateway.clone(),
                            Some(format!("{} dev MuxLayer 原生 TUN", item.destination)),
                            route.owner,
                            route.ownership_confidence,
                            route.provider_hint.clone(),
                            "capture_prefix_collision",
                            None,
                            "先释放同前缀路由，或改用其他接管策略/范围",
                        )],
                    ));
                } else if prefix_len < item.prefix_len
                    && prefix_contains(network, prefix_len, item.network)
                {
                    collides = true;
                    findings.push(finding(
                        ConflictScenario::CaptureRangeOverlap,
                        TunConflictKind::Explicit(format!(
                            "capture_inside_broader_route:{}:{}",
                            item.destination, route.interface
                        )),
                        format!(
                            "计划接管的前缀 {} 位于 {} 上更宽路由 {} 之内",
                            item.destination, route.interface, route.destination
                        ),
                        vec![evidence(
                            &route.interface,
                            Some(family),
                            route.destination.clone(),
                            route.scope,
                            route.gateway.clone(),
                            Some(format!("{} dev MuxLayer 原生 TUN", item.destination)),
                            route.owner,
                            route.ownership_confidence,
                            route.provider_hint.clone(),
                            "capture_inside_broader_route",
                            None,
                            "选择不会被现有第三方路由覆盖的范围，或先处理该路由归属",
                        )],
                    ));
                }
            }
            if collides {
                continue;
            }
            if role == InterfaceRole::VirtualOther
                && capture.iter().any(|item| {
                    item.family == family
                        && prefix_overlap(network, prefix_len, item.network, item.prefix_len)
                })
            {
                findings.push(finding(
                    ConflictScenario::UnknownRouteOwnership,
                    TunConflictKind::Unconfirmed(format!(
                        "unknown_interface_route:{}:{}",
                        route.interface, route.destination
                    )),
                    format!(
                        "无法确认虚拟接口 {} 上的路由 {} 是否属于第三方 VPN",
                        route.interface, route.destination
                    ),
                    vec![evidence(
                        &route.interface,
                        Some(family),
                        route.destination.clone(),
                        route.scope,
                        route.gateway.clone(),
                        Some("MuxLayer 原生 TUN".to_owned()),
                        route.owner,
                        route.ownership_confidence,
                        route.provider_hint.clone(),
                        "unknown_interface_route",
                        None,
                        "确认该接口归属后重试",
                    )],
                ));
                continue;
            }

            // Everything else is preserved: a more specific route wins by
            // longest-prefix match, or lies outside the capture range.
            let (scenario, reason) = match role {
                InterfaceRole::Physical => (
                    ConflictScenario::LanPrivatePreserved,
                    "物理接口/局域网路由更具体或位于接管范围之外，继续走原路径".to_owned(),
                ),
                InterfaceRole::TunnelLike => match route.provider_hint.as_deref() {
                    Some("tailscale") => (
                        ConflictScenario::MeshRoutesPreserved,
                        "Tailscale Mesh 专用路由更具体，最长前缀匹配继续走原隧道".to_owned(),
                    ),
                    Some("meshvia") => (
                        ConflictScenario::MeshViaRoutesPreserved,
                        "MeshVia 专用路由更具体，最长前缀匹配继续走原隧道".to_owned(),
                    ),
                    _ => (
                        ConflictScenario::EnterpriseSplitVpnPreserved,
                        "第三方分流 VPN 的特定路由更具体，最长前缀匹配保留原出口".to_owned(),
                    ),
                },
                InterfaceRole::Loopback | InterfaceRole::VirtualOther => continue,
            };
            if role == InterfaceRole::TunnelLike
                && !traffic_tunnel_interfaces.contains(&route.interface)
            {
                traffic_tunnel_interfaces.push(route.interface.clone());
            }
            let key = (route.interface.clone(), family, route.destination.clone());
            if !preserved_keys.contains(&key) {
                preserved_keys.push(key);
                preserved.push(PreservedRoute {
                    interface: route.interface.clone(),
                    family,
                    destination: route.destination.clone(),
                    owner: route.owner,
                    ownership_confidence: route.ownership_confidence,
                    provider_hint: route.provider_hint.clone(),
                    scenario,
                    reason,
                });
            }
        }

        // Idle/dormant tunnel interfaces: no traffic-owning routes at all.
        for interface in inventory.tunnel_interfaces() {
            if interface.owner == ResourceOwner::MuxLayer || !interface.up {
                continue;
            }
            if traffic_tunnel_interfaces.contains(&interface.name) {
                continue;
            }
            let traffic_address = interface.has_traffic_address;
            if traffic_address && interface.provider_hint.is_some() {
                findings.push(finding(
                    ConflictScenario::UnknownRouteOwnership,
                    TunConflictKind::Unconfirmed(format!(
                        "vpn_provider_without_route_ownership:{}",
                        interface.name
                    )),
                    format!(
                        "检测到 {} 运行且接口 {} 已配置地址，但其路由所有权无法确认",
                        interface.provider_hint.as_deref().unwrap_or("VPN"),
                        interface.name
                    ),
                    vec![evidence(
                        &interface.name,
                        None,
                        "no-traffic-routes".to_owned(),
                        RouteScope::Global,
                        None,
                        Some("MuxLayer 原生 TUN".to_owned()),
                        interface.owner,
                        interface.ownership_confidence,
                        interface.provider_hint.clone(),
                        "vpn_provider_without_route_ownership",
                        Some("该 VPN 未写入全局/分流默认路由，或处于连接中间状态".to_owned()),
                        "确认该 VPN 已连接完成或完全断开后再启动 TUN",
                    )],
                ));
            } else if !idle_tunnel_interfaces.contains(&interface.name) {
                idle_tunnel_interfaces.push(interface.name.clone());
            }
        }

        if !idle_tunnel_interfaces.is_empty() {
            let evidence_items: Vec<ConflictEvidence> = idle_tunnel_interfaces
                .iter()
                .take(8)
                .map(|name| {
                    let interface = inventory.interface(name);
                    evidence(
                        name,
                        None,
                        "no-traffic-routes".to_owned(),
                        RouteScope::Global,
                        None,
                        None,
                        interface
                            .map(|item| item.owner)
                            .unwrap_or(ResourceOwner::Unknown),
                        interface
                            .map(|item| item.ownership_confidence)
                            .unwrap_or(OwnershipConfidence::Unknown),
                        interface.and_then(|item| item.provider_hint.clone()),
                        "idle_utun_no_traffic_routes",
                        Some("不承载用户流量；保留原状，不删除、不修改".to_owned()),
                        "无需操作",
                    )
                })
                .collect();
            findings.push(finding(
                ConflictScenario::IdleSystemUtun,
                TunConflictKind::NoConflict,
                format!(
                    "检测到 {} 个空闲/系统 utun（无全局默认或流量路由），可与原生 TUN 共存",
                    idle_tunnel_interfaces.len()
                ),
                evidence_items,
            ));
        }
        if !scoped_v6_defaults.is_empty() {
            let evidence_items: Vec<ConflictEvidence> = scoped_v6_defaults
                .iter()
                .take(8)
                .map(|route| {
                    evidence(
                        &route.interface,
                        Some(IpFamily::V6),
                        default_prefix_label(IpFamily::V6).to_owned(),
                        route.scope,
                        route.gateway.clone(),
                        None,
                        route.owner,
                        route.ownership_confidence,
                        route.provider_hint.clone(),
                        "ipv6_scoped_default_not_global",
                        Some("接口范围默认路由仅对绑定接口的查询生效，保留原状".to_owned()),
                        "无需操作",
                    )
                })
                .collect();
            findings.push(finding(
                ConflictScenario::Ipv6ScopedDefault,
                TunConflictKind::NoConflict,
                format!(
                    "检测到 {} 条接口范围 IPv6 默认路由（非全局），不构成接管冲突",
                    scoped_v6_defaults.len()
                ),
                evidence_items,
            ));
        }

        // Address overlap with MuxLayer's dedicated tunnel space and Fake-IP
        // pool (when Fake-IP is enabled).
        for interface in &inventory.interfaces {
            if interface.owner == ResourceOwner::MuxLayer {
                continue;
            }
            for raw in &interface.addresses {
                let Some(text) = raw.split('/').next() else {
                    continue;
                };
                let Ok(address) = text.parse::<IpAddr>() else {
                    continue;
                };
                let family = if address.is_ipv4() {
                    IpFamily::V4
                } else {
                    IpFamily::V6
                };
                if address_in_tunnel_space(address) {
                    findings.push(finding(
                        ConflictScenario::AddressRangeOverlap,
                        TunConflictKind::Explicit(format!(
                            "third_party_tunnel_address_overlap:{}",
                            interface.name
                        )),
                        format!(
                            "接口 {} 的地址 {} 落在 MuxLayer 专用隧道地址空间内",
                            interface.name, raw
                        ),
                        vec![evidence(
                            &interface.name,
                            Some(family),
                            raw.clone(),
                            RouteScope::Global,
                            Some(raw.clone()),
                            Some("172.19.0.1/30 / fdfe:dcba:9876::1/126".to_owned()),
                            interface.owner,
                            interface.ownership_confidence,
                            interface.provider_hint.clone(),
                            "tunnel_address_overlap",
                            None,
                            "释放该接口地址或更换第三方网络配置后再启动",
                        )],
                    ));
                }
                if address_in_fake_ip_space(address) {
                    if request.fake_ip {
                        findings.push(finding(
                            ConflictScenario::FakeIpAddressOverlap,
                            TunConflictKind::Explicit(format!(
                                "fake_ip_address_conflict:{}:{}",
                                interface.name, raw
                            )),
                            format!(
                                "Fake-IP 地址池与接口 {} 的地址 {} 重叠",
                                interface.name, raw
                            ),
                            vec![evidence(
                                &interface.name,
                                Some(family),
                                raw.clone(),
                                RouteScope::Global,
                                Some(raw.clone()),
                                Some("Fake-IP 地址池".to_owned()),
                                interface.owner,
                                interface.ownership_confidence,
                                interface.provider_hint.clone(),
                                "fake_ip_address_conflict",
                                Some("关闭 Fake-IP，或释放该地址范围后即可共存".to_owned()),
                                "关闭 Fake-IP 或停止占用 198.18.0.0/16 的第三方 TUN 后再启动",
                            )],
                        ));
                    } else {
                        findings.push(finding(
                            ConflictScenario::FakeIpAddressOverlap,
                            TunConflictKind::NoConflict,
                            format!(
                                "接口 {} 占用 Fake-IP 地址空间 {}，但 MuxLayer Fake-IP 未启用",
                                interface.name, raw
                            ),
                            vec![evidence(
                                &interface.name,
                                Some(family),
                                raw.clone(),
                                RouteScope::Global,
                                Some(raw.clone()),
                                None,
                                interface.owner,
                                interface.ownership_confidence,
                                interface.provider_hint.clone(),
                                "fake_ip_space_disabled",
                                Some("Fake-IP 保持关闭时不会分配冲突地址".to_owned()),
                                "如需启用 Fake-IP，请先释放该地址范围",
                            )],
                        ));
                    }
                }
            }
        }
        if request.fake_ip {
            for route in inventory.non_own_routes() {
                let Some(network) = route.network else {
                    continue;
                };
                let Some(prefix_len) = route.prefix_len else {
                    continue;
                };
                let (fake_base, fake_len) = if network.is_ipv4() {
                    (
                        IpAddr::V4(crate::network_inventory::FAKE_IP_V4_SUBNET.0),
                        crate::network_inventory::FAKE_IP_V4_SUBNET.1,
                    )
                } else {
                    (
                        IpAddr::V6(crate::network_inventory::FAKE_IP_V6_SUBNET.0),
                        crate::network_inventory::FAKE_IP_V6_SUBNET.1,
                    )
                };
                if prefix_len > 1
                    && route.scope == RouteScope::Global
                    && !route.self_address_route
                    && prefix_overlap(network, prefix_len, fake_base, fake_len)
                {
                    findings.push(finding(
                        ConflictScenario::FakeIpAddressOverlap,
                        TunConflictKind::Explicit(format!(
                            "fake_ip_route_conflict:{}:{}",
                            route.interface, route.destination
                        )),
                        format!("第三方路由 {} 占用 Fake-IP 地址池范围", route.destination),
                        vec![evidence(
                            &route.interface,
                            Some(if network.is_ipv4() {
                                IpFamily::V4
                            } else {
                                IpFamily::V6
                            }),
                            route.destination.clone(),
                            route.scope,
                            route.gateway.clone(),
                            Some("Fake-IP 地址池".to_owned()),
                            route.owner,
                            route.ownership_confidence,
                            route.provider_hint.clone(),
                            "fake_ip_route_conflict",
                            Some("关闭 Fake-IP，或释放该地址范围后即可共存".to_owned()),
                            "关闭 Fake-IP 或停止占用该地址范围的第三方 TUN 后再启动",
                        )],
                    ));
                }
            }
        }

        // DNS coexistence: third-party split/search suffixes stay on their
        // original resolvers; overlapping MuxLayer split rules are surfaced
        // instead of silently overriding them.
        if !inventory.preserved_dns.is_empty() {
            let evidence_items: Vec<ConflictEvidence> = inventory
                .preserved_dns
                .iter()
                .take(8)
                .map(|item| {
                    evidence(
                        item.interface.as_deref().unwrap_or("system"),
                        None,
                        format!("dns:{}", item.suffix),
                        RouteScope::Global,
                        Some(item.servers.join(", ")),
                        None,
                        if item.interface.is_some() {
                            ResourceOwner::ThirdParty
                        } else {
                            ResourceOwner::System
                        },
                        OwnershipConfidence::Inferred,
                        None,
                        "third_party_dns_preserved",
                        Some(
                            "第三方 split/search DNS 继续由原解析器处理，不进入 Fake-IP".to_owned(),
                        ),
                        "无需操作",
                    )
                })
                .collect();
            findings.push(finding(
                ConflictScenario::DnsSuffixPreserved,
                TunConflictKind::NoConflict,
                format!(
                    "检测到 {} 个第三方/局域网 DNS 后缀，保留其原解析器",
                    inventory.preserved_dns.len()
                ),
                evidence_items,
            ));
        }
        for raw in &request.dns_split_suffixes {
            let Some(suffix) = normalize_suffix(raw) else {
                continue;
            };
            for preserved in &inventory.preserved_dns {
                if suffixes_overlap(&suffix, &preserved.suffix) {
                    findings.push(finding(
                        ConflictScenario::DnsResolverOverlap,
                        TunConflictKind::NoConflict,
                        format!(
                            "MuxLayer DNS 分流后缀 {suffix} 与第三方解析器后缀 {} 重叠，共存期间第三方优先",
                            preserved.suffix
                        ),
                        vec![evidence(
                            preserved.interface.as_deref().unwrap_or("system"),
                            None,
                            format!("dns:{suffix} ↔ dns:{}", preserved.suffix),
                            RouteScope::Global,
                            Some(preserved.servers.join(", ")),
                            Some("MuxLayer DNS 分流".to_owned()),
                            ResourceOwner::ThirdParty,
                            OwnershipConfidence::Inferred,
                            None,
                            "dns_suffix_overlap_third_party_preserved",
                            Some(
                                "保留第三方解析器；同后缀的 MuxLayer 规则在共存期间不用于该域名"
                                    .to_owned(),
                            ),
                            "如不再需要重复规则，可从 MuxLayer DNS 分流中移除",
                        )],
                    ));
                }
            }
        }

        // Exclusive mode refuses third-party tunnel traffic routes instead of
        // silently sharing the default path.
        if request.strategy == CoexistenceStrategy::Exclusive {
            let tunnel_preserved: Vec<&PreservedRoute> = preserved
                .iter()
                .filter(|route| route.scenario != ConflictScenario::LanPrivatePreserved)
                .collect();
            if !tunnel_preserved.is_empty() {
                let interfaces: Vec<String> = tunnel_preserved
                    .iter()
                    .map(|route| route.interface.clone())
                    .collect::<std::collections::BTreeSet<_>>()
                    .into_iter()
                    .collect();
                findings.push(finding(
                    ConflictScenario::ExclusiveModeThirdPartyRoutes,
                    TunConflictKind::Partial(format!(
                        "exclusive_mode_third_party_routes:{}",
                        interfaces.join(",")
                    )),
                    "独占模式下存在第三方隧道分流路由；如需保留请改用自动共存".to_owned(),
                    tunnel_preserved
                        .iter()
                        .take(8)
                        .map(|route| {
                            evidence(
                                &route.interface,
                                Some(route.family),
                                route.destination.clone(),
                                RouteScope::Global,
                                None,
                                Some("MuxLayer 原生 TUN".to_owned()),
                                route.owner,
                                route.ownership_confidence,
                                route.provider_hint.clone(),
                                "exclusive_mode_third_party_routes",
                                Some("切换到自动共存即可保留这些第三方路由".to_owned()),
                                "改用自动共存，或断开该第三方 VPN 后再使用独占模式",
                            )
                        })
                        .collect(),
                ));
            }
        }

        // Keep observed route conflicts first in the summary, even before
        // installation when the helper cannot confirm the journal state.
        if inventory.own.journal_stage.as_deref() == Some("unreadable") {
            findings.push(finding(
                ConflictScenario::OwnJournalUnreadable,
                TunConflictKind::Unconfirmed("own_journal_unreadable".to_owned()),
                "无法确认原生 TUN 恢复日志状态，请检查特权服务是否已安装并运行。".to_owned(),
                Vec::new(),
            ));
        }

        let classification = findings
            .iter()
            .filter(|finding| finding.is_blocking())
            .max_by_key(|finding| {
                (
                    classification_rank(&finding.classification),
                    finding.scenario != ConflictScenario::OwnJournalUnreadable,
                )
            })
            .map(|finding| finding.classification.clone())
            .unwrap_or(TunConflictKind::NoConflict);

        // Nothing observed at all: an informational finding keeps the UI
        // honest about an empty observation.
        if findings.is_empty() {
            findings.push(finding(
                ConflictScenario::NoThirdPartyNetwork,
                TunConflictKind::NoConflict,
                "未检测到第三方隧道或冲突路由，可直接接管系统默认流量".to_owned(),
                Vec::new(),
            ));
        }

        preserved.sort_by(|left, right| {
            left.interface
                .cmp(&right.interface)
                .then_with(|| left.destination.cmp(&right.destination))
        });

        RoutePlan {
            strategy: request.strategy,
            inventory_generation: inventory.generation,
            classification,
            findings,
            capture,
            bypass,
            preserved,
            physical_defaults,
            include_ipv6,
            preserved_dns: inventory.preserved_dns.clone(),
            fallback_system_dns: inventory.fallback_system_dns.clone(),
        }
    }
}

fn finding(
    scenario: ConflictScenario,
    classification: TunConflictKind,
    summary: String,
    evidence: Vec<ConflictEvidence>,
) -> ConflictFinding {
    ConflictFinding {
        scenario,
        classification,
        summary,
        evidence: evidence.into_iter().take(8).collect(),
    }
}

#[allow(clippy::too_many_arguments)]
fn evidence(
    interface: &str,
    family: Option<IpFamily>,
    destination_prefix: String,
    scope: RouteScope,
    existing_next_hop: Option<String>,
    planned_next_hop: Option<String>,
    owner: ResourceOwner,
    ownership_confidence: OwnershipConfidence,
    provider_hint: Option<String>,
    conflict_type: impl Into<String>,
    coexist_condition: Option<String>,
    user_action: impl Into<String>,
) -> ConflictEvidence {
    ConflictEvidence {
        interface: interface.to_owned(),
        family,
        destination_prefix,
        scope,
        existing_next_hop,
        planned_next_hop,
        owner,
        ownership_confidence,
        provider_hint,
        conflict_type: conflict_type.into(),
        coexist_condition,
        user_action: user_action.into(),
    }
}

fn planned_route(
    family: IpFamily,
    network: IpAddr,
    prefix_len: u8,
    origin: CaptureOrigin,
) -> PlannedRoute {
    PlannedRoute {
        family,
        destination: format!("{network}/{prefix_len}"),
        network,
        prefix_len,
        origin,
    }
}

/// Result of re-validating a plan against a freshly collected inventory
/// immediately before commit (the helper repeats its own preflight under
/// root as the final gate).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanDrift {
    pub summary: String,
    pub new_classification: TunConflictKind,
    pub fresh_plan: RoutePlan,
}

/// Re-plans against fresh inventory. A start may proceed only when the fresh
/// plan is still unblocked and the capture/bypass/physical defaults did not
/// change between planning and commit.
pub fn verify_plan_before_commit(
    planned: &RoutePlan,
    fresh_inventory: &NetworkInventory,
    request: &RoutePlanRequest,
) -> Result<RoutePlan, Box<PlanDrift>> {
    let fresh = RouteCoordinator::plan(fresh_inventory, request);
    if fresh.is_blocked() {
        return Err(Box::new(PlanDrift {
            summary: format!(
                "提交前复检发现新的冲突：{}",
                fresh.detail().unwrap_or_else(|| "unknown".to_owned())
            ),
            new_classification: fresh.classification.clone(),
            fresh_plan: fresh,
        }));
    }
    let capture_changed = planned.capture_targets() != fresh.capture_targets();
    let physical_changed = {
        let left: Vec<(IpFamily, String, Option<String>)> = planned
            .physical_defaults
            .iter()
            .map(|item| (item.family, item.interface.clone(), item.gateway.clone()))
            .collect();
        let right: Vec<(IpFamily, String, Option<String>)> = fresh
            .physical_defaults
            .iter()
            .map(|item| (item.family, item.interface.clone(), item.gateway.clone()))
            .collect();
        left != right
    };
    let bypass_changed = planned.bypass != fresh.bypass;
    if capture_changed || physical_changed || bypass_changed {
        let mut reasons = Vec::new();
        if physical_changed {
            reasons.push("物理默认出口已变化".to_owned());
        }
        if capture_changed {
            reasons.push("接管路由范围已变化".to_owned());
        }
        if bypass_changed {
            reasons.push("上游旁路端点已变化".to_owned());
        }
        return Err(Box::new(PlanDrift {
            summary: format!("提交前复检发现规划漂移：{}", reasons.join("；")),
            new_classification: TunConflictKind::Unconfirmed("plan_drift_before_commit".to_owned()),
            fresh_plan: fresh,
        }));
    }
    Ok(fresh)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network_inventory::OwnResources;
    use crate::network_inventory::{
        build_inventory, DnsResolverRole, InventoryDefaultRoute, InventoryDnsResolver,
        InventoryInterface, InventoryRoute, NetworkInventory, OwnInventory,
    };
    use meshvia_gateway::snapshot::SystemProxyConfig;

    fn v4(raw: &str) -> IpAddr {
        raw.parse().unwrap()
    }
    fn v6(raw: &str) -> IpAddr {
        raw.parse().unwrap()
    }

    fn base_inventory() -> NetworkInventory {
        NetworkInventory {
            generation: 1,
            observed_at_ms: 1,
            interfaces: vec![
                InventoryInterface {
                    name: "en1".to_owned(),
                    role: InterfaceRole::Physical,
                    up: true,
                    running: true,
                    mtu: Some(1500),
                    addresses: vec!["10.9.9.108/24".to_owned()],
                    owner: ResourceOwner::System,
                    ownership_confidence: OwnershipConfidence::Confirmed,
                    provider_hint: None,
                    has_traffic_address: true,
                },
                InventoryInterface {
                    name: "utun6".to_owned(),
                    role: InterfaceRole::TunnelLike,
                    up: true,
                    running: true,
                    mtu: Some(1280),
                    addresses: vec!["100.122.109.61/32".to_owned()],
                    owner: ResourceOwner::Unknown,
                    ownership_confidence: OwnershipConfidence::Unknown,
                    provider_hint: None,
                    has_traffic_address: true,
                },
            ],
            routes: Vec::new(),
            default_routes: vec![InventoryDefaultRoute {
                family: IpFamily::V4,
                interface: "en1".to_owned(),
                gateway: Some("10.9.9.1".to_owned()),
                flags: "UGScg".to_owned(),
                scope: RouteScope::Global,
                owner: ResourceOwner::System,
                ownership_confidence: OwnershipConfidence::Confirmed,
                provider_hint: None,
                interface_role: InterfaceRole::Physical,
            }],
            dns_resolvers: Vec::new(),
            preserved_dns: Vec::new(),
            fallback_system_dns: Vec::new(),
            system_proxy: SystemProxyConfig::default(),
            local_proxies: Vec::new(),
            providers: Vec::new(),
            own: OwnInventory::default(),
            routing_table_unreadable: false,
            interface_table_unreadable: false,
            dns_table_unreadable: false,
            hardware_ports_unreadable: false,
            limitations: Vec::new(),
        }
    }

    fn route(
        interface: &str,
        destination: &str,
        prefix_len: u8,
        gateway: Option<&str>,
    ) -> InventoryRoute {
        InventoryRoute {
            interface: interface.to_owned(),
            family: if destination.contains(':') {
                IpFamily::V6
            } else {
                IpFamily::V4
            },
            destination: format!("{destination}/{prefix_len}"),
            network: Some(if destination.contains(':') {
                v6(destination)
            } else {
                v4(destination)
            }),
            prefix_len: Some(prefix_len),
            gateway: gateway.map(str::to_owned),
            flags: "UGSc".to_owned(),
            scope: RouteScope::Global,
            owner: ResourceOwner::Unknown,
            ownership_confidence: OwnershipConfidence::Unknown,
            provider_hint: None,
            self_address_route: false,
            low_signal: false,
        }
    }

    fn auto_request() -> RoutePlanRequest {
        RoutePlanRequest {
            strategy: CoexistenceStrategy::Auto,
            ..RoutePlanRequest::default()
        }
    }

    #[test]
    fn scoped_utun_defaults_and_mesh_routes_are_coexistable_in_auto_mode() {
        let mut inventory = base_inventory();
        inventory.default_routes.push(InventoryDefaultRoute {
            family: IpFamily::V4,
            interface: "utun6".to_owned(),
            gateway: None,
            flags: "UCSIg".to_owned(),
            scope: RouteScope::InterfaceScoped,
            owner: ResourceOwner::ThirdParty,
            ownership_confidence: OwnershipConfidence::Inferred,
            provider_hint: Some("tailscale".to_owned()),
            interface_role: InterfaceRole::TunnelLike,
        });
        inventory.default_routes.push(InventoryDefaultRoute {
            family: IpFamily::V6,
            interface: "utun0".to_owned(),
            gateway: Some("fe80::%utun0".to_owned()),
            flags: "UGcIg".to_owned(),
            scope: RouteScope::InterfaceScoped,
            owner: ResourceOwner::Unknown,
            ownership_confidence: OwnershipConfidence::Unknown,
            provider_hint: None,
            interface_role: InterfaceRole::TunnelLike,
        });
        inventory
            .routes
            .push(route("utun6", "100.100.100.100", 32, None));
        inventory
            .routes
            .push(route("utun6", "100.65.91.95", 32, None));
        inventory
            .routes
            .push(route("utun6", "fd7a:115c:a1e0::", 48, None));

        let plan = RouteCoordinator::plan(&inventory, &auto_request());
        assert!(
            !plan.is_blocked(),
            "Auto coexistence must allow Tailscale mesh: {:?}",
            plan.classification
        );
        assert_eq!(
            plan.capture_strings(),
            vec!["0.0.0.0/1".to_owned(), "128.0.0.0/1".to_owned()]
        );
        assert!(plan.preserved.iter().any(|route| {
            route.destination == "100.100.100.100/32"
                && route.scenario == ConflictScenario::EnterpriseSplitVpnPreserved
        }));
        assert!(plan.findings.iter().any(|finding| {
            finding.scenario == ConflictScenario::Ipv6ScopedDefault && !finding.is_blocking()
        }));
    }

    #[test]
    fn global_default_on_a_third_party_utun_is_refused_even_with_physical_default() {
        let mut inventory = base_inventory();
        inventory.default_routes.push(InventoryDefaultRoute {
            family: IpFamily::V4,
            interface: "utun7".to_owned(),
            gateway: Some("198.18.0.1".to_owned()),
            flags: "UGScg".to_owned(),
            scope: RouteScope::Global,
            owner: ResourceOwner::ThirdParty,
            ownership_confidence: OwnershipConfidence::Inferred,
            provider_hint: Some("clash".to_owned()),
            interface_role: InterfaceRole::TunnelLike,
        });
        let plan = RouteCoordinator::plan(&inventory, &auto_request());
        assert!(plan.is_blocked());
        assert!(matches!(
            plan.classification,
            TunConflictKind::Explicit(ref detail)
                if detail.contains("third_party_global_default:utun7")
        ));
        let finding = plan
            .findings
            .iter()
            .find(|finding| finding.scenario == ConflictScenario::ThirdPartyGlobalTun)
            .unwrap();
        let evidence = &finding.evidence[0];
        assert_eq!(evidence.interface, "utun7");
        assert_eq!(evidence.family, Some(IpFamily::V4));
        assert_eq!(evidence.destination_prefix, "0.0.0.0/0");
        assert_eq!(evidence.scope, RouteScope::Global);
        assert_eq!(evidence.existing_next_hop.as_deref(), Some("198.18.0.1"));
        assert!(evidence.planned_next_hop.is_some());
    }

    #[test]
    fn tailscale_exit_node_split_default_is_refused_with_hint() {
        let mut inventory = base_inventory();
        inventory.routes.push(InventoryRoute {
            provider_hint: Some("tailscale".to_owned()),
            owner: ResourceOwner::ThirdParty,
            ownership_confidence: OwnershipConfidence::Inferred,
            ..route("utun6", "128.0.0.0", 1, None)
        });
        inventory.routes.push(InventoryRoute {
            provider_hint: Some("tailscale".to_owned()),
            owner: ResourceOwner::ThirdParty,
            ownership_confidence: OwnershipConfidence::Inferred,
            ..route("utun6", "0.0.0.0", 1, None)
        });
        let plan = RouteCoordinator::plan(&inventory, &auto_request());
        assert!(plan.is_blocked());
        assert!(plan.findings.iter().any(|finding| {
            finding.scenario == ConflictScenario::TailscaleExitNode
                && matches!(finding.classification, TunConflictKind::Explicit(_))
        }));
    }

    #[test]
    fn zero_based_half_routes_are_not_unspecified_hosts() {
        for (family, half, host) in [
            (IpFamily::V4, "0/1", "0.0.0.0"),
            (IpFamily::V6, "::/1", "::"),
        ] {
            let mut snapshot = observed_snapshot();
            let (routes, _) = meshvia_gateway::macos::parse_netstat(
                &format!("{half} link#9 Uc utun6\n{host} link#9 UH utun6"),
                family,
            );
            snapshot.routes.extend(routes);
            let inventory = build_inventory(&snapshot, &OwnResources::default());
            assert!(inventory.routes.last().unwrap().low_signal);
            let plan = RouteCoordinator::plan(&inventory, &auto_request());
            assert!(plan.is_blocked(), "global {half} was ignored");
        }
    }

    #[test]
    fn third_party_quarters_covering_ipv4_are_a_split_default() {
        let mut snapshot = observed_snapshot();
        let (routes, _) = meshvia_gateway::macos::parse_netstat(
            "128/2 link#9 Uc utun6\n0/2 link#9 Uc utun6\n192/2 link#9 Uc utun6\n64/2 link#9 Uc utun6",
            IpFamily::V4,
        );
        snapshot.routes.extend(routes);
        let inventory = build_inventory(&snapshot, &OwnResources::default());
        let plan = RouteCoordinator::plan(&inventory, &auto_request());
        assert!(plan.is_blocked(), "a union of four /2 routes owns all IPv4");
        let finding = plan
            .findings
            .iter()
            .find(|item| item.is_blocking())
            .unwrap();
        assert_eq!(finding.scenario, ConflictScenario::SplitDefaultTakeover);
        assert!(matches!(
            finding.classification,
            TunConflictKind::Explicit(_)
        ));
        assert!(finding
            .evidence
            .iter()
            .any(|item| item.destination_prefix == "0.0.0.0/2"));
    }

    #[test]
    fn mixed_prefixes_covering_ipv6_block_commit_even_with_physical_ipv4() {
        let mut snapshot = observed_snapshot();
        let request = auto_request();
        let initial = RouteCoordinator::plan(
            &build_inventory(&snapshot, &OwnResources::default()),
            &request,
        );
        let (routes, _) = meshvia_gateway::macos::parse_netstat(
            "::/2 link#9 Uc utun6\n4000::/2 link#9 Uc utun6\n8000::/2 link#9 Uc utun6\ne000::/3 link#9 Uc utun6\nc000::/3 link#9 Uc utun6",
            IpFamily::V6,
        );
        snapshot.routes.extend(routes);
        // A tunnel may appear after interface enumeration but before netstat.
        for interface in ["utun6", "utun99"] {
            for route in snapshot
                .routes
                .iter_mut()
                .filter(|route| route.family == IpFamily::V6)
            {
                route.interface = interface.to_owned();
            }
            let inventory = build_inventory(&snapshot, &OwnResources::default());
            let drift = verify_plan_before_commit(&initial, &inventory, &request);
            assert!(
                drift.is_err(),
                "a complete IPv6 takeover on {interface} appeared after planning"
            );
        }
    }

    #[test]
    fn partial_tunnel_ranges_and_scoped_mirrors_are_not_a_split_default() {
        let mut inventory = base_inventory();
        for net in ["0.0.0.0", "64.0.0.0", "192.0.0.0"] {
            inventory.routes.push(route("utun6", net, 2, None));
        }
        inventory.routes.push(route("utun6", "64.0.0.0", 2, None));
        inventory.routes.push(route("utun6", "64.0.0.0", 3, None));
        inventory.routes.push(InventoryRoute {
            owner: ResourceOwner::MuxLayer,
            ..route("utun6", "128.0.0.0", 2, None)
        });
        inventory.routes.push(InventoryRoute {
            scope: RouteScope::InterfaceScoped,
            ..route("utun6", "128.0.0.0", 2, None)
        });
        for net in ["0.0.0.0", "128.0.0.0"] {
            inventory.routes.push(InventoryRoute {
                scope: RouteScope::InterfaceScoped,
                owner: ResourceOwner::MuxLayer,
                ..route("en1", net, 1, Some("10.9.9.1"))
            });
        }
        let plan = RouteCoordinator::plan(&inventory, &auto_request());
        assert!(!plan.is_blocked(), "{:?}", plan.findings);
        assert!(plan
            .preserved
            .iter()
            .any(|item| item.destination == "192.0.0.0/2"));
    }

    #[test]
    fn exact_capture_prefix_collision_is_refused() {
        let mut inventory = base_inventory();
        inventory
            .routes
            .push(route("utun9", "203.0.113.0", 24, None));
        let request = RoutePlanRequest {
            strategy: CoexistenceStrategy::Selective,
            selective_capture: vec!["203.0.113.0/24".to_owned()],
            ..RoutePlanRequest::default()
        };
        let plan = RouteCoordinator::plan(&inventory, &request);
        assert!(plan.is_blocked());
        assert!(matches!(
            plan.classification,
            TunConflictKind::Explicit(ref detail) if detail.contains("capture_prefix_collision")
        ));

        // An auto /1 split-default route on another interface is refused too.
        let mut split = base_inventory();
        split.routes.push(route("utun9", "128.0.0.0", 1, None));
        let plan = RouteCoordinator::plan(&split, &auto_request());
        assert!(plan.is_blocked());
        assert!(matches!(
            plan.classification,
            TunConflictKind::Explicit(ref detail) if detail.contains("third_party_split_default")
        ));
    }

    #[test]
    fn ipv4_clean_ipv6_conflict_is_still_refused() {
        let mut inventory = base_inventory();
        inventory.default_routes.push(InventoryDefaultRoute {
            family: IpFamily::V6,
            interface: "en1".to_owned(),
            gateway: Some("fe80::1".to_owned()),
            flags: "UGc".to_owned(),
            scope: RouteScope::Global,
            owner: ResourceOwner::System,
            ownership_confidence: OwnershipConfidence::Confirmed,
            provider_hint: None,
            interface_role: InterfaceRole::Physical,
        });
        inventory.default_routes.push(InventoryDefaultRoute {
            family: IpFamily::V6,
            interface: "utun6".to_owned(),
            gateway: Some("fd7a::1".to_owned()),
            flags: "UGc".to_owned(),
            scope: RouteScope::Global,
            owner: ResourceOwner::ThirdParty,
            ownership_confidence: OwnershipConfidence::Inferred,
            provider_hint: None,
            interface_role: InterfaceRole::TunnelLike,
        });
        let plan = RouteCoordinator::plan(&inventory, &auto_request());
        assert!(plan.is_blocked());
        assert!(plan.findings.iter().any(|finding| {
            finding.scenario == ConflictScenario::ThirdPartyGlobalTun
                && finding
                    .evidence
                    .iter()
                    .any(|item| item.family == Some(IpFamily::V6))
        }));
    }

    #[test]
    fn tunnel_address_and_fake_ip_overlap_are_refused() {
        let mut inventory = base_inventory();
        inventory.interfaces.push(InventoryInterface {
            name: "utun7".to_owned(),
            role: InterfaceRole::TunnelLike,
            up: true,
            running: true,
            mtu: Some(1400),
            addresses: vec!["198.18.0.1/32".to_owned()],
            owner: ResourceOwner::Unknown,
            ownership_confidence: OwnershipConfidence::Unknown,
            provider_hint: None,
            has_traffic_address: true,
        });
        inventory.routes.push(InventoryRoute {
            interface: "utun7".to_owned(),
            self_address_route: true,
            ..route("utun7", "198.18.0.1", 32, None)
        });
        let without_fake = RouteCoordinator::plan(&inventory, &auto_request());
        assert!(!without_fake.is_blocked());
        assert!(without_fake.findings.iter().any(|finding| {
            finding.scenario == ConflictScenario::IdleSystemUtun && !finding.is_blocking()
        }));
        assert!(without_fake.findings.iter().any(|finding| {
            finding.scenario == ConflictScenario::FakeIpAddressOverlap && !finding.is_blocking()
        }));

        let with_fake = RouteCoordinator::plan(
            &inventory,
            &RoutePlanRequest {
                fake_ip: true,
                ..auto_request()
            },
        );
        assert!(with_fake.is_blocked());
        assert!(matches!(
            with_fake.classification,
            TunConflictKind::Explicit(ref detail) if detail.contains("fake_ip_address_conflict")
        ));

        inventory.interfaces.push(InventoryInterface {
            name: "utun8".to_owned(),
            role: InterfaceRole::TunnelLike,
            up: true,
            running: true,
            mtu: Some(1500),
            addresses: vec!["172.19.0.5/24".to_owned()],
            owner: ResourceOwner::Unknown,
            ownership_confidence: OwnershipConfidence::Unknown,
            provider_hint: None,
            has_traffic_address: true,
        });
        let overlap = RouteCoordinator::plan(&inventory, &auto_request());
        assert!(overlap.is_blocked());
        assert!(matches!(
            overlap.classification,
            TunConflictKind::Explicit(ref detail)
                if detail.contains("third_party_tunnel_address_overlap")
        ));
    }

    #[test]
    fn unreadable_journal_does_not_mask_an_unreadable_routing_table() {
        let mut inventory = base_inventory();
        inventory.routing_table_unreadable = true;
        let request = auto_request();
        let original = RouteCoordinator::plan(&inventory, &request);
        assert_eq!(
            original.detail().as_deref(),
            Some("routing_table_unreadable")
        );
        inventory.own.journal_stage = Some("unreadable".to_owned());
        let fresh = verify_plan_before_commit(&original, &inventory, &request).unwrap_err();
        assert_eq!(fresh.new_classification, original.classification);
        assert_eq!(
            fresh
                .fresh_plan
                .findings
                .iter()
                .filter(|f| f.is_blocking())
                .count(),
            2
        );
    }

    #[test]
    fn unreadable_journal_is_unconfirmed_without_masking_split_defaults() {
        let mut inventory = base_inventory();
        inventory.own.journal_stage = Some("unreadable".to_owned());
        let plan = RouteCoordinator::plan(&inventory, &auto_request());
        assert!(matches!(
            plan.classification,
            TunConflictKind::Unconfirmed(_)
        ));
        let view = crate::coexistence::build_view(&plan, &inventory, Default::default());
        assert!(!view.own.journal_present && !view.own.journal_pending);
        assert!(view
            .findings
            .iter()
            .any(|finding| finding.blocking && finding.scenario == "own_journal_unreadable"));
        assert!(!view
            .findings
            .iter()
            .any(|f| f.scenario == "own_residual_transaction"));

        inventory.routes.push(route("utun6", "0.0.0.0", 1, None));
        let plan = RouteCoordinator::plan(&inventory, &auto_request());
        assert!(matches!(plan.classification, TunConflictKind::Explicit(_)));
        let view = crate::coexistence::build_view(&plan, &inventory, Default::default());
        let mut blockers = view.findings.iter().filter(|f| f.blocking);
        assert_eq!(blockers.next().unwrap().scenario, "split_default_takeover");
        assert_eq!(blockers.next().unwrap().scenario, "own_journal_unreadable");
    }

    #[test]
    fn own_residual_transaction_blocks_until_recovered() {
        let mut inventory = base_inventory();
        inventory.own = OwnInventory {
            active_ifname: None,
            journal_ifname: Some("utun99".to_owned()),
            journal_present: true,
            journal_pending: true,
            journal_stage: Some("applying".to_owned()),
            owned_routes: vec!["0.0.0.0/1 dev utun99".to_owned()],
        };
        let plan = RouteCoordinator::plan(&inventory, &auto_request());
        assert!(plan.is_blocked());
        assert!(plan
            .findings
            .iter()
            .any(|finding| finding.scenario == ConflictScenario::OwnResidualTransaction));
    }

    #[test]
    fn exclusive_mode_refuses_split_vpn_routes_while_auto_preserves_them() {
        let mut inventory = base_inventory();
        inventory.routes.push(route("utun6", "10.20.0.0", 16, None));
        let auto = RouteCoordinator::plan(&inventory, &auto_request());
        assert!(!auto.is_blocked());
        assert!(auto
            .preserved
            .iter()
            .any(|item| item.destination == "10.20.0.0/16"));
        let exclusive = RouteCoordinator::plan(
            &inventory,
            &RoutePlanRequest {
                strategy: CoexistenceStrategy::Exclusive,
                ..auto_request()
            },
        );
        assert!(exclusive.is_blocked());
        assert!(matches!(
            exclusive.classification,
            TunConflictKind::Partial(ref detail)
                if detail.contains("exclusive_mode_third_party_routes")
        ));
    }

    #[test]
    fn selective_capture_preserves_other_networks_and_refuses_broader_coverage() {
        let mut inventory = base_inventory();
        inventory.interfaces.push(InventoryInterface {
            name: "en2".to_owned(),
            role: InterfaceRole::Physical,
            up: true,
            running: true,
            mtu: Some(1500),
            addresses: vec!["192.168.50.10/24".to_owned()],
            owner: ResourceOwner::System,
            ownership_confidence: OwnershipConfidence::Confirmed,
            provider_hint: None,
            has_traffic_address: true,
        });
        inventory
            .routes
            .push(route("en2", "192.168.50.0", 24, None));
        let request = RoutePlanRequest {
            strategy: CoexistenceStrategy::Selective,
            selective_capture: vec!["203.0.113.0/24".to_owned()],
            ..RoutePlanRequest::default()
        };
        let plan = RouteCoordinator::plan(&inventory, &request);
        assert!(!plan.is_blocked(), "{:?}", plan.classification);
        assert_eq!(plan.capture_strings(), vec!["203.0.113.0/24".to_owned()]);
        assert!(plan
            .preserved
            .iter()
            .any(|item| item.destination == "192.168.50.0/24"));

        // A broader third-party route covering the selected range is refused.
        inventory.routes.push(route("utun6", "203.0.0.0", 16, None));
        let covered = RouteCoordinator::plan(&inventory, &request);
        assert!(covered.is_blocked());
        assert!(matches!(
            covered.classification,
            TunConflictKind::Explicit(ref detail)
                if detail.contains("capture_inside_broader_route")
        ));
    }

    #[test]
    fn unknown_route_provider_without_routes_is_unconfirmed_not_silently_allowed() {
        let mut inventory = base_inventory();
        inventory.interfaces.push(InventoryInterface {
            name: "utun7".to_owned(),
            role: InterfaceRole::TunnelLike,
            up: true,
            running: true,
            mtu: Some(1400),
            addresses: vec!["100.88.0.2/32".to_owned()],
            owner: ResourceOwner::ThirdParty,
            ownership_confidence: OwnershipConfidence::Inferred,
            provider_hint: Some("tailscale".to_owned()),
            has_traffic_address: true,
        });
        let plan = RouteCoordinator::plan(&inventory, &auto_request());
        assert!(plan.is_blocked());
        assert!(matches!(
            plan.classification,
            TunConflictKind::Unconfirmed(ref detail)
                if detail.contains("vpn_provider_without_route_ownership")
        ));
    }

    #[test]
    fn unreadable_tables_fail_closed() {
        let mut inventory = base_inventory();
        inventory.routing_table_unreadable = true;
        let plan = RouteCoordinator::plan(&inventory, &auto_request());
        assert!(plan.is_blocked());
        assert!(matches!(
            plan.classification,
            TunConflictKind::Unconfirmed(ref detail) if detail == "routing_table_unreadable"
        ));
    }

    #[test]
    fn preserved_dns_and_overlapping_split_rule_do_not_block_but_are_documented() {
        let mut inventory = base_inventory();
        inventory.preserved_dns = vec![PreservedDnsSuffix {
            suffix: "ts.net".to_owned(),
            servers: vec!["100.100.100.100".to_owned()],
            interface: Some("utun6".to_owned()),
        }];
        let plan = RouteCoordinator::plan(
            &inventory,
            &RoutePlanRequest {
                dns_split_suffixes: vec!["internal.ts.net".to_owned()],
                ..auto_request()
            },
        );
        assert!(!plan.is_blocked());
        assert!(plan.findings.iter().any(|finding| {
            finding.scenario == ConflictScenario::DnsResolverOverlap
                && !finding.is_blocking()
                && finding.evidence[0]
                    .coexist_condition
                    .as_deref()
                    .unwrap_or("")
                    .contains("第三方解析器")
        }));
        assert!(plan.findings.iter().any(|finding| {
            finding.scenario == ConflictScenario::DnsSuffixPreserved && !finding.is_blocking()
        }));
    }

    #[test]
    fn verify_plan_before_commit_detects_new_conflict_and_egress_change() {
        let inventory = base_inventory();
        let request = auto_request();
        let plan = RouteCoordinator::plan(&inventory, &request);
        assert!(verify_plan_before_commit(&plan, &inventory, &request).is_ok());

        let mut conflict = inventory.clone();
        conflict.routes.push(route("utun9", "128.0.0.0", 1, None));
        let drift = verify_plan_before_commit(&plan, &conflict, &request).unwrap_err();
        assert!(matches!(
            drift.new_classification,
            TunConflictKind::Explicit(_)
        ));

        let mut egress = inventory.clone();
        egress.default_routes[0].interface = "en5".to_owned();
        let drift = verify_plan_before_commit(&plan, &egress, &request).unwrap_err();
        assert!(drift.summary.contains("物理默认出口已变化"));
    }

    fn observed_snapshot() -> meshvia_gateway::snapshot::NetworkSnapshot {
        meshvia_gateway::snapshot::NetworkSnapshot {
            generation: meshvia_gateway::snapshot::SnapshotGeneration(3),
            observed_at_ms: 3,
            platform: "test".to_owned(),
            interfaces: vec![
                meshvia_gateway::snapshot::InterfaceInfo {
                    name: "en1".to_owned(),
                    kind: meshvia_gateway::snapshot::InterfaceKind::Wifi,
                    up: true,
                    running: true,
                    mtu: Some(1500),
                    addresses: vec![meshvia_gateway::snapshot::InterfaceAddress {
                        address: v4("10.9.9.108"),
                        prefix_len: 24,
                        family: IpFamily::V4,
                    }],
                },
                meshvia_gateway::snapshot::InterfaceInfo {
                    name: "utun6".to_owned(),
                    kind: meshvia_gateway::snapshot::InterfaceKind::Utun,
                    up: true,
                    running: true,
                    mtu: Some(1280),
                    addresses: vec![meshvia_gateway::snapshot::InterfaceAddress {
                        address: v4("100.122.109.61"),
                        prefix_len: 32,
                        family: IpFamily::V4,
                    }],
                },
                meshvia_gateway::snapshot::InterfaceInfo {
                    name: "utun7".to_owned(),
                    kind: meshvia_gateway::snapshot::InterfaceKind::Utun,
                    up: true,
                    running: true,
                    mtu: Some(1400),
                    addresses: vec![meshvia_gateway::snapshot::InterfaceAddress {
                        address: v4("198.18.0.1"),
                        prefix_len: 32,
                        family: IpFamily::V4,
                    }],
                },
            ],
            routes: vec![
                meshvia_gateway::snapshot::RouteEntry {
                    destination: meshvia_gateway::snapshot::RouteDestination::Prefix {
                        address: v4("10.9.9.0"),
                        prefix_len: 24,
                    },
                    gateway: None,
                    interface: "en1".to_owned(),
                    flags: vec!["U".to_owned()],
                    family: IpFamily::V4,
                },
                meshvia_gateway::snapshot::RouteEntry {
                    destination: meshvia_gateway::snapshot::RouteDestination::Host {
                        address: v4("100.100.100.100"),
                    },
                    gateway: None,
                    interface: "utun6".to_owned(),
                    flags: vec!["U".to_owned()],
                    family: IpFamily::V4,
                },
                meshvia_gateway::snapshot::RouteEntry {
                    destination: meshvia_gateway::snapshot::RouteDestination::Host {
                        address: v4("198.18.0.1"),
                    },
                    gateway: None,
                    interface: "utun7".to_owned(),
                    flags: vec!["U".to_owned(), "H".to_owned()],
                    family: IpFamily::V4,
                },
            ],
            default_routes: vec![
                meshvia_gateway::snapshot::DefaultRoute {
                    family: IpFamily::V4,
                    gateway: Some("10.9.9.1".to_owned()),
                    interface: "en1".to_owned(),
                    flags: vec!["U".to_owned(), "G".to_owned()],
                },
                meshvia_gateway::snapshot::DefaultRoute {
                    family: IpFamily::V4,
                    gateway: None,
                    interface: "utun6".to_owned(),
                    flags: vec!["U".to_owned(), "I".to_owned()],
                },
                meshvia_gateway::snapshot::DefaultRoute {
                    family: IpFamily::V6,
                    gateway: Some("fe80::%utun0".to_owned()),
                    interface: "utun0".to_owned(),
                    flags: vec!["U".to_owned(), "G".to_owned(), "I".to_owned()],
                },
            ],
            dns_resolvers: vec![
                meshvia_gateway::snapshot::DnsResolver {
                    id: "1".to_owned(),
                    domains: vec!["lan".to_owned()],
                    nameservers: vec![v4("223.5.5.5")],
                    interface: None,
                    reachable: Some(true),
                },
                meshvia_gateway::snapshot::DnsResolver {
                    id: "2".to_owned(),
                    domains: Vec::new(),
                    nameservers: vec![v4("223.5.5.5")],
                    interface: Some("utun6".to_owned()),
                    reachable: Some(true),
                },
            ],
            system_proxy: SystemProxyConfig::default(),
            process_proxy: Default::default(),
            proxy_listeners: Vec::new(),
            vpn_providers: vec![
                meshvia_gateway::snapshot::VpnProvider {
                    id: "tailscale".to_owned(),
                    name: "Tailscale".to_owned(),
                    installed: true,
                    running: true,
                    pids: vec![1],
                    ownership: meshvia_gateway::snapshot::ProviderOwnership::Unknown,
                    notes: Vec::new(),
                },
                meshvia_gateway::snapshot::VpnProvider {
                    id: "efanapp".to_owned(),
                    name: "efanapp".to_owned(),
                    installed: true,
                    running: true,
                    pids: vec![2],
                    ownership: meshvia_gateway::snapshot::ProviderOwnership::Unknown,
                    notes: Vec::new(),
                },
            ],
            mesh: None,
            limitations: Vec::new(),
        }
    }

    #[test]
    fn inventory_build_then_plan_for_observed_real_world_shape() {
        let snapshot = observed_snapshot();
        let inventory = build_inventory(&snapshot, &OwnResources::default());
        let plan = RouteCoordinator::plan(&inventory, &auto_request());
        assert!(!plan.is_blocked(), "{:?}", plan.findings);
        assert!(plan.preserved.iter().any(|item| {
            item.destination == "100.100.100.100/32"
                && item.scenario == ConflictScenario::MeshRoutesPreserved
        }));
        assert!(plan.preserved.iter().any(|item| {
            item.destination == "10.9.9.0/24"
                && item.scenario == ConflictScenario::LanPrivatePreserved
        }));
    }

    #[test]
    fn bypass_endpoints_respect_capture_and_preserved_specific_routes() {
        let mut inventory = base_inventory();
        inventory.routes.push(route("en1", "10.9.9.0", 24, None));
        inventory
            .routes
            .push(route("utun6", "100.100.100.100", 32, None));
        let request = RoutePlanRequest {
            excluded_ips: vec![
                v4("223.5.5.5"),
                v4("10.9.9.53"),
                v4("100.100.100.100"),
                "2001:4860:4860::8888".parse().unwrap(),
            ],
            ..auto_request()
        };
        let plan = RouteCoordinator::plan(&inventory, &request);
        assert!(!plan.is_blocked(), "{:?}", plan.findings);
        // Public resolver covered by /1 capture needs a host bypass.
        assert!(plan.bypass.iter().any(|item| {
            item.address == "223.5.5.5" && item.interface == "en1" && item.gateway == "10.9.9.1"
        }));
        // LAN and Tailscale-specific routes already keep these off the TUN.
        assert!(!plan.bypass.iter().any(|item| item.address == "10.9.9.53"));
        assert!(!plan
            .bypass
            .iter()
            .any(|item| item.address == "100.100.100.100"));
        // IPv6 is not captured (no physical IPv6 default) -> no bypass needed
        // and it must not block the IPv4 session.
        assert!(!plan
            .bypass
            .iter()
            .any(|item| item.address == "2001:4860:4860::8888"));

        let selective = RoutePlanRequest {
            strategy: CoexistenceStrategy::Selective,
            selective_capture: vec!["203.0.113.0/24".to_owned()],
            excluded_ips: vec![v4("223.5.5.5"), v4("203.0.113.10")],
            ..RoutePlanRequest::default()
        };
        let plan = RouteCoordinator::plan(&inventory, &selective);
        assert!(!plan.is_blocked(), "{:?}", plan.findings);
        assert!(!plan.bypass.iter().any(|item| item.address == "223.5.5.5"));
        assert!(plan
            .bypass
            .iter()
            .any(|item| item.address == "203.0.113.10"));
    }

    #[test]
    fn active_own_bypass_routes_do_not_change_reconcile_signature() {
        let inventory = base_inventory();
        let request = RoutePlanRequest {
            excluded_ips: vec![v4("223.5.5.5"), v4("119.29.29.29")],
            ..auto_request()
        };
        let before = RouteCoordinator::plan(&inventory, &request);
        assert_eq!(before.bypass.len(), 2);

        let mut active = inventory.clone();
        active.interfaces.push(InventoryInterface {
            name: "utun9".to_owned(),
            role: InterfaceRole::TunnelLike,
            up: true,
            running: true,
            mtu: Some(1400),
            addresses: vec!["172.19.0.1/30".to_owned()],
            owner: ResourceOwner::MuxLayer,
            ownership_confidence: OwnershipConfidence::Confirmed,
            provider_hint: None,
            has_traffic_address: true,
        });
        active.own.active_ifname = Some("utun9".to_owned());
        active.dns_resolvers.push(InventoryDnsResolver {
            id: "own-resolver".to_owned(),
            domains: Vec::new(),
            nameservers: vec!["172.19.0.2".to_owned()],
            interface: Some("utun9".to_owned()),
            reachable: None,
            role: DnsResolverRole::Own,
            owner: ResourceOwner::MuxLayer,
            ownership_confidence: OwnershipConfidence::Confirmed,
        });
        for (dest, prefix, gw) in [
            ("0.0.0.0", 1, None),
            ("128.0.0.0", 1, None),
            ("223.5.5.5", 32, Some("10.9.9.1")),
            ("119.29.29.29", 32, Some("10.9.9.1")),
        ] {
            let mut entry = route(
                if dest.ends_with(".0.0") && prefix == 1 {
                    "utun9"
                } else {
                    "en1"
                },
                dest,
                prefix,
                gw,
            );
            entry.owner = ResourceOwner::MuxLayer;
            entry.ownership_confidence = OwnershipConfidence::Confirmed;
            active.routes.push(entry);
        }
        active.own.owned_routes = vec![
            "0.0.0.0/1".to_owned(),
            "128.0.0.0/1".to_owned(),
            "223.5.5.5/32".to_owned(),
            "119.29.29.29/32".to_owned(),
        ];

        let after = RouteCoordinator::plan(&active, &request);
        assert!(!after.is_blocked(), "{:?}", after.findings);
        assert_eq!(after.bypass, before.bypass);
        assert_eq!(
            crate::coexistence::reconcile_change(
                &crate::coexistence::plan_signature(&before),
                &crate::coexistence::plan_signature(&after),
            ),
            None
        );
    }
}
