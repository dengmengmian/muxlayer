//! Network Center service: the single coordinator between the native profile
//! store, the gateway runtime, the system proxy transaction, the DNS runtime,
//! subscriptions and system observation.

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::Duration;

use async_trait::async_trait;
use meshvia_desktop::{
    ModuleEntryView, ModulePreviewView, ModuleScriptPreviewView, ModuleSetView,
    ModuleUnsupportedView, SystemProxyManager, SystemProxyRestoreOutcome, SystemProxyStatus,
};
use meshvia_gateway::connections::{ConnectionSnapshot, ConnectionStatus};
use meshvia_gateway::dns_ingress::{
    AmbiguousDomainPolicy, DnsDecisionView, DnsIngressStatsView, GatewayDnsConfig,
};
use meshvia_gateway::https_debug::{DebugCa, HttpRequestView, HttpsDebugSettings, HttpsDebugView};
use meshvia_gateway::inbound::{DnsRecordResult, HostResolver};
use meshvia_gateway::mode::{
    EnvironmentOwnership, ModeError, ModeState, NetworkMode, NetworkModeOwnership, TunConflictKind,
};
#[cfg(test)]
use meshvia_gateway::proxy::ProxyTarget;
use meshvia_gateway::runtime::{
    AppIngressRuntimeView, GatewayConfig, GatewayOptions, GatewayProbe, GatewayRuntime,
    GatewayState, GatewayStatus, SecretResolver,
};
use meshvia_gateway::sgmodule::{
    capabilities as module_capabilities, parse_module, preview as module_preview, InstalledModule,
    ModuleRegistry,
};
use meshvia_gateway::snapshot::ProxyEndpoint;
use meshvia_types::{ErrorCode, MeshError};
use muxlayer_native_tun::network_monitor::NativeNetworkMonitor;
use serde::Serialize;
use tokio::sync::Mutex as AsyncMutex;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::ai::{self, AiHooks};
use crate::clash::{import_subscription_payload, ImportOptions, ImportedBundle, PendingSecret};
use crate::coexistence::{self, CoexistenceView, ReconcileStatus};
use crate::compile::compile_profile;
use crate::config::{
    AppPolicyMode, ConfigIssue, DnsConfig, ImportReport, NativeConfig, Profile, ProxyGroup,
    ProxyNode, ProxyProtocol, QuotaPeriod, SubscriptionUsage, Target,
};
use crate::dns::{DnsLookupResult, DnsRuntime};
use crate::error::{NetworkError, NetworkResult};
use crate::network_inventory::{build_inventory, NetworkInventory, OwnJournalRoute, OwnResources};
use crate::observer::{
    DnsHint, ObservationCoverage, ObservationSnapshot, ProcessTrafficDelta, SystemObserver,
};
use crate::outline::{self, OutlineBundle};
use crate::processes::{
    list_processes, terminate_process, ProcessInventory, TerminateRequest, TerminateResult,
};
use crate::route_coordinator::{
    verify_plan_before_commit, RouteCoordinator, RoutePlan, RoutePlanRequest,
};
use crate::secret::{open_default_secret_store, SecretStore};
use crate::store::{export_config, import_config, NetworkConfigStore};
use crate::subscription::{
    fetch_subscription, managed_default_groups, plan_outline_update, plan_subscription_update,
    validate_subscription_url, SubscriptionNodeSummary, SubscriptionPreviewSummary,
    SubscriptionUpdatePlan,
};
use crate::transparent::{TransparentBridgeOptions, TRANSPARENT_IPC_VERSION};
use crate::util::{
    generate_id, node_secret_reference, now_ms, rotated_node_secret_reference, secret_fingerprint,
    subscription_secret_reference,
};

fn mode_error_to_network(error: ModeError) -> NetworkError {
    let code = match &error {
        ModeError::UnsupportedCombination { .. } | ModeError::ExternalConflict { .. } => {
            "network_mode_conflict"
        }
        ModeError::InvalidTransition { .. } => "network_mode_invalid_transition",
        ModeError::InvalidBypassPlan(_) => "network_bypass_plan_invalid",
    };
    NetworkError::with_detail(code, "当前网络模式组合不允许", error.to_string())
}

const OBSERVER_INTERVAL: Duration = Duration::from_secs(2);
const PROBE_CHECK_INTERVAL: Duration = Duration::from_secs(2);
const QUOTA_CHECK_INTERVAL: Duration = Duration::from_secs(1);
const CA_SECRET_REFERENCE: &str = "https_debug/ca";
const MAX_PENDING: usize = 8;

/// Environment variable / Keychain reference bridge for the gateway. The
/// native configuration stores plain "user:pass" or password secrets; the
/// gateway expects its JSON credential envelope for HTTP/SOCKS pairs.
struct GatewaySecretResolver {
    store: Arc<dyn SecretStore>,
    formats: StdMutex<BTreeMap<String, SecretFormat>>,
}

#[derive(Clone, Copy)]
enum SecretFormat {
    ProxyCredentials,
    Plain,
}

impl GatewaySecretResolver {
    fn new(store: Arc<dyn SecretStore>) -> Self {
        Self {
            store,
            formats: StdMutex::new(BTreeMap::new()),
        }
    }

    fn set_formats_for_profile(&self, profile: &Profile) {
        let mut formats = self
            .formats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        formats.clear();
        for node in &profile.nodes {
            if let Some(reference) = &node.secret_ref {
                let format = match node.protocol {
                    ProxyProtocol::HttpConnect
                    | ProxyProtocol::HttpsProxy
                    | ProxyProtocol::Socks5 => SecretFormat::ProxyCredentials,
                    ProxyProtocol::Shadowsocks | ProxyProtocol::Trojan | ProxyProtocol::AnyTls => {
                        SecretFormat::Plain
                    }
                };
                formats.insert(reference.clone(), format);
            }
        }
    }
}

#[async_trait]
impl SecretResolver for GatewaySecretResolver {
    fn may_prompt(&self) -> bool {
        self.store.may_prompt()
    }
    async fn resolve(&self, reference: &str) -> Result<Zeroizing<String>, MeshError> {
        let reference = reference.to_owned();
        let lookup_reference = reference.clone();
        let store = self.store.clone();
        let plain = tokio::task::spawn_blocking(move || store.get(&reference))
            .await
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::SecretStoreFailed,
                    format!("secret lookup task failed: {error}"),
                )
            })?
            .map_err(|error| {
                MeshError::with_context(ErrorCode::SecretStoreFailed, error.message.clone())
            })?;
        let format = self.lookup_format_for_reference(&lookup_reference);
        match format {
            Some(SecretFormat::ProxyCredentials) => {
                let (username, password) = plain.split_once(':').unwrap_or((plain.as_str(), ""));
                if username.is_empty() {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "proxy credentials need a username",
                    ));
                }
                let secret = meshvia_gateway::proxy::ProxyCredentials::new(username, password)
                    .map_err(|error| {
                        MeshError::with_context(
                            ErrorCode::InvalidConfiguration,
                            error
                                .context
                                .unwrap_or_else(|| "invalid proxy credentials".to_owned()),
                        )
                    })?;
                Ok(secret.to_secret())
            }
            Some(SecretFormat::Plain) | None => Ok(Zeroizing::new(plain)),
        }
    }
}

impl GatewaySecretResolver {
    fn lookup_format_for_reference(&self, reference: &str) -> Option<SecretFormat> {
        self.formats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(reference)
            .copied()
    }
}

/// DNS runtime adapter for the gateway's CIDR matching and direct egress.
struct DnsHostResolver {
    dns: Arc<DnsRuntime>,
}

fn dns_mesh_error(error: crate::error::NetworkError) -> MeshError {
    let code = match error.code.as_str() {
        "dns_timeout" => ErrorCode::PlatformTimeout,
        _ => ErrorCode::DnsResolutionFailed,
    };
    let context = match error.detail.filter(|detail| !detail.is_empty()) {
        Some(detail) => format!("{}（{detail}）", error.message),
        None => error.message,
    };
    MeshError::with_context(code, context)
}

#[async_trait]
impl HostResolver for DnsHostResolver {
    async fn resolve(&self, host: &str) -> Result<Vec<IpAddr>, MeshError> {
        let bare = host.trim().trim_start_matches('[').trim_end_matches(']');
        if let Ok(address) = bare.parse::<IpAddr>() {
            return Ok(vec![address]);
        }
        // Gateway-internal resolution (direct connectors, outbound nodes,
        // non-no-resolve CIDR rules) must never re-enter the system resolver:
        // with DNS ingress claiming port 53 and Fake-IP enabled, a system
        // lookup would be answered with a Fake-IP and dialing it would fail.
        // Resolve through the same loop-safe DnsRuntime record path instead.
        let mut addresses: Vec<IpAddr> = Vec::new();
        let mut last_error = None;
        for qtype in [1u16, 28u16] {
            match self.dns.resolve_record(bare, qtype, None, false).await {
                Ok(answer) if answer.rcode == 0 => {
                    for value in answer.addresses {
                        if let Ok(address) = value.parse::<IpAddr>() {
                            if !addresses.contains(&address) {
                                addresses.push(address);
                            }
                        }
                    }
                }
                Ok(_) => {}
                Err(error) => last_error = Some(error),
            }
        }
        if addresses.is_empty() {
            return Err(dns_mesh_error(last_error.unwrap_or_else(|| {
                crate::error::NetworkError::new(
                    "dns_no_addresses",
                    format!("{bare} 没有可用的真实解析地址"),
                )
            })));
        }
        Ok(addresses)
    }

    async fn resolve_dns(
        &self,
        host: &str,
        qtype: u16,
        upstream_hint: Option<std::net::SocketAddr>,
        prefer_tcp: bool,
    ) -> Result<DnsRecordResult, MeshError> {
        let answer = self
            .dns
            .resolve_record(host, qtype, upstream_hint, prefer_tcp)
            .await
            .map_err(dns_mesh_error)?;
        let addresses = answer
            .addresses
            .iter()
            .filter_map(|value| value.parse::<IpAddr>().ok())
            .collect();
        Ok(DnsRecordResult {
            rcode: answer.rcode,
            addresses,
            cname_chain: answer.cname_chain,
            ttl_seconds: answer.ttl_seconds,
            cached: answer.cached,
        })
    }

    async fn forward_dns(
        &self,
        query: &[u8],
        host: &str,
        upstream_hint: Option<std::net::SocketAddr>,
        prefer_tcp: bool,
    ) -> Result<Vec<u8>, MeshError> {
        self.dns
            .forward_raw(query, host, upstream_hint, prefer_tcp)
            .await
            .map_err(dns_mesh_error)
    }

    fn is_local_domain(&self, host: &str) -> bool {
        self.dns.is_local_domain(host)
    }
}

fn gateway_dns_config(profile: &Profile) -> GatewayDnsConfig {
    GatewayDnsConfig {
        ingress_enabled: true,
        fake_ip: profile.dns.fake_ip,
        fake_ip_ttl_seconds: 60,
        ipv4: profile.dns.ipv4,
        ipv6: profile.dns.ipv6,
        ambiguous_policy: AmbiguousDomainPolicy::FailClosed,
    }
}

fn mesh_error_text(error: &MeshError) -> String {
    error
        .context
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("{:?}", error.code))
}

fn issues_to_error(issues: Vec<ConfigIssue>) -> NetworkError {
    let detail = issues
        .iter()
        .map(|issue| format!("{}: {}", issue.field, issue.message))
        .collect::<Vec<_>>()
        .join("；");
    NetworkError::with_detail(
        "network_config_invalid",
        format!(
            "网络配置校验失败：{}",
            issues
                .first()
                .map(|issue| issue.message.clone())
                .unwrap_or_else(|| "存在阻断问题".to_owned())
        ),
        detail,
    )
}

#[derive(Debug, Clone, Serialize)]
pub struct ServiceShutdownReport {
    pub proxy: SystemProxyRestoreOutcome,
    pub gateway_stopped: bool,
    pub detail: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectOutcome {
    pub status: GatewayStatus,
    pub system_proxy: SystemProxyStatus,
    pub warnings: Vec<String>,
}

#[derive(Debug, Clone, serde::Deserialize, Serialize, PartialEq, Eq)]
pub struct TransparentBridgeInfo {
    pub socket_path: String,
    pub token_path: String,
    pub protocol_version: u16,
}

#[derive(Debug, Clone, Serialize)]
pub struct TunStatus {
    pub platform_supported: bool,
    pub enabled: bool,
    pub bridge_running: bool,
    pub gateway_ready: bool,
    pub socket_path: Option<String>,
    pub token_path: Option<String>,
    pub protocol_version: u16,
    pub connected_clients: u64,
    pub mode_state: ModeState,
    pub mode_detail: Option<String>,
    pub detail: Option<String>,
    pub bridge: Option<TransparentBridgeInfo>,
    /// Actual TUN data-plane counters (packets/bytes/flows) when a TUN data
    /// plane is attached; `None` when TUN is not running.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stats: Option<meshvia_gateway::tun::TunStats>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TransparentBridgeSnapshot {
    pub running: bool,
    pub socket_path: Option<String>,
    pub token_path: Option<String>,
    pub connected_clients: u64,
    pub peer_requirement_configured: bool,
    /// Live data-plane counters while a TUN session is attached to the bridge.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tun_stats: Option<meshvia_gateway::tun::TunStats>,
}

#[derive(Debug, Clone, Serialize)]
pub struct TransparentStatus {
    pub platform_supported: bool,
    pub enabled: bool,
    pub bridge_running: bool,
    pub gateway_ready: bool,
    pub socket_path: Option<String>,
    pub protocol_version: u16,
    pub peer_requirement_configured: bool,
    pub connected_clients: u64,
    pub detail: Option<String>,
    pub bridge: Option<TransparentBridgeInfo>,
}

pub(crate) struct TransparentBridgeHandle {
    pub(crate) info: TransparentBridgeInfo,
    pub(crate) connected: Arc<std::sync::atomic::AtomicU64>,
    pub(crate) peer_requirement_configured: bool,
    pub(crate) cancel: CancellationToken,
    pub(crate) task: tokio::task::JoinHandle<()>,
    pub(crate) socket_path: PathBuf,
    pub(crate) token_path: PathBuf,
    pub(crate) cleanup_dir: Option<PathBuf>,
    pub(crate) tun_plane: Arc<std::sync::Mutex<Option<Arc<meshvia_gateway::tun::TunDataPlane>>>>,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ProxyTrafficSample {
    pub at_ms: u64,
    pub down: u64,
    pub up: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct NetworkOverview {
    pub proxy_traffic: Vec<ProxyTrafficSample>,
    pub profile_id: String,
    pub profile_name: String,
    pub revision: u64,
    pub mode: String,
    pub default_target_label: String,
    pub gateway: GatewayStatus,
    pub connections: meshvia_gateway::connections::ConnectionStats,
    pub system_proxy: SystemProxyStatus,
    pub app_ingress_count: usize,
    pub app_ingress_active: u64,
    pub observed_connections: usize,
    pub observed_processes: usize,
    pub upload_bytes_per_sec: u64,
    pub download_bytes_per_sec: u64,
    pub blocking_issues: Vec<ConfigIssue>,
    pub warning_count: usize,
    pub probe_target: String,
    pub dns_cache_entries: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProxyNodeView {
    pub health: Option<meshvia_gateway::runtime::recovery::NodeHealth>,
    pub id: String,
    pub label: String,
    pub protocol: ProxyProtocol,
    pub host: String,
    pub port: u16,
    pub method: Option<String>,
    pub tls_sni: Option<String>,
    pub enabled: bool,
    pub favorite: bool,
    pub tags: Vec<String>,
    pub subscription_id: Option<String>,
    pub source: String,
    pub has_secret: bool,
    pub gateway_id: Option<String>,
    pub probe: Option<GatewayProbe>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubscriptionView {
    pub id: String,
    pub name: String,
    pub kind: crate::config::SubscriptionKind,
    pub source_label: String,
    pub enabled: bool,
    pub auto_refresh: bool,
    pub refresh_interval_hours: u32,
    pub updated_at_ms: u64,
    pub last_error: Option<String>,
    pub usage: Option<SubscriptionUsage>,
    pub node_count: usize,
    pub available_count: usize,
    pub unsupported_nodes: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProxyCenterView {
    pub recovery: Option<meshvia_gateway::runtime::recovery::RecoveryView>,
    pub profile_id: String,
    pub profile_name: String,
    pub revision: u64,
    pub mode: String,
    pub default_target: Target,
    pub default_target_label: String,
    pub nodes: Vec<ProxyNodeView>,
    pub groups: Vec<ProxyGroup>,
    pub subscriptions: Vec<SubscriptionView>,
    pub app_ingresses: Vec<AppIngressRuntimeView>,
    pub gateway: GatewayStatus,
    pub system_proxy: SystemProxyStatus,
    pub probe_target: String,
    pub probe_interval_seconds: u32,
    pub import_issues: Vec<ConfigIssue>,
    pub blocking_issues: Vec<ConfigIssue>,
    pub last_probe_at_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize)]
pub struct PolicyQuotaView {
    pub quota_bytes: Option<u64>,
    pub period: Option<QuotaPeriod>,
    pub used_bytes: u64,
    pub period_start_ms: u64,
    pub exceeded: bool,
}

/// Latest real gateway connection observed for an app policy. Used by the UI
/// to verify that the current policy actually carried a request.
#[derive(Debug, Clone, Serialize)]
pub struct AppPolicyConnectionView {
    pub id: u64,
    pub status: String,
    pub protocol: String,
    pub target_host: String,
    pub target_port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain_evidence: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dns_path: Option<String>,
    pub rule_label: Option<String>,
    pub outbound_label: Option<String>,
    pub outbound_kind: Option<String>,
    pub app_name: Option<String>,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub started_at_ms: u64,
    pub ended_at_ms: Option<u64>,
    pub duration_ms: u64,
    pub failure_category: Option<String>,
    pub failure_message: Option<String>,
    pub disconnectable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppPolicyView {
    pub id: String,
    pub identity_key: String,
    pub label: String,
    pub mode: AppPolicyMode,
    pub target_label: Option<String>,
    pub enabled: bool,
    pub status: String,
    pub listen: Option<String>,
    pub planned_listen: Option<String>,
    pub accepted: u64,
    pub active_connections: u64,
    pub upload_limit_kbps: Option<u32>,
    pub download_limit_kbps: Option<u32>,
    pub max_connections: Option<u32>,
    pub quota: PolicyQuotaView,
    pub launch_env: Option<String>,
    pub rules: Vec<crate::config::Rule>,
    pub route_after_rules_label: Option<String>,
    pub last_connection: Option<AppPolicyConnectionView>,
    pub last_success: Option<AppPolicyConnectionView>,
    pub created_at_ms: u64,
    pub updated_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ObservedAppSummary {
    pub active_exits: BTreeSet<String>,
    pub app_key: String,
    pub label: String,
    pub active_connections: usize,
    pub connections: usize,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub pids: Vec<u32>,
    pub controllable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppsView {
    pub profile_id: String,
    pub policies: Vec<AppPolicyView>,
    pub observed_apps: Vec<ObservedAppSummary>,
    pub coverage: ObservationCoverage,
}

/// Only a live mixed TCP flow can own a socket at the main listener.
/// A reused source port alone cannot identify an app, a protocol, or a past flow.
fn merge_mixed_observations(
    gateway: &mut ConnectionSnapshot,
    system: &mut ObservationSnapshot,
    listen: std::net::SocketAddr,
) {
    use crate::observer::Transport;
    use std::net::SocketAddr;

    let mut live = BTreeMap::new();
    for conn in &mut gateway.connections {
        if conn.ingress != "mixed"
            || conn.network != "tcp"
            || !matches!(
                conn.status,
                ConnectionStatus::Connecting | ConnectionStatus::Active
            )
        {
            continue;
        }
        let Ok(ip) = conn.source_ip.parse::<IpAddr>() else {
            continue;
        };
        if ip.is_loopback() {
            live.entry(SocketAddr::new(ip, conn.source_port))
                .and_modify(|entry| *entry = None)
                .or_insert(Some(conn));
        }
    }
    if live.is_empty() {
        return;
    }

    let mut matches = BTreeMap::new();
    for (index, row) in system.connections.iter().enumerate() {
        if row.transport != Transport::Tcp
            || row.state != "ESTABLISHED"
            || (row.local_port != listen.port() && row.remote_port != listen.port())
        {
            continue;
        }
        let (Ok(local), Ok(remote)) = (row.local_addr.parse(), row.remote_addr.parse()) else {
            continue;
        };
        let local = SocketAddr::new(local, row.local_port);
        let remote = SocketAddr::new(remote, row.remote_port);
        let (source, client) = if remote == listen {
            (local, true)
        } else if local == listen {
            (remote, false)
        } else {
            continue;
        };
        let Some(Some(conn)) = live.get(&source) else {
            continue;
        };
        if row.observed_at_ms < conn.started_at_ms {
            continue;
        }
        // Multiple owners for the same socket are ambiguous. Keep those rows visible.
        matches
            .entry((source, client))
            .and_modify(|entry| *entry = None)
            .or_insert(Some(index));
    }

    let mut hidden = BTreeSet::new();
    for (source, conn) in live {
        let Some(conn) = conn else { continue };
        if let Some(Some(index)) = matches.get(&(source, true)) {
            let row = &system.connections[*index];
            if matches!((conn.process_pid, row.pid), (Some(a), Some(b)) if a != b)
                || matches!((&conn.app_key, &row.app_key), (Some(a), Some(b)) if a != b)
            {
                // A matching socket tuple cannot override conflicting process evidence.
                continue;
            }
            if conn.app_key.is_none() && row.app_key.is_some() {
                conn.app_key.clone_from(&row.app_key);
                if conn.app_name.is_none() {
                    conn.app_name.clone_from(&row.app_label);
                }
            }
            hidden.insert(*index);
        }
        if let Some(Some(index)) = matches.get(&(source, false)) {
            hidden.insert(*index);
        }
    }
    if !hidden.is_empty() {
        let mut index = 0;
        system.connections.retain(|_| {
            let keep = !hidden.contains(&index);
            index += 1;
            keep
        });
        system.coverage.connection_count = system.connections.len();
        system.coverage.limitations.push(format!(
            "已归并 {} 条指向网关回环端口的系统观测重复视图（同一连接由网关追踪）；未归并的系统连接仍单独展示",
            hidden.len()
        ));
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct UnifiedConnectionsView {
    pub gateway: ConnectionSnapshot,
    pub system: ObservationSnapshot,
    pub sampled_at_ms: u64,
    pub limitations: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ProcessPageView {
    pub inventory: ProcessInventory,
    pub traffic: Vec<ProcessTrafficDelta>,
    pub connection_counts: BTreeMap<u32, usize>,
    pub app_keys: BTreeMap<u32, String>,
    pub app_labels: BTreeMap<u32, String>,
    pub sampled_at_ms: u64,
    pub limitations: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ImportPreviewView {
    pub preview_id: Option<String>,
    pub can_confirm: bool,
    pub secret_count: usize,
    pub profile: Profile,
    pub report: ImportReport,
    pub blocking_issues: Vec<ConfigIssue>,
    /// Format recognised from the input (`clash_yaml`, `uri_list`, `base64_uri_list`).
    pub detected_format: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubscriptionPlanView {
    pub plan_id: String,
    pub can_confirm: bool,
    pub summary: SubscriptionPreviewSummary,
    pub blocking_issues: Vec<ConfigIssue>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ExportView {
    pub json: String,
    pub secret_note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct DnsStateView {
    pub config: DnsConfig,
    pub cache_entries: usize,
    pub cache_hits: u64,
    pub cache_misses: u64,
    pub queries: u64,
    pub ingress: DnsIngressStatsView,
    pub recent: Vec<DnsDecisionView>,
}

struct ObserverState {
    observer: SystemObserver,
    latest: ObservationSnapshot,
    last_sampled_ms: u64,
}

struct PendingImport {
    base: Option<(String, u64)>,
    bundle: ImportedBundle,
    created_at_ms: u64,
}

struct PendingSubscription {
    plan: SubscriptionUpdatePlan,
    url_ref: String,
    raw_url: String,
    /// True only for a brand-new source record; on a failed commit the URL
    /// secret is deleted only in that case so a refresh never destroys the
    /// previous working credential.
    new_subscription: bool,
    created_at_ms: u64,
}

#[derive(Debug, Clone)]
struct QuotaRuntimeState {
    quota: u64,
    period: QuotaPeriod,
    period_start_ms: u64,
    used_bytes: u64,
    seen: BTreeMap<u64, u64>,
    blocked: bool,
}

struct BackgroundState {
    cancel: CancellationToken,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

#[derive(Debug, Clone)]
struct AiPendingRequest {
    model: Option<String>,
    request_id: String,
    client: String,
    route: String,
    provider_id: Option<String>,
    provider_name: Option<String>,
    provider_hosts: Vec<String>,
    started_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiConnectionLink {
    pub connection_id: u64,
    pub target_host: String,
    pub target_port: u16,
    pub outbound_id: Option<String>,
    pub outbound_label: Option<String>,
    pub outbound_kind: Option<String>,
    pub rule_id: Option<String>,
    pub rule_label: Option<String>,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub status: String,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiCorrelation {
    pub model: Option<String>,
    pub routing_enabled: bool,
    pub request_id: String,
    pub client: String,
    pub route: String,
    pub provider_id: Option<String>,
    pub provider_name: Option<String>,
    pub provider_hosts: Vec<String>,
    pub started_at_ms: u64,
    pub ended_at_ms: u64,
    pub connections: Vec<AiConnectionLink>,
    pub gateway_controlled: bool,
    pub local_bypass: bool,
    pub evidence: String,
    pub note: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiInFlightView {
    pub request_id: String,
    pub client: String,
    pub route: String,
    pub provider_id: Option<String>,
    pub provider_name: Option<String>,
    pub provider_hosts: Vec<String>,
    pub started_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct AiCorrelationView {
    pub enabled: bool,
    pub ai_ingress_active: bool,
    pub shim_url: Option<String>,
    pub in_flight: Vec<AiInFlightView>,
    pub correlations: Vec<AiCorrelation>,
    pub limitations: Vec<String>,
}

pub struct NetworkService {
    state_dir: PathBuf,
    /// Directory holding the transparent bridge socket and token. Defaults to
    /// `state_dir/transparent`, overridable via `MUXLAYER_TRANSPARENT_IPC_DIR`
    /// so a sandboxed system extension can use an App Group container.
    transparent_ipc_dir: PathBuf,
    /// True for the production service (`open`): arms the detached
    /// system-proxy watchdog so SIGKILL/crash still restores the proxy.
    spawn_watchdog: bool,
    store: NetworkConfigStore,
    secrets: Arc<dyn SecretStore>,
    resolver: Arc<GatewaySecretResolver>,
    runtime: Arc<GatewayRuntime>,
    system_proxy: Arc<SystemProxyManager>,
    dns: Arc<DnsRuntime>,
    observer: StdMutex<ObserverState>,
    // Cumulative gateway counters, independent of UI reads and system nettop.
    traffic_totals: StdMutex<VecDeque<ProxyTrafficSample>>,
    op: AsyncMutex<()>,
    probe_lock: AsyncMutex<()>,
    pending_imports: StdMutex<BTreeMap<String, PendingImport>>,
    pending_subscriptions: StdMutex<BTreeMap<String, PendingSubscription>>,
    last_probes: StdMutex<BTreeMap<String, GatewayProbe>>,
    last_probe_at_ms: StdMutex<Option<u64>>,
    quota_meta: StdMutex<BTreeMap<String, (u64, QuotaPeriod)>>,
    quota_state: StdMutex<BTreeMap<String, QuotaRuntimeState>>,
    background: StdMutex<Option<BackgroundState>>,
    shutdown_report: StdMutex<Option<ServiceShutdownReport>>,
    startup_warnings: StdMutex<Vec<String>>,
    ai_shim_listener: StdMutex<Option<std::net::TcpListener>>,
    ai_shim_addr: StdMutex<Option<std::net::SocketAddr>>,
    ai_pending: StdMutex<BTreeMap<String, AiPendingRequest>>,
    ai_correlations: StdMutex<std::collections::VecDeque<AiCorrelation>>,
    transparent_bridge: StdMutex<Option<TransparentBridgeHandle>>,
    transparent_options: StdMutex<TransparentBridgeOptions>,
    mode_ownership: StdMutex<NetworkModeOwnership>,
    /// Active host-side data plane for the native Darwin utun backend.
    native_tun: StdMutex<Option<crate::native_tun::NativeTunSession>>,
    /// Latest coexistence assessment shared with the UI.
    reconcile_status: StdMutex<ReconcileStatus>,
    /// Baseline plan signature captured when TUN became active.
    reconcile_state: StdMutex<Option<coexistence::RoutePlanSignature>>,
    /// Plan computed in `prepare_native_tun_start` and consumed on confirm.
    pending_tun_plan: StdMutex<Option<(RoutePlan, RoutePlanRequest)>>,
    /// Prevents overlapping reconciliation passes.
    reconcile_running: std::sync::atomic::AtomicBool,
    /// Physical underlay interface we pinned gateway outbound sockets to
    /// while our native TUN is active (anti-recursion).
    native_tun_bypass_interface: StdMutex<Option<String>>,
    /// Own bypass host routes installed for the active native TUN session.
    /// The journal is root-only, so the host keeps this ownership evidence in
    /// memory to avoid misclassifying its own bypass routes as third-party
    /// preserved routes during dynamic reconciliation.
    active_tun_own_routes: StdMutex<Vec<OwnJournalRoute>>,
}

struct ReconcileGuard<'a>(&'a std::sync::atomic::AtomicBool);
impl Drop for ReconcileGuard<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// Native macOS notifications drive reconciliation immediately; this bounded
/// fallback only covers changes SystemConfiguration does not publish (sleep/wake,
/// route-only daemon changes) and never runs while no native TUN is active.
const TUN_RECONCILE_FALLBACK_INTERVAL: Duration = Duration::from_secs(15);
const TUN_RECONCILE_DEBOUNCE: Duration = Duration::from_millis(350);
const HELPER_STATUS_TIMEOUT: Duration = Duration::from_millis(400);
const CONTROL_STATE_LOCK_TIMEOUT: Duration = Duration::from_secs(2);
const CONTROL_LOCK_TIMEOUT: Duration = Duration::from_secs(5);
const TUN_HELPER_STOP_TIMEOUT: Duration = Duration::from_secs(6);

/// Spawn a detached same-user watchdog once per process. It waits for this
/// process to exit (including SIGKILL, where no in-process cleanup can run)
/// and then applies the journal-based transactional recovery: restore only if
/// the system proxy still points at our target, never overwrite a third party.
fn spawn_proxy_watchdog_process(state_dir: &std::path::Path) {
    use std::sync::atomic::AtomicBool;
    static SPAWNED: AtomicBool = AtomicBool::new(false);
    if SPAWNED.swap(true, Ordering::SeqCst) {
        return;
    }
    let Ok(exe) = std::env::current_exe() else {
        SPAWNED.store(false, Ordering::SeqCst);
        return;
    };
    let pid = std::process::id();
    let started = meshvia_desktop::process_start_identity(pid).unwrap_or(0);
    let spawned = std::process::Command::new(exe)
        .arg("--network-proxy-watchdog")
        .arg(pid.to_string())
        .arg(state_dir)
        .arg(started.to_string())
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
    if spawned.is_err() {
        SPAWNED.store(false, Ordering::SeqCst);
    }
}

/// Entry used by the desktop binary before Tauri starts. Returns true when
/// the process was a proxy watchdog and should exit.
pub fn run_proxy_watchdog_if_requested() -> bool {
    let args: Vec<String> = std::env::args().collect();
    if args.get(1).map(String::as_str) != Some("--network-proxy-watchdog") {
        return false;
    }
    let parent = args.get(2).and_then(|value| value.parse::<u32>().ok());
    let state_dir = args.get(3).map(PathBuf::from);
    let parent_started = args
        .get(4)
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    let (Some(parent), Some(state_dir)) = (parent, state_dir) else {
        return true;
    };
    while meshvia_desktop::same_process_alive(parent, parent_started) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let manager = SystemProxyManager::new(&state_dir);
    let recovered = manager.recover();
    let note = manager
        .recovery_note()
        .unwrap_or_else(|| "no journal".to_owned());
    let line = format!("{} watchdog_recovered={} {}\n", now_ms(), recovered, note);
    use std::io::Write;
    if let Ok(mut file) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(state_dir.join("system-proxy-watchdog.log"))
    {
        let _ = file.write_all(line.as_bytes());
    }
    true
}

fn app_policy_connection_view(
    conn: &meshvia_gateway::connections::ConnectionView,
) -> AppPolicyConnectionView {
    AppPolicyConnectionView {
        id: conn.id,
        status: conn.status.as_str().to_owned(),
        protocol: conn.protocol.as_str().to_owned(),
        target_host: conn.target_host.clone(),
        target_port: conn.target_port,
        domain: conn.domain.clone(),
        domain_evidence: conn.domain_evidence.clone(),
        dns_path: conn.dns_path.clone(),
        rule_label: conn.rule_label.clone(),
        outbound_label: conn.outbound_label.clone(),
        outbound_kind: conn.outbound_kind.clone(),
        app_name: conn.app_name.clone(),
        upload_bytes: conn.upload_bytes,
        download_bytes: conn.download_bytes,
        started_at_ms: conn.started_at_ms,
        ended_at_ms: conn.ended_at_ms,
        duration_ms: conn.duration_ms,
        failure_category: conn
            .failure
            .as_ref()
            .map(|failure| failure.category.as_str().to_owned()),
        failure_message: conn
            .failure
            .as_ref()
            .and_then(|failure| failure.message.clone()),
        disconnectable: conn.disconnectable,
    }
}

/// Maps the multi-network route plan onto the existing mode ownership state
/// machine. Auto coexistence allows preserved third-party specific routes and
/// DNS; only a blocking classification becomes a conflict for mode start.
fn ownership_from_plan(plan: &RoutePlan) -> EnvironmentOwnership {
    let blocking = plan.is_blocked();
    let external_default_route_owner = match &plan.classification {
        TunConflictKind::Explicit(detail) => detail
            .strip_prefix("third_party_global_default:")
            .map(str::to_owned),
        _ => None,
    };
    EnvironmentOwnership {
        third_party_vpn: false,
        external_default_route_owner,
        conflicting_routes: blocking,
        conflict: plan.classification.clone(),
    }
}

impl NetworkService {
    /// Open the production service using the default secret store and the
    /// real macOS system proxy manager.
    pub fn open(state_dir: impl Into<PathBuf>) -> NetworkResult<Arc<Self>> {
        let state_dir = state_dir.into();
        let fresh = !state_dir.try_exists()?;
        let secrets = open_default_secret_store(&state_dir)?;
        let system_proxy = SystemProxyManager::new(&state_dir);
        Self::open_with_mode(
            state_dir,
            secrets,
            system_proxy,
            true,
            fresh,
            meshvia_gateway::process_lookup::default_process_lookup(),
        )
    }

    /// Open with injected dependencies (used by tests and platform ports).
    pub fn open_with(
        state_dir: impl Into<PathBuf>,
        secrets: Arc<dyn SecretStore>,
        system_proxy: Arc<SystemProxyManager>,
    ) -> NetworkResult<Arc<Self>> {
        let state_dir = state_dir.into();
        let fresh = !state_dir.try_exists()?;
        Self::open_with_mode(
            state_dir,
            secrets,
            system_proxy,
            false,
            fresh,
            meshvia_gateway::process_lookup::default_process_lookup(),
        )
    }

    pub fn open_with_process_lookup(
        state_dir: impl Into<PathBuf>,
        secrets: Arc<dyn SecretStore>,
        system_proxy: Arc<SystemProxyManager>,
        lookup: Arc<dyn meshvia_gateway::connections::ProcessLookup>,
    ) -> NetworkResult<Arc<Self>> {
        let state_dir = state_dir.into();
        let fresh = !state_dir.try_exists()?;
        Self::open_with_mode(state_dir, secrets, system_proxy, false, fresh, lookup)
    }

    fn open_with_mode(
        state_dir: impl Into<PathBuf>,
        secrets: Arc<dyn SecretStore>,
        system_proxy: Arc<SystemProxyManager>,
        spawn_watchdog: bool,
        fresh: bool,
        lookup: Arc<dyn meshvia_gateway::connections::ProcessLookup>,
    ) -> NetworkResult<Arc<Self>> {
        let state_dir = state_dir.into();
        std::fs::create_dir_all(&state_dir)?;
        let transparent_ipc_dir = std::env::var("MUXLAYER_TRANSPARENT_IPC_DIR")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
            .filter(|path| path.is_absolute())
            .unwrap_or_else(|| state_dir.join("transparent"));
        let store = NetworkConfigStore::open(&state_dir)?;
        // Load once to report corrupt files at startup instead of later.
        let mut config = store.load()?;
        if fresh && !store.exists() {
            if let Some(profile) = config.active_mut() {
                profile.inbound.auto_connect = true;
                profile.inbound.transparent_enabled = true;
            }
            store.save(&config)?;
        }
        let dns_config = config
            .active()
            .map(|profile| profile.dns.clone())
            .unwrap_or_default();
        let dns = DnsRuntime::new(dns_config);
        let resolver = Arc::new(GatewaySecretResolver::new(secrets.clone()));
        let bundles = crate::apps::BundleIdCache::new();
        let runtime = GatewayRuntime::new_with_identity(
            resolver.clone(),
            GatewayOptions {
                allow_port_fallback: true,
                probe_timeout: Duration::from_secs(5),
                ..GatewayOptions::default()
            },
            lookup,
            Arc::new(move |path| bundles.bundle_id_for_executable(path)),
        );
        runtime.set_host_resolver(Arc::new(DnsHostResolver { dns: dns.clone() }));
        runtime.set_dns_state_path(Some(state_dir.join("dns-fake-ip-state.json")));
        if let Some(profile) = config.active() {
            runtime.set_dns_config(gateway_dns_config(profile));
        }
        let observer = SystemObserver::new();
        let initial_snapshot = ObservationSnapshot {
            connections: Vec::new(),
            traffic: Vec::new(),
            coverage: ObservationCoverage {
                source: "pending".to_owned(),
                process_count: 0,
                connection_count: 0,
                active_processes_with_traffic: 0,
                limitations: vec!["尚未采样系统观测".to_owned()],
            },
            sampled_at_ms: 0,
        };
        // Recover a system proxy journal left by a previous abnormal exit.
        system_proxy.recover();
        let ai_shim_listener =
            std::net::TcpListener::bind("127.0.0.1:0")
                .ok()
                .and_then(|listener| {
                    listener.set_nonblocking(true).ok()?;
                    Some(listener)
                });
        let ai_shim_addr = ai_shim_listener
            .as_ref()
            .and_then(|listener| listener.local_addr().ok());
        let service = Arc::new(Self {
            state_dir,
            transparent_ipc_dir,
            spawn_watchdog,
            store,
            secrets,
            resolver,
            runtime,
            system_proxy,
            dns,
            traffic_totals: StdMutex::new(VecDeque::with_capacity(61)),
            observer: StdMutex::new(ObserverState {
                observer,
                latest: initial_snapshot,
                last_sampled_ms: 0,
            }),
            op: AsyncMutex::new(()),
            probe_lock: AsyncMutex::new(()),
            pending_imports: StdMutex::new(BTreeMap::new()),
            pending_subscriptions: StdMutex::new(BTreeMap::new()),
            last_probes: StdMutex::new(BTreeMap::new()),
            last_probe_at_ms: StdMutex::new(None),
            quota_meta: StdMutex::new(BTreeMap::new()),
            quota_state: StdMutex::new(BTreeMap::new()),
            background: StdMutex::new(None),
            shutdown_report: StdMutex::new(None),
            startup_warnings: StdMutex::new(Vec::new()),
            ai_shim_listener: StdMutex::new(ai_shim_listener),
            ai_shim_addr: StdMutex::new(ai_shim_addr),
            ai_pending: StdMutex::new(BTreeMap::new()),
            ai_correlations: StdMutex::new(std::collections::VecDeque::new()),
            transparent_bridge: StdMutex::new(None),
            transparent_options: StdMutex::new(TransparentBridgeOptions::production_default()),
            mode_ownership: StdMutex::new(NetworkModeOwnership::new()),
            native_tun: StdMutex::new(None),
            reconcile_status: StdMutex::new(ReconcileStatus::default()),
            reconcile_state: StdMutex::new(None),
            pending_tun_plan: StdMutex::new(None),
            reconcile_running: std::sync::atomic::AtomicBool::new(false),
            native_tun_bypass_interface: StdMutex::new(None),
            active_tun_own_routes: StdMutex::new(Vec::new()),
        });
        {
            let hooks: Arc<dyn AiHooks> = service.clone();
            ai::install_hooks(Arc::downgrade(&hooks));
        }
        if let Some(addr) = ai_shim_addr {
            ai::set_proxy_shim_url(Some(format!("http://{addr}")));
        }
        // Secrets loaded from the keychain need their envelope format before
        // any probe/connect happens after a restart (otherwise HTTP/SOCKS
        // credentials are misread as plain passwords).
        if let Some(active) = config.active() {
            service.resolver.set_formats_for_profile(active);
        }
        if let Some(note) = service.system_proxy.recovery_note() {
            service
                .startup_warnings
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push(note);
        }
        // Restore a persisted debugging CA from the secret store (never from
        // the profile JSON).
        let ca_secret = {
            let secrets = service.secrets.clone();
            secrets.get(CA_SECRET_REFERENCE).ok()
        };
        if let Some(secret) = ca_secret {
            let parsed: Option<(String, String)> =
                serde_json::from_str::<serde_json::Value>(&secret)
                    .ok()
                    .and_then(|value| {
                        Some((
                            value.get("cert_pem")?.as_str()?.to_owned(),
                            value.get("key_pem")?.as_str()?.to_owned(),
                        ))
                    });
            match parsed {
                Some((cert_pem, key_pem)) => match DebugCa::load(&cert_pem, &key_pem) {
                    Ok(ca) => service.runtime.https_debug().install_ca(Arc::new(ca)),
                    Err(_) => service
                        .startup_warnings
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push("调试 CA 凭据无法加载，已忽略（未信任任何 CA）".to_owned()),
                },
                None => service
                    .startup_warnings
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .push("调试 CA 凭据损坏，已忽略".to_owned()),
            }
        }
        // Apply persisted MITM settings (disabled by default) to the runtime.
        if let Some(profile) = config.active() {
            let _ = service.sync_https_debug(profile);
            service.sync_quota_meta(profile);
        }
        service.restore_modules_sync();
        let _ = &service.state_dir;
        Ok(service)
    }

    pub fn startup_warnings(&self) -> Vec<String> {
        self.startup_warnings
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
    }

    pub fn runtime(&self) -> Arc<GatewayRuntime> {
        self.runtime.clone()
    }

    pub fn dns(&self) -> Arc<DnsRuntime> {
        self.dns.clone()
    }

    // ── background loops ─────────────────────────────────────────

    pub async fn start_background(self: &Arc<Self>) {
        {
            let mut background = self
                .background
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if background.is_some() {
                return;
            }
            let cancel = CancellationToken::new();
            let mut tasks = Vec::new();

            // Local AI upstream shim: forwards to the dedicated AI ingress
            // when AI network routing is active, otherwise directly (loopback
            // only; local providers still bypass the proxy via NO_PROXY).
            if let Some(listener) = self
                .ai_shim_listener
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take()
            {
                match tokio::net::TcpListener::from_std(listener) {
                    Ok(listener) => {
                        let weak: Weak<Self> = Arc::downgrade(self);
                        let token = cancel.clone();
                        tasks.push(tokio::spawn(async move {
                            run_ai_shim(listener, weak, token).await;
                        }));
                    }
                    Err(error) => {
                        self.startup_warnings
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .push(format!("AI 上游转发通道初始化失败：{error}"));
                    }
                }
            }

            // System observation runs independently of proxy state.
            {
                let weak: Weak<Self> = Arc::downgrade(self);
                let token = cancel.clone();
                tasks.push(tokio::spawn(async move {
                    let mut interval = tokio::time::interval(OBSERVER_INTERVAL);
                    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    loop {
                        tokio::select! {
                            _ = token.cancelled() => break,
                            _ = interval.tick() => {}
                        }
                        let Some(service) = weak.upgrade() else { break };
                        let _ = tokio::task::spawn_blocking(move || {
                            service.sample_observation_blocking()
                        })
                        .await;
                    }
                }));
            }
            // Periodic outbound health probing while the gateway runs.
            {
                let weak: Weak<Self> = Arc::downgrade(self);
                let token = cancel.clone();
                tasks.push(tokio::spawn(async move {
                    let mut interval = tokio::time::interval(PROBE_CHECK_INTERVAL);
                    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    loop {
                        tokio::select! {
                            _ = token.cancelled() => break,
                            _ = interval.tick() => {}
                        }
                        let Some(service) = weak.upgrade() else { break };
                        if service.runtime.status().await.state != GatewayState::Running {
                            continue;
                        }
                        if let Some(health) = service.runtime.recovery() {
                            match service.get_active_profile() {
                                Ok(profile) => {
                                    crate::diagnosis::monitor(health, profile.runtime.probe_target)
                                        .await
                                }
                                Err(error) => eprintln!(
                                    "[network] probe configuration unavailable: {}",
                                    error.code
                                ),
                            }
                        }
                    }
                }));
            }
            // Reuse the per-second quota snapshot for traffic history.
            {
                let weak: Weak<Self> = Arc::downgrade(self);
                let token = cancel.clone();
                tasks.push(tokio::spawn(async move {
                    let mut interval = tokio::time::interval(QUOTA_CHECK_INTERVAL);
                    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    loop {
                        tokio::select! {
                            _ = token.cancelled() => break,
                            _ = interval.tick() => {}
                        }
                        let Some(service) = weak.upgrade() else { break };
                        let _ = service.enforce_quotas().await;
                    }
                }));
            }
            // Subscription auto refresh.
            {
                let weak: Weak<Self> = Arc::downgrade(self);
                let token = cancel.clone();
                tasks.push(tokio::spawn(async move {
                    let mut interval = tokio::time::interval(Duration::from_secs(60));
                    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    loop {
                        tokio::select! {
                            _ = token.cancelled() => break,
                            _ = interval.tick() => {}
                        }
                        let Some(service) = weak.upgrade() else { break };
                        service.auto_refresh_subscriptions().await;
                    }
                }));
            }
            // Native TUN dynamic reconciliation: SystemConfiguration change
            // notifications trigger immediately (debounced), with a bounded
            // fallback tick. Work only runs while our own TUN is active; the
            // task is cancellable, serialized and never fights routes.
            {
                let weak: Weak<Self> = Arc::downgrade(self);
                let token = cancel.clone();
                let (event_tx, mut event_rx) = tokio::sync::mpsc::channel::<()>(16);
                let monitor = NativeNetworkMonitor::start(move || {
                    let _ = event_tx.try_send(());
                });
                tasks.push(tokio::spawn(async move {
                    let _monitor = monitor;
                    let mut interval = tokio::time::interval(TUN_RECONCILE_FALLBACK_INTERVAL);
                    interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
                    loop {
                        let from_event = tokio::select! {
                            _ = token.cancelled() => break,
                            _ = interval.tick() => false,
                            event = event_rx.recv() => {
                                if event.is_none() {
                                    if token.is_cancelled() { break; }
                                    // Monitor stopped unexpectedly: keep the
                                    // bounded fallback rather than busy-looping.
                                    tokio::time::sleep(TUN_RECONCILE_FALLBACK_INTERVAL).await;
                                    continue;
                                }
                                true
                            }
                        };
                        if from_event {
                            // Coalesce bursts (Wi-Fi switch or VPN start emits
                            // many interface, DNS and global notifications) and
                            // cancel promptly on shutdown.
                            tokio::select! {
                                _ = token.cancelled() => break,
                                _ = tokio::time::sleep(TUN_RECONCILE_DEBOUNCE) => {}
                            }
                            while event_rx.try_recv().is_ok() {}
                        }
                        let Some(service) = weak.upgrade() else { break };
                        if from_event {
                            service.handle_system_network_event().await;
                        } else {
                            service.reconcile_network_modes().await;
                        }
                    }
                }));
            }
            *background = Some(BackgroundState { cancel, tasks });
        }
        // The local listener never grants permission to restore system settings.
        if let Ok(profile) = self.get_active_profile() {
            if profile.inbound.auto_connect || profile.inbound.local_on_launch {
                let status = self.runtime.status().await;
                if status.state != GatewayState::Running {
                    let result = if profile.inbound.auto_connect {
                        self.set_connected_inner(true, false, false).await
                    } else {
                        self.connect_local_only().await
                    };
                    if let Err(error) = result {
                        self.startup_warnings
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner())
                            .push(format!("自动连接失败：{}", error.message));
                    }
                }
            }
        }
    }

    pub fn stop_background(&self) {
        let background = self
            .background
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(state) = background {
            state.cancel.cancel();
            for task in state.tasks {
                task.abort();
            }
        }
    }

    async fn shutdown_cleanup_inner(&self) -> ServiceShutdownReport {
        if let Some(report) = self
            .shutdown_report
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone()
        {
            return report;
        }
        self.stop_background();
        ai::set_proxy_shim_url(None);
        let manager = self.system_proxy.clone();
        let proxy = match tokio::time::timeout(
            Duration::from_secs(6),
            tokio::task::spawn_blocking(move || manager.shutdown()),
        )
        .await
        {
            Ok(Ok(outcome)) => outcome,
            Ok(Err(error)) => SystemProxyRestoreOutcome {
                attempted: true,
                restored: false,
                pending_restore: true,
                detail: format!("恢复系统代理任务失败：{error}"),
                error: Some(MeshError::with_context(
                    ErrorCode::SystemProxyRestoreFailed,
                    format!("recovery task failed: {error}"),
                )),
            },
            Err(_) => SystemProxyRestoreOutcome {
                attempted: true,
                restored: false,
                pending_restore: true,
                detail: "恢复系统代理超时；已保留恢复记录".to_owned(),
                error: None,
            },
        };
        let native_session = self
            .native_tun
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(session) = native_session {
            let stopped = tokio::time::timeout(Duration::from_secs(5), session.stop()).await;
            if stopped.is_err() {
                eprintln!("[network] native TUN data plane did not stop before shutdown timeout");
            }
            let client = crate::native_tun::helper_client_from_env();
            if let Err(error) =
                crate::native_tun::wait_helper_stopped(&client, Duration::from_secs(6)).await
            {
                eprintln!(
                    "[network] native TUN helper cleanup not confirmed: {}",
                    error.message
                );
            }
        }
        self.stop_transparent_bridge_inner().await;
        let gateway_stopped = matches!(
            tokio::time::timeout(Duration::from_secs(6), self.runtime.stop()).await,
            Ok(Ok(_))
        );
        let report = ServiceShutdownReport {
            proxy,
            gateway_stopped,
            detail: if gateway_stopped {
                "网络服务已停止".to_owned()
            } else {
                "本地监听未能在超时时间内停止".to_owned()
            },
        };
        *self
            .shutdown_report
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(report.clone());
        report
    }

    pub async fn shutdown_cleanup(&self) -> ServiceShutdownReport {
        let _op = self.op.lock().await;
        self.shutdown_cleanup_inner().await
    }

    /// Blocking shutdown for the synchronous Tauri `RunEvent::Exit` callback.
    pub fn shutdown_cleanup_blocking(self: &Arc<Self>) -> ServiceShutdownReport {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        match runtime {
            Ok(runtime) => runtime.block_on(async {
                let _op = self.op.lock().await;
                self.shutdown_cleanup_inner().await
            }),
            Err(error) => ServiceShutdownReport {
                proxy: SystemProxyRestoreOutcome {
                    attempted: false,
                    restored: false,
                    pending_restore: true,
                    detail: format!("无法启动退出清理运行时：{error}"),
                    error: None,
                },
                gateway_stopped: false,
                detail: "退出清理未能执行".to_owned(),
            },
        }
    }

    // ── config helpers ──────────────────────────────────────────

    fn current_target(&self, status: &GatewayStatus) -> Option<ProxyEndpoint> {
        status.listen.map(|listen| ProxyEndpoint {
            host: listen.ip().to_string(),
            port: listen.port(),
        })
    }

    fn https_settings(profile: &Profile) -> HttpsDebugSettings {
        let excluded: BTreeSet<&str> = profile
            .capture
            .excluded_hosts
            .iter()
            .map(|host| host.trim())
            .collect();
        // Excluded hosts never make it into the authorised list.
        let authorized_hosts: Vec<String> = profile
            .capture
            .authorized_hosts
            .iter()
            .map(|host| host.trim().to_owned())
            .filter(|host| !excluded.contains(host.as_str()))
            .collect();
        HttpsDebugSettings {
            enabled: profile.capture.mitm_enabled && !authorized_hosts.is_empty(),
            authorized_hosts,
            max_body_bytes: profile.capture.max_body_bytes as usize,
            max_records: profile.capture.max_records as usize,
        }
    }

    fn sync_https_debug(&self, profile: &Profile) -> NetworkResult<()> {
        self.runtime
            .https_debug()
            .set_settings(Self::https_settings(profile))
            .map_err(NetworkError::from)
    }

    fn sync_quota_meta(&self, profile: &Profile) {
        let mut meta = self
            .quota_meta
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        meta.clear();
        let mut state = self
            .quota_state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for policy in profile.app_policies.iter().filter(|policy| policy.enabled) {
            if let Some(quota) = policy.quota_bytes {
                let period = policy.quota_period.unwrap_or(QuotaPeriod::Daily);
                meta.insert(policy.id.clone(), (quota, period));
                let needs_reset = state
                    .get(&policy.id)
                    .map(|entry| entry.quota != quota || entry.period != period)
                    .unwrap_or(true);
                if needs_reset {
                    state.insert(
                        policy.id.clone(),
                        QuotaRuntimeState {
                            quota,
                            period,
                            period_start_ms: now_ms(),
                            used_bytes: 0,
                            seen: BTreeMap::new(),
                            blocked: false,
                        },
                    );
                }
            } else {
                state.remove(&policy.id);
            }
        }
        state.retain(|id, _| meta.contains_key(id));
    }

    fn apply_quota_overrides(&self, gateway_config: &mut GatewayConfig) {
        let blocked: BTreeSet<String> = self
            .quota_state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .filter(|(_, entry)| entry.blocked)
            .map(|(id, _)| id.clone())
            .collect();
        if blocked.is_empty() {
            return;
        }
        for ingress in gateway_config.app_ingresses.iter_mut() {
            if blocked.contains(&ingress.id) {
                ingress.policy = meshvia_gateway::runtime::AppIngressPolicy::Reject;
            }
        }
    }

    fn prepare_profile_for_save(profile: &Profile, old: Option<&Profile>) -> Profile {
        let now = now_ms();
        let mut next = profile.clone();
        match old {
            Some(old) => {
                for sub in &next.subscriptions {
                    if old
                        .subscription(&sub.id)
                        .is_some_and(|before| before.name != sub.name)
                    {
                        if let Some(group) = crate::config::automatic_group(old, Some(&sub.id)) {
                            if let Some(current) = next.groups.iter_mut().find(|g| **g == *group) {
                                current.name = sub.name.clone();
                            }
                        }
                    }
                }
                next.created_at_ms = old.created_at_ms;
                next.updated_at_ms = now;
                next.revision = old.revision.saturating_add(1);
            }
            None => {
                if next.created_at_ms == 0 {
                    next.created_at_ms = now;
                }
                next.updated_at_ms = now;
                if next.revision == 0 {
                    next.revision = 1;
                }
            }
        }
        // Stamp per-policy change times so the UI can tell whether a real
        // connection was made under the current policy or an older one.
        for policy in next.app_policies.iter_mut() {
            let previous = old.and_then(|profile| {
                profile
                    .app_policies
                    .iter()
                    .find(|existing| existing.id == policy.id)
            });
            match previous {
                Some(previous) => {
                    let created = if previous.created_at_ms == 0 {
                        now
                    } else {
                        previous.created_at_ms
                    };
                    let mut left = previous.clone();
                    let mut right = policy.clone();
                    left.created_at_ms = 0;
                    left.updated_at_ms = 0;
                    right.created_at_ms = 0;
                    right.updated_at_ms = 0;
                    let changed = left != right;
                    policy.created_at_ms = created;
                    policy.updated_at_ms = if changed || previous.updated_at_ms == 0 {
                        now
                    } else {
                        previous.updated_at_ms
                    };
                }
                None => {
                    policy.created_at_ms = now;
                    policy.updated_at_ms = now;
                }
            }
        }
        next
    }

    async fn apply_profile_to_runtime(
        &self,
        profile: &Profile,
        enable: bool,
    ) -> NetworkResult<GatewayStatus> {
        self.resolver.set_formats_for_profile(profile);
        self.dns.update_config(profile.dns.clone());
        self.runtime.set_dns_config(gateway_dns_config(profile));
        self.sync_https_debug(profile)?;
        self.sync_quota_meta(profile);
        if !enable {
            return self.runtime.stop().await.map_err(NetworkError::from);
        }
        let compiled = compile_profile(profile).map_err(issues_to_error)?;
        let mut gateway_config = compiled.config;
        gateway_config.enabled = true;
        self.apply_quota_overrides(&mut gateway_config);
        // Establish a baseline at listener start, including a manual start
        // long after the desktop's background tasks have been running.
        self.record_traffic(&self.runtime.connections());
        self.runtime
            .apply_with_recovery(gateway_config, Some(self.recovery_options(profile)))
            .await
            .map_err(NetworkError::from)
    }

    async fn rollback_runtime_to(&self, profile: &Profile) {
        self.resolver.set_formats_for_profile(profile);
        self.dns.update_config(profile.dns.clone());
        self.runtime.set_dns_config(gateway_dns_config(profile));
        let _ = self.sync_https_debug(profile);
        if let Ok(compiled) = compile_profile(profile) {
            let mut config = compiled.config;
            config.enabled = true;
            let _ = self
                .runtime
                .apply_with_recovery(config, Some(self.recovery_options(profile)))
                .await;
        }
    }

    async fn delete_secrets(&self, references: &[String]) {
        for reference in references {
            let secrets = self.secrets.clone();
            let reference = reference.clone();
            let _ = tokio::task::spawn_blocking(move || secrets.delete(&reference)).await;
        }
    }

    async fn write_pending_secrets(&self, pending: &[PendingSecret]) -> NetworkResult<()> {
        for secret in pending {
            let store = self.secrets.clone();
            let reference = secret.reference.clone();
            let value = secret.value.clone();
            let result = tokio::task::spawn_blocking(move || store.set(&reference, &value)).await;
            match result {
                Ok(Ok(())) => {}
                Ok(Err(error)) => return Err(error),
                Err(error) => {
                    return Err(NetworkError::with_detail(
                        "secret_store_failed",
                        "写入凭据任务失败",
                        error.to_string(),
                    ))
                }
            }
        }
        Ok(())
    }

    /// Commit a candidate NativeConfig transactionally: apply it to the
    /// running runtime first when connected, persist it, and roll back the
    /// runtime on either failure. Returns the persisted configuration.
    async fn commit_candidate(
        &self,
        mut candidate: NativeConfig,
        old_active: Option<&Profile>,
        removed_secret_refs: &[String],
    ) -> NetworkResult<NativeConfig> {
        crate::store::migrate_config(&mut candidate);
        let blocking: Vec<ConfigIssue> = candidate
            .validate()
            .into_iter()
            .filter(ConfigIssue::is_blocking)
            .collect();
        if !blocking.is_empty() {
            return Err(issues_to_error(blocking));
        }
        let new_active = candidate
            .active()
            .cloned()
            .ok_or_else(|| NetworkError::new("no_active_profile", "当前没有激活的网络配置"))?;
        let old_status = self.runtime.status().await;
        let was_running = old_status.state == GatewayState::Running;
        if was_running {
            // The native extension is attached to the active profile and its policy snapshot.
            let current = self.get_active_profile()?;
            let extension_owned =
                self.mode_owns(NetworkMode::TransparentProxy) || self.mode_owns(NetworkMode::Tun);
            if (extension_owned
                && current.id != new_active.id
                && (current.inbound != new_active.inbound
                    || current.app_policies != new_active.app_policies
                    || current.coexistence != new_active.coexistence
                    || current.dns != new_active.dns))
                || current.inbound.transparent_enabled != new_active.inbound.transparent_enabled
                || current.inbound.tun_enabled != new_active.inbound.tun_enabled
            {
                return Err(NetworkError::new(
                    "profile_requires_disconnect",
                    "接管方式发生变化，请先停止本地代理再切换配置",
                ));
            }
        }
        let old_target = self.current_target(&old_status);
        let old_proxy = if was_running {
            Some(self.system_proxy_status_async(&old_status).await?)
        } else {
            None
        };
        let mut retargeted = false;
        if was_running {
            let compiled = match compile_profile(&new_active) {
                Ok(compiled) => compiled,
                Err(issues) => return Err(issues_to_error(issues)),
            };
            self.sync_https_debug(&new_active)?;
            self.resolver.set_formats_for_profile(&new_active);
            self.dns.update_config(new_active.dns.clone());
            self.runtime.set_dns_config(gateway_dns_config(&new_active));
            self.sync_quota_meta(&new_active);
            let mut gateway_config = compiled.config;
            gateway_config.enabled = true;
            self.apply_quota_overrides(&mut gateway_config);
            if let Err(error) = self
                .runtime
                .apply_with_recovery(gateway_config, Some(self.recovery_options(&new_active)))
                .await
            {
                if let Some(old) = old_active {
                    self.rollback_runtime_to(old).await;
                }
                return Err(error.into());
            }
            // If the system proxy is owned and the listen address changed
            // (port edit or profile switch), point it at the new listener.
            if old_proxy.as_ref().is_some_and(|proxy| proxy.owned) {
                let new_status = self.runtime.status().await;
                let new_target = self.current_target(&new_status);
                if new_target != old_target {
                    if let Some(target) = new_target.clone() {
                        let manager = self.system_proxy.clone();
                        let target_for_task = target.clone();
                        let outcome = tokio::task::spawn_blocking(move || {
                            manager.enable(&target_for_task, true)
                        })
                        .await;
                        let failed = match outcome {
                            Ok(Ok(_)) => None,
                            Ok(Err(error)) => Some(NetworkError::from(error)),
                            Err(error) => Some(NetworkError::with_detail(
                                "system_proxy_failed",
                                "更新系统代理端口任务失败",
                                error.to_string(),
                            )),
                        };
                        if let Some(error) = failed {
                            if let Some(old) = old_active {
                                self.rollback_runtime_to(old).await;
                            }
                            if let Some(old_target) = old_target.clone() {
                                let manager = self.system_proxy.clone();
                                let _ = tokio::task::spawn_blocking(move || {
                                    manager.enable(&old_target, true)
                                })
                                .await;
                            }
                            return Err(error);
                        }
                        retargeted = true;
                        if self.spawn_watchdog {
                            spawn_proxy_watchdog_process(&self.state_dir);
                        }
                    }
                }
            }
        } else {
            Self::https_settings(&new_active)
                .validate()
                .map_err(NetworkError::from)?;
        }
        match self.store.save(&candidate) {
            Ok(saved) => {
                if !was_running {
                    self.sync_https_debug(&new_active)?;
                    self.resolver.set_formats_for_profile(&new_active);
                    self.dns.update_config(new_active.dns.clone());
                    self.runtime.set_dns_config(gateway_dns_config(&new_active));
                    self.sync_quota_meta(&new_active);
                }
                if !removed_secret_refs.is_empty() {
                    self.delete_secrets(removed_secret_refs).await;
                }
                Ok(saved)
            }
            Err(error) => {
                if was_running {
                    if let Some(old) = old_active {
                        self.rollback_runtime_to(old).await;
                    }
                }
                if retargeted {
                    if let Some(old_target) = old_target.clone() {
                        let manager = self.system_proxy.clone();
                        let _ =
                            tokio::task::spawn_blocking(move || manager.enable(&old_target, true))
                                .await;
                    }
                }
                Err(error)
            }
        }
    }

    /// Replace or add one profile in the loaded configuration. Returns the
    /// candidate config plus removed secret references for cleanup.
    fn build_candidate_with_profile(
        &self,
        incoming: Profile,
    ) -> NetworkResult<(NativeConfig, Option<Profile>, Vec<String>)> {
        let mut config = self.store.load()?;
        let old_profile = config.profile(&incoming.id).cloned();
        if let Some(old) = old_profile.as_ref() {
            if incoming.revision != 0 && incoming.revision != old.revision {
                return Err(NetworkError::with_detail(
                    "config_revision_conflict",
                    "配置已在其他页面更新，请刷新后重试",
                    format!("当前版本 {}，提交版本 {}", old.revision, incoming.revision),
                ));
            }
        }
        let mut prepared = Self::prepare_profile_for_save(&incoming, old_profile.as_ref());
        if let Some(old) = old_profile.as_ref().filter(|old| {
            prepared.nodes.len() < old.nodes.len()
                && old.groups == prepared.groups
                && old.runtime.default_target == prepared.runtime.default_target
        }) {
            crate::config::sync_node_groups(old, &mut prepared, None);
        }
        let blocking: Vec<ConfigIssue> = prepared
            .validate()
            .into_iter()
            .filter(ConfigIssue::is_blocking)
            .collect();
        if !blocking.is_empty() {
            return Err(issues_to_error(blocking));
        }
        let old_secret_refs: BTreeSet<String> = old_profile
            .as_ref()
            .map(|profile| {
                profile
                    .nodes
                    .iter()
                    .filter_map(|node| node.secret_ref.clone())
                    .chain(profile.subscriptions.iter().map(|sub| sub.url_ref.clone()))
                    .collect()
            })
            .unwrap_or_default();
        let new_secret_refs: BTreeSet<String> = prepared
            .nodes
            .iter()
            .filter_map(|node| node.secret_ref.clone())
            .chain(prepared.subscriptions.iter().map(|sub| sub.url_ref.clone()))
            .collect();
        let removed: Vec<String> = old_secret_refs
            .difference(&new_secret_refs)
            .cloned()
            .collect();
        if let Some(slot) = config.profile_mut(&prepared.id) {
            *slot = prepared;
        } else {
            config.profiles.push(prepared);
        }
        Ok((config, old_profile, removed))
    }

    // ── profile & node APIs ─────────────────────────────────────

    pub fn get_config(&self) -> NetworkResult<NativeConfig> {
        self.store.load()
    }

    pub fn get_active_profile(&self) -> NetworkResult<Profile> {
        let config = self.store.load()?;
        config
            .active()
            .cloned()
            .ok_or_else(|| NetworkError::new("no_active_profile", "当前没有激活的网络配置"))
    }

    pub async fn save_profile(&self, incoming: Profile) -> NetworkResult<NativeConfig> {
        let _op = self.lock_control_state().await?;
        self.secrets.begin_active_operation();
        let (candidate, old_profile, removed) = self.build_candidate_with_profile(incoming)?;
        self.commit_candidate(candidate, old_profile.as_ref(), &removed)
            .await
    }

    // Expand only the untouched all-node selection, never a region, fixed
    // selection, application group or hand-edited subset.
    fn append_nodes(profile: &mut Profile, nodes: Vec<ProxyNode>) {
        let previous = profile.clone();
        profile.nodes.extend(nodes);
        crate::config::sync_node_groups(&previous, profile, None);
    }

    pub async fn upsert_node(
        &self,
        mut node: ProxyNode,
        secret: Option<String>,
    ) -> NetworkResult<NativeConfig> {
        let _op = self.lock_control_state().await?;
        self.secrets.begin_active_operation();
        let config = self.store.load()?;
        let active = config
            .active()
            .cloned()
            .ok_or_else(|| NetworkError::new("no_active_profile", "当前没有激活的网络配置"))?;
        let now = now_ms();
        let is_new = node.id.trim().is_empty()
            || !active.nodes.iter().any(|existing| existing.id == node.id);
        if is_new {
            if active.nodes.len() >= crate::config::MAX_NODES {
                return Err(NetworkError::invalid("节点数量超过上限"));
            }
            node.id = generate_id("node");
            node.created_at_ms = now;
            if node.source.trim().is_empty() {
                node.source = "manual".to_owned();
            }
        } else {
            node.created_at_ms = active
                .node(&node.id)
                .map(|existing| existing.created_at_ms)
                .unwrap_or(now);
        }
        node.updated_at_ms = now;
        node.label = node.label.trim().to_owned();
        node.host = node.host.trim().to_owned();
        if let Some(sni) = &node.tls_sni {
            node.tls_sni = Some(sni.trim().to_owned()).filter(|value| !value.is_empty());
        }
        // Duplicate endpoint check against other nodes.
        for existing in active
            .nodes
            .iter()
            .filter(|existing| existing.id != node.id)
        {
            if existing.protocol == node.protocol
                && existing.host.eq_ignore_ascii_case(&node.host)
                && existing.port == node.port
            {
                return Err(NetworkError::new(
                    "node_duplicate",
                    format!(
                        "已存在相同协议与端点的节点：{}（{}:{}）",
                        existing.label, existing.host, existing.port
                    ),
                ));
            }
        }
        let mut pending_secret: Option<(String, String)> = None;
        if let Some(secret_value) = secret {
            if node.protocol.requires_secret() && secret_value.is_empty() {
                return Err(NetworkError::new("secret_empty", "节点凭据不能为空"));
            }
            if node.protocol.requires_secret() {
                let reference = node
                    .secret_ref
                    .clone()
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| node_secret_reference(&node.id));
                node.secret_ref = Some(reference.clone());
                node.credential_fingerprint =
                    Some(secret_fingerprint(node.protocol.as_str(), &secret_value));
                pending_secret = Some((reference, secret_value));
            } else if !secret_value.is_empty() {
                let reference = node
                    .secret_ref
                    .clone()
                    .filter(|value| !value.is_empty())
                    .unwrap_or_else(|| node_secret_reference(&node.id));
                node.secret_ref = Some(reference.clone());
                node.credential_fingerprint =
                    Some(secret_fingerprint(node.protocol.as_str(), &secret_value));
                pending_secret = Some((reference, secret_value));
            }
        }
        if node.protocol.requires_secret() && node.secret_ref.as_deref().unwrap_or("").is_empty() {
            // Existing node keeps its reference; a new node needs a secret.
            if is_new {
                return Err(NetworkError::new(
                    "node_secret_missing",
                    "新节点需要提供凭据",
                ));
            }
        }
        node.validate_basics().map_err(NetworkError::invalid)?;
        let mut profile = active;
        if let Some(existing) = profile.node_mut(&node.id) {
            *existing = node;
        } else {
            if node.secret_ref.is_none() && !node.protocol.requires_secret() {
                node.secret_ref = None;
            }
            Self::append_nodes(&mut profile, vec![node]);
        }
        let (candidate, old_profile, removed) = self.build_candidate_with_profile(profile)?;
        if let Some((reference, value)) = &pending_secret {
            let store = self.secrets.clone();
            let reference = reference.clone();
            let value = value.clone();
            tokio::task::spawn_blocking(move || store.set(&reference, &value))
                .await
                .map_err(|error| {
                    NetworkError::with_detail(
                        "secret_store_failed",
                        "写入凭据任务失败",
                        error.to_string(),
                    )
                })??;
        }
        self.commit_candidate(candidate, old_profile.as_ref(), &removed)
            .await
    }

    pub async fn create_profile(&self, name: &str) -> NetworkResult<NativeConfig> {
        let _op = self.lock_control_state().await?;
        let trimmed = name.trim();
        if trimmed.is_empty() || trimmed.chars().count() > 64 {
            return Err(NetworkError::invalid("配置名称需为 1..=64 个字符"));
        }
        let mut config = self.store.load()?;
        if config.profiles.len() >= 64 {
            return Err(NetworkError::invalid("配置数量超过上限"));
        }
        let now = now_ms();
        let profile = Profile {
            id: generate_id("profile"),
            name: trimmed.to_owned(),
            created_at_ms: now,
            updated_at_ms: now,
            ..Profile::default()
        };
        let id = profile.id.clone();
        config.profiles.push(profile);
        config.active_profile = Some(id);
        let old_active = self.store.load()?.active().cloned();
        self.commit_candidate(config, old_active.as_ref(), &[])
            .await
    }

    pub async fn delete_profile(&self, id: &str) -> NetworkResult<NativeConfig> {
        let _op = self.lock_control_state().await?;
        let config = self.store.load()?;
        if config.profiles.len() <= 1 {
            return Err(NetworkError::new("last_profile", "至少保留一份网络配置"));
        }
        let Some(target) = config.profile(id) else {
            return Err(NetworkError::new("profile_not_found", "网络配置不存在"));
        };
        let was_active = config.active_profile.as_deref() == Some(id);
        let old_active = config.active().cloned();
        if was_active && self.runtime.status().await.state == GatewayState::Running {
            return Err(NetworkError::new(
                "profile_active_connected",
                "请先断开当前连接，再删除正在使用的配置",
            ));
        }
        let removed_refs: Vec<String> = target
            .nodes
            .iter()
            .filter_map(|node| node.secret_ref.clone())
            .chain(target.subscriptions.iter().map(|sub| sub.url_ref.clone()))
            .collect();
        let mut candidate = config.clone();
        candidate.profiles.retain(|profile| profile.id != id);
        if was_active {
            candidate.active_profile = candidate.profiles.first().map(|profile| profile.id.clone());
        }
        self.commit_candidate(candidate, old_active.as_ref(), &removed_refs)
            .await
    }

    pub async fn set_active_profile(&self, id: &str) -> NetworkResult<NativeConfig> {
        let _op = self.lock_control_state().await?;
        let mut config = self.store.load()?;
        if config.profile(id).is_none() {
            return Err(NetworkError::new("profile_not_found", "网络配置不存在"));
        }
        let old_active = config.active().cloned();
        config.active_profile = Some(id.to_owned());
        self.commit_candidate(config, old_active.as_ref(), &[])
            .await
    }

    pub async fn import_native_config(&self, json: &str) -> NetworkResult<NativeConfig> {
        let _op = self.lock_control_state().await?;
        self.secrets.begin_active_operation();
        let imported = import_config(json)?;
        let merged = self.store.load()?;
        let old_active = merged.active().cloned();
        let mut candidate = merged;
        for mut profile in imported.profiles {
            // Importing a domain list does not grant permission to decrypt traffic.
            profile.capture.mitm_enabled = false;
            if self.mode_owns(NetworkMode::TransparentProxy)
                && candidate.active_profile.as_ref() == Some(&profile.id)
            {
                return Err(NetworkError::new(
                    "profile_requires_disconnect",
                    "请先停止透明应用代理，再导入当前配置",
                ));
            }
            let old = candidate.profile(&profile.id).cloned();
            let prepared = Self::prepare_profile_for_save(&profile, old.as_ref());
            if let Some(slot) = candidate.profile_mut(&prepared.id) {
                *slot = prepared;
            } else {
                candidate.profiles.push(prepared);
            }
        }
        if let Some(active) = imported.active_profile {
            if candidate.profile(&active).is_some() {
                candidate.active_profile = Some(active);
            }
        }
        self.commit_candidate(candidate, old_active.as_ref(), &[])
            .await
    }

    pub fn export_native_config(&self) -> NetworkResult<ExportView> {
        let config = self.store.load()?;
        Ok(ExportView {
            json: export_config(&config)?,
            secret_note: "导出的配置只包含凭据引用，不包含节点密码、订阅 URL 或调试 CA 私钥"
                .to_owned(),
        })
    }

    // ── Clash import ────────────────────────────────────────────

    pub fn import_clash_preview(
        &self,
        yaml: &str,
        name: Option<String>,
        profile_id: Option<String>,
    ) -> NetworkResult<ImportPreviewView> {
        let trimmed_input = yaml.trim();
        let single_ss = {
            let mut lines = trimmed_input
                .lines()
                .map(str::trim)
                .filter(|line| !line.is_empty() && !line.starts_with('#'));
            let first = lines.next();
            first.is_some_and(|line| line.to_ascii_lowercase().starts_with("ss://"))
                && lines.next().is_none()
        };
        if single_ss || outline::looks_like_outline_config(trimmed_input) {
            let config = self.store.load()?;
            if let Some(active) = config.active().cloned() {
                return self.outline_merge_import_preview(trimmed_input, name, &active);
            }
        }
        let existing = match &profile_id {
            Some(id) => self.store.load()?.profile(id).cloned(),
            None => None,
        };
        let options = ImportOptions {
            profile_id: existing.as_ref().map(|profile| profile.id.clone()),
            profile_name: name
                .clone()
                .filter(|value| !value.trim().is_empty())
                .unwrap_or_else(|| {
                    existing
                        .as_ref()
                        .map(|profile| profile.name.clone())
                        .unwrap_or_else(|| "导入配置".to_owned())
                }),
            existing_nodes: existing
                .as_ref()
                .map(|p| p.nodes.clone())
                .unwrap_or_default(),
            subscription_id: None,
            nodes_only: false,
        };
        let mut bundle = import_subscription_payload(yaml, &options)?;
        let active = self.get_active_profile()?;
        let base = Some((active.id.clone(), active.revision));
        if profile_id.is_none() && !bundle.profile.nodes.is_empty() {
            let node_list = bundle.profile.rules.is_empty()
                && (bundle.report.source != "clash"
                    || (bundle.profile.groups.is_empty()
                        && bundle
                            .report
                            .issues
                            .iter()
                            .any(|issue| issue.code == "default_match_missing")));
            if node_list {
                let mut merged = active;
                Self::append_nodes(&mut merged, std::mem::take(&mut bundle.profile.nodes));
                merged.import_issues.extend(
                    bundle
                        .report
                        .issues
                        .iter()
                        .filter(|issue| issue.code != "default_match_missing")
                        .cloned(),
                );
                bundle
                    .report
                    .issues
                    .retain(|issue| issue.code != "default_match_missing");
                bundle.profile = merged;
            } else {
                // Imported routes never authorize changing the listener, taking
                // over the system, relaxing a strict policy or leaving Direct.
                let incoming = &mut bundle.profile;
                incoming.inbound = active.inbound.clone();
                incoming.runtime.auto_select = active.runtime.auto_select;
                incoming.runtime.fallback_direct = active.runtime.fallback_direct;
                if active.runtime.mode == crate::config::RuntimeMode::Direct {
                    incoming.runtime.mode = active.runtime.mode;
                }
                if active.inbound.transparent_enabled || active.inbound.tun_enabled {
                    incoming.dns = active.dns.clone();
                    incoming.revision = active.revision.saturating_add(1);
                    incoming.app_policies = active.app_policies.clone();
                    incoming.capture = active.capture.clone();
                    incoming.coexistence = active.coexistence.clone();
                    incoming.ai_routing = active.ai_routing.clone();
                    let mut denied: Vec<_> = active
                        .rules
                        .iter()
                        .filter(|rule| rule.enabled && rule.target == Target::Reject)
                        .cloned()
                        .collect();
                    denied.append(&mut incoming.rules);
                    incoming.rules = denied;
                }
            }
        }
        let detected_format = if bundle.report.source == "clash" {
            if yaml.contains("proxies:") || yaml.contains("proxy-groups:") {
                "clash_yaml".to_owned()
            } else {
                "base64_uri_list".to_owned()
            }
        } else {
            "uri_list".to_owned()
        };
        let blocking: Vec<ConfigIssue> = bundle
            .report
            .issues
            .iter()
            .filter(|issue| issue.is_blocking())
            .cloned()
            .collect();
        // Also catch duplicate endpoints with an existing profile that is
        // being replaced? Replace semantics removes old nodes, fine.
        let can_confirm = blocking.is_empty();
        let secret_count = bundle.pending_secrets.len();
        let mut preview_profile = bundle.profile.clone();
        preview_profile.import_issues = bundle.report.issues.clone();
        let report = bundle.report.clone();
        let preview_id = if can_confirm {
            let id = generate_id("import");
            let mut pending = self
                .pending_imports
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if pending.len() >= MAX_PENDING {
                if let Some(oldest) = pending
                    .iter()
                    .min_by_key(|(_, item)| item.created_at_ms)
                    .map(|(key, _)| key.clone())
                {
                    pending.remove(&oldest);
                }
            }
            pending.insert(
                id.clone(),
                PendingImport {
                    base,
                    bundle,
                    created_at_ms: now_ms(),
                },
            );
            Some(id)
        } else {
            None
        };
        Ok(ImportPreviewView {
            preview_id,
            can_confirm,
            secret_count,
            profile: preview_profile,
            report,
            blocking_issues: blocking,
            detected_format,
        })
    }

    /// Merge one Outline access key / Outline JSON/YAML config into the active
    /// profile. Existing nodes, rules, groups and application policies are
    /// never replaced; re-importing the same Outline endpoint updates that
    /// node in place and keeps its id stable.
    fn outline_merge_import_preview(
        &self,
        yaml: &str,
        name: Option<String>,
        existing: &Profile,
    ) -> NetworkResult<ImportPreviewView> {
        let bundle = outline::analyze_payload(yaml)?;
        let config = &bundle.config;
        let mut candidate = existing.clone();
        let mut issues: Vec<ConfigIssue> = bundle.issues.clone();
        let now = now_ms();
        let fingerprint = secret_fingerprint("shadowsocks", config.password.as_str());
        let existing_idx = candidate.nodes.iter().position(|node| {
            node.protocol == ProxyProtocol::Shadowsocks
                && node.host.eq_ignore_ascii_case(&config.host)
                && node.port == config.port
        });
        let mut pending_secrets: Vec<PendingSecret> = Vec::new();
        let mut added_nodes: Vec<SubscriptionNodeSummary> = Vec::new();
        let mut updated_nodes: Vec<SubscriptionNodeSummary> = Vec::new();
        if let Some(idx) = existing_idx {
            let existing_node = candidate.nodes[idx].clone();
            if existing_node.subscription_id.is_some() || existing_node.source != "outline" {
                issues.push(ConfigIssue::blocking(
                    "duplicate_node_endpoint",
                    "nodes",
                    format!(
                        "已存在相同协议与端点的节点：{}（{}:{}），已保留原节点",
                        existing_node.label, existing_node.host, existing_node.port
                    ),
                ));
            } else {
                let secret_same = existing_node.secret_ref.is_some()
                    && existing_node.credential_fingerprint.as_deref()
                        == Some(fingerprint.as_str());
                let secret_ref = if secret_same {
                    existing_node.secret_ref.clone().unwrap_or_default()
                } else {
                    let reference = rotated_node_secret_reference(&existing_node.id);
                    pending_secrets.push(PendingSecret {
                        reference: reference.clone(),
                        value: config.password.to_string(),
                    });
                    reference
                };
                let new_label = bundle
                    .label
                    .clone()
                    .unwrap_or_else(|| existing_node.label.clone());
                let format_changed = existing_node.method.as_deref()
                    != Some(config.method.as_str())
                    || existing_node.host != config.host
                    || existing_node.port != config.port;
                let changed = !secret_same
                    || format_changed
                    || existing_node.label != new_label
                    || existing_node.source != "outline";
                let mut node = existing_node.clone();
                node.label = new_label;
                node.host = config.host.clone();
                node.port = config.port;
                node.method = Some(config.method.clone());
                node.secret_ref = Some(secret_ref);
                node.credential_fingerprint = Some(fingerprint);
                node.source = "outline".to_owned();
                if !node.tags.iter().any(|tag| tag == "Outline") {
                    node.tags.push("Outline".to_owned());
                }
                node.updated_at_ms = if changed {
                    now
                } else {
                    existing_node.updated_at_ms
                };
                if changed {
                    updated_nodes.push(SubscriptionNodeSummary {
                        id: node.id.clone(),
                        label: node.label.clone(),
                        protocol: ProxyProtocol::Shadowsocks.as_str().to_owned(),
                        host: node.host.clone(),
                        port: node.port,
                    });
                }
                candidate.nodes[idx] = node;
            }
        } else {
            let id = generate_id("node");
            let reference = node_secret_reference(&id);
            pending_secrets.push(PendingSecret {
                reference: reference.clone(),
                value: config.password.to_string(),
            });
            let source = bundle.source.clone();
            let label = bundle
                .label
                .clone()
                .or_else(|| {
                    name.clone()
                        .and_then(|value| outline::sanitize_name(&value))
                })
                .unwrap_or_else(|| {
                    if source == "outline" {
                        "Outline 节点".to_owned()
                    } else {
                        "SS 节点".to_owned()
                    }
                });
            let mut tags = Vec::new();
            if source == "outline" {
                tags.push("Outline".to_owned());
            }
            let node = ProxyNode {
                id: id.clone(),
                label: label.clone(),
                protocol: ProxyProtocol::Shadowsocks,
                host: config.host.clone(),
                port: config.port,
                method: Some(config.method.clone()),
                secret_ref: Some(reference),
                tls_sni: None,
                tls_insecure: false,
                credential_fingerprint: Some(fingerprint),
                enabled: true,
                favorite: false,
                tags,
                subscription_id: None,
                source,
                created_at_ms: now,
                updated_at_ms: now,
            };
            added_nodes.push(SubscriptionNodeSummary {
                id: node.id.clone(),
                label: node.label.clone(),
                protocol: ProxyProtocol::Shadowsocks.as_str().to_owned(),
                host: node.host.clone(),
                port: node.port,
            });
            Self::append_nodes(&mut candidate, vec![node]);
        }
        for issue in &bundle.issues {
            if !issue.is_blocking() && !candidate.import_issues.contains(issue) {
                candidate.import_issues.push(issue.clone());
            }
        }
        candidate.updated_at_ms = now;
        let mut blocking_issues: Vec<ConfigIssue> = issues
            .iter()
            .filter(|issue| issue.is_blocking())
            .cloned()
            .collect();
        for issue in candidate.blocking_issues() {
            if !blocking_issues.iter().any(|existing_issue| {
                existing_issue.code == issue.code
                    && existing_issue.field == issue.field
                    && existing_issue.message == issue.message
            }) {
                blocking_issues.push(issue);
            }
        }
        for issue in &blocking_issues {
            if !issues.iter().any(|existing_issue| {
                existing_issue.code == issue.code
                    && existing_issue.field == issue.field
                    && existing_issue.message == issue.message
            }) {
                issues.push(issue.clone());
            }
        }
        let can_confirm = blocking_issues.is_empty();
        let secret_count = pending_secrets.len();
        let report = ImportReport {
            source: bundle.source.clone(),
            issues: issues.clone(),
            converted_nodes: added_nodes.len() + updated_nodes.len(),
            converted_groups: 0,
            converted_rules: 0,
            unsupported_nodes: Vec::new(),
            unsupported_sections: Vec::new(),
        };
        let mut preview_profile = candidate.clone();
        preview_profile.import_issues = issues.clone();
        let preview_id = if can_confirm {
            let id = generate_id("import");
            let mut pending = self
                .pending_imports
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if pending.len() >= MAX_PENDING {
                if let Some(oldest) = pending
                    .iter()
                    .min_by_key(|(_, item)| item.created_at_ms)
                    .map(|(key, _)| key.clone())
                {
                    pending.remove(&oldest);
                }
            }
            pending.insert(
                id.clone(),
                PendingImport {
                    base: Some((existing.id.clone(), existing.revision)),
                    bundle: ImportedBundle {
                        profile: candidate,
                        pending_secrets,
                        report: report.clone(),
                    },
                    created_at_ms: now,
                },
            );
            Some(id)
        } else {
            None
        };
        Ok(ImportPreviewView {
            preview_id,
            can_confirm,
            secret_count,
            profile: preview_profile,
            report,
            blocking_issues,
            detected_format: bundle.detected_format,
        })
    }

    pub async fn import_clash_confirm(&self, preview_id: &str) -> NetworkResult<NativeConfig> {
        let _op = self.lock_control_state().await?;
        self.secrets.begin_active_operation();
        let pending = {
            let mut guard = self
                .pending_imports
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.remove(preview_id)
        }
        .ok_or_else(|| NetworkError::new("import_preview_missing", "导入预览不存在或已过期"))?;
        let active = self.get_active_profile()?;
        if pending.base != Some((active.id, active.revision)) {
            return Err(NetworkError::new(
                "config_revision_conflict",
                "配置已更新，请重新预览导入内容",
            ));
        }
        let bundle = pending.bundle;
        self.write_pending_secrets(&bundle.pending_secrets).await?;
        let mut config = self.store.load()?;
        let old_active = config.active().cloned();
        let incoming = bundle.profile;
        let old_same = config.profile(&incoming.id).cloned();
        let prepared = Self::prepare_profile_for_save(&incoming, old_same.as_ref());
        if let Some(slot) = config.profile_mut(&prepared.id) {
            *slot = prepared;
        } else {
            config.profiles.push(prepared);
        }
        config.active_profile = Some(incoming.id.clone());
        let old_refs: BTreeSet<String> = old_same
            .iter()
            .flat_map(|profile| {
                profile
                    .nodes
                    .iter()
                    .filter_map(|node| node.secret_ref.clone())
                    .chain(profile.subscriptions.iter().map(|sub| sub.url_ref.clone()))
            })
            .collect();
        let remaining_refs: BTreeSet<String> = config
            .profiles
            .iter()
            .flat_map(|profile| {
                profile
                    .nodes
                    .iter()
                    .filter_map(|node| node.secret_ref.clone())
                    .chain(profile.subscriptions.iter().map(|sub| sub.url_ref.clone()))
            })
            .collect();
        let removed_refs: Vec<String> = old_refs.difference(&remaining_refs).cloned().collect();
        match self
            .commit_candidate(config, old_active.as_ref(), &removed_refs)
            .await
        {
            Ok(saved) => Ok(saved),
            Err(error) => {
                // Remove staged secrets we just wrote for the failed import.
                let refs: Vec<String> = bundle
                    .pending_secrets
                    .iter()
                    .map(|secret| secret.reference.clone())
                    .collect();
                self.delete_secrets(&refs).await;
                Err(error)
            }
        }
    }

    // ── subscriptions ───────────────────────────────────────────

    pub async fn subscription_preview_new(
        &self,
        url: &str,
        name: Option<String>,
    ) -> NetworkResult<SubscriptionPlanView> {
        if url.trim().to_ascii_lowercase().starts_with("ssconf://") {
            return self.outline_preview_new(url, name).await;
        }
        self.subscription_preview_inner(None, url, name).await
    }

    pub async fn subscription_preview_refresh(
        &self,
        subscription_id: &str,
    ) -> NetworkResult<SubscriptionPlanView> {
        self.subscription_preview_refresh_inner(subscription_id, true)
            .await
    }

    async fn subscription_preview_refresh_inner(
        &self,
        subscription_id: &str,
        user_initiated: bool,
    ) -> NetworkResult<SubscriptionPlanView> {
        if user_initiated {
            self.secrets.begin_active_operation();
        }
        let config = self.store.load()?;
        let profile = config
            .active()
            .cloned()
            .ok_or_else(|| NetworkError::new("no_active_profile", "当前没有激活的网络配置"))?;
        let subscription = profile
            .subscription(subscription_id)
            .cloned()
            .ok_or_else(|| NetworkError::new("subscription_not_found", "订阅不存在"))?;
        let store = self.secrets.clone();
        let reference = subscription.url_ref.clone();
        let raw_url = tokio::task::spawn_blocking(move || store.get(&reference))
            .await
            .map_err(|error| {
                NetworkError::with_detail(
                    "secret_store_failed",
                    "读取订阅凭据任务失败",
                    error.to_string(),
                )
            })??;
        let result = if subscription.kind == crate::config::SubscriptionKind::OutlineDynamic {
            self.outline_preview_inner(
                Some(subscription_id),
                &raw_url,
                Some(subscription.name.clone()),
            )
            .await
        } else {
            self.subscription_preview_inner(
                Some(subscription_id),
                &raw_url,
                Some(subscription.name.clone()),
            )
            .await
        };
        if let Err(error) = &result {
            let _guard = self.lock_control_state().await?;
            let mut config = self.store.load()?;
            if let Some(current) = config
                .active_mut()
                .filter(|p| p.id == profile.id && p.revision == profile.revision)
            {
                if let Some(sub) = current
                    .subscriptions
                    .iter_mut()
                    .find(|sub| sub.id == subscription_id)
                {
                    sub.last_error = Some(error.message.clone());
                    self.store.save(&config)?;
                }
            }
        }
        result
    }

    /// Preview a dynamic Outline Access Key (`ssconf://...`, `https://...` or
    /// a hosted Outline JSON/YAML/ss:// config). The URL is treated as a
    /// secret; nothing is persisted until confirm.
    pub async fn outline_preview_new(
        &self,
        url: &str,
        name: Option<String>,
    ) -> NetworkResult<SubscriptionPlanView> {
        self.outline_preview_inner(None, url, name).await
    }

    async fn outline_preview_inner(
        &self,
        existing_id: Option<&str>,
        url: &str,
        name: Option<String>,
    ) -> NetworkResult<SubscriptionPlanView> {
        let source = outline::resolve_dynamic_url(url)?;
        let fetched = outline::fetch_config(&source.fetch_url).await?;
        let bundle = outline::analyze_payload(&fetched.payload)?;
        let display_name = name
            .filter(|value| !value.trim().is_empty())
            .or_else(|| {
                existing_id.and_then(|id| {
                    self.store
                        .load()
                        .ok()
                        .and_then(|config| config.active().cloned())
                        .and_then(|profile| {
                            profile
                                .subscription(id)
                                .map(|subscription| subscription.name.clone())
                        })
                })
            })
            .or_else(|| source.name.clone())
            .or_else(|| bundle.label.clone())
            .unwrap_or_else(|| "Outline 动态".to_owned());
        let display_name =
            outline::sanitize_name(&display_name).unwrap_or_else(|| "Outline 动态".to_owned());
        self.outline_plan_preview(
            existing_id,
            &source.fetch_url,
            display_name,
            source.source_label,
            bundle,
        )
    }

    fn outline_plan_preview(
        &self,
        existing_id: Option<&str>,
        fetch_url: &str,
        display_name: String,
        source_label: String,
        bundle: OutlineBundle,
    ) -> NetworkResult<SubscriptionPlanView> {
        let config = self.store.load()?;
        let profile = config
            .active()
            .cloned()
            .ok_or_else(|| NetworkError::new("no_active_profile", "当前没有激活的网络配置"))?;
        let existing = existing_id.and_then(|id| profile.subscription(id).cloned());
        let subscription_id = existing
            .as_ref()
            .map(|sub| sub.id.clone())
            .unwrap_or_else(|| generate_id("sub"));
        let url_ref = existing
            .as_ref()
            .map(|sub| sub.url_ref.clone())
            .unwrap_or_else(|| subscription_secret_reference(&subscription_id));
        let plan = plan_outline_update(
            &profile,
            existing_id,
            &subscription_id,
            &display_name,
            &url_ref,
            &source_label,
            &bundle,
        )?;
        let blocking_issues = plan.blocking_issues.clone();
        let summary = plan.summary.clone();
        let can_confirm = !summary.blocking && blocking_issues.is_empty();
        let plan_id = generate_id("subplan");
        if can_confirm {
            let pending = PendingSubscription {
                plan,
                url_ref,
                raw_url: fetch_url.to_owned(),
                new_subscription: existing.is_none(),
                created_at_ms: now_ms(),
            };
            let mut pending_map = self
                .pending_subscriptions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if pending_map.len() >= MAX_PENDING {
                if let Some(oldest) = pending_map
                    .iter()
                    .min_by_key(|(_, item)| item.created_at_ms)
                    .map(|(key, _)| key.clone())
                {
                    pending_map.remove(&oldest);
                }
            }
            pending_map.insert(plan_id.clone(), pending);
        }
        Ok(SubscriptionPlanView {
            plan_id,
            can_confirm,
            summary,
            blocking_issues,
        })
    }

    async fn subscription_preview_inner(
        &self,
        existing_id: Option<&str>,
        url: &str,
        name: Option<String>,
    ) -> NetworkResult<SubscriptionPlanView> {
        let trimmed_url = url.trim();
        let source_label = validate_subscription_url(trimmed_url)?;
        let fetched = fetch_subscription(trimmed_url).await?;
        let config = self.store.load()?;
        let profile = config
            .active()
            .cloned()
            .ok_or_else(|| NetworkError::new("no_active_profile", "当前没有激活的网络配置"))?;
        let existing = existing_id.and_then(|id| profile.subscription(id).cloned());
        if existing.is_none() && outline::looks_like_outline_payload(&fetched.payload) {
            let lower = trimmed_url.to_ascii_lowercase();
            if !lower.starts_with("https://") {
                return Err(NetworkError::new(
                    "outline_https_required",
                    "Outline 动态配置必须通过 HTTPS 获取",
                ));
            }
            let source = outline::resolve_dynamic_url(trimmed_url)?;
            let bundle = outline::analyze_payload(&fetched.payload)?;
            let display_name = name
                .filter(|value| !value.trim().is_empty())
                .or_else(|| source.name.clone())
                .or_else(|| bundle.label.clone())
                .unwrap_or_else(|| "Outline 动态".to_owned());
            let display_name =
                outline::sanitize_name(&display_name).unwrap_or_else(|| "Outline 动态".to_owned());
            return self.outline_plan_preview(
                None,
                &source.fetch_url,
                display_name,
                source.source_label,
                bundle,
            );
        }
        let display_name = name
            .filter(|value| !value.trim().is_empty())
            .or_else(|| existing.as_ref().map(|sub| sub.name.clone()))
            .unwrap_or_else(|| "订阅".to_owned());
        let url_ref = existing
            .as_ref()
            .map(|sub| sub.url_ref.clone())
            .unwrap_or_else(|| subscription_secret_reference(&generate_id("sub")));
        // For a new subscription the plan picks its own subscription id; the
        // URL reference is derived from that id at confirm time.
        let plan = plan_subscription_update(
            &profile,
            existing_id,
            &display_name,
            &url_ref,
            &source_label,
            &fetched.payload,
            fetched.usage.clone(),
        )?;
        let blocking_issues = plan.blocking_issues.clone();
        let can_confirm = !plan.summary.blocking && blocking_issues.is_empty();
        let plan_id = generate_id("subplan");
        let subscription_id = plan.summary.subscription_id.clone().unwrap_or_default();
        let url_ref = if existing_id.is_none() {
            subscription_secret_reference(&subscription_id)
        } else {
            url_ref
        };
        let summary = plan.summary.clone();
        if can_confirm {
            let pending = PendingSubscription {
                plan,
                url_ref,
                raw_url: trimmed_url.to_owned(),
                new_subscription: existing_id.is_none(),
                created_at_ms: now_ms(),
            };
            let mut pending_map = self
                .pending_subscriptions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if pending_map.len() >= MAX_PENDING {
                if let Some(oldest) = pending_map
                    .iter()
                    .min_by_key(|(_, item)| item.created_at_ms)
                    .map(|(key, _)| key.clone())
                {
                    pending_map.remove(&oldest);
                }
            }
            pending_map.insert(plan_id.clone(), pending);
        }
        Ok(SubscriptionPlanView {
            plan_id,
            can_confirm,
            summary,
            blocking_issues,
        })
    }

    pub async fn subscription_confirm(&self, plan_id: &str) -> NetworkResult<NativeConfig> {
        self.subscription_confirm_inner(plan_id, true).await
    }

    async fn subscription_confirm_inner(
        &self,
        plan_id: &str,
        user_initiated: bool,
    ) -> NetworkResult<NativeConfig> {
        let _op = self.lock_control_state().await?;
        if user_initiated {
            self.secrets.begin_active_operation();
        }
        let pending = {
            let mut guard = self
                .pending_subscriptions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard.remove(plan_id)
        }
        .ok_or_else(|| NetworkError::new("subscription_plan_missing", "订阅预览不存在或已过期"))?;
        if pending.plan.summary.blocking {
            return Err(issues_to_error(pending.plan.blocking_issues));
        }
        // New subscription URL reference must be stable (based on chosen id).
        let mut plan = pending.plan;
        let subscription_id = plan
            .summary
            .subscription_id
            .clone()
            .ok_or_else(|| NetworkError::new("subscription_plan_invalid", "订阅计划缺少 id"))?;
        let url_ref = pending.url_ref.clone();
        if let Some(sub) = plan
            .profile
            .subscriptions
            .iter_mut()
            .find(|sub| sub.id == subscription_id)
        {
            sub.url_ref = url_ref.clone();
        }
        self.write_pending_secrets(&plan.pending_secrets).await?;
        {
            let store = self.secrets.clone();
            let reference = url_ref.clone();
            let value = pending.raw_url.clone();
            tokio::task::spawn_blocking(move || store.set(&reference, &value))
                .await
                .map_err(|error| {
                    NetworkError::with_detail(
                        "secret_store_failed",
                        "写入订阅凭据任务失败",
                        error.to_string(),
                    )
                })??;
        }
        let mut config = self.store.load()?;
        let old_active = config.active().cloned();
        let candidate_profile = plan.profile.clone();
        if let Some(slot) = config.profile_mut(&candidate_profile.id) {
            *slot = candidate_profile;
        } else {
            return Err(NetworkError::new("profile_not_found", "网络配置不存在"));
        }
        let new_subscription = pending.new_subscription;
        match self
            .commit_candidate(config, old_active.as_ref(), &plan.removed_secret_refs)
            .await
        {
            Ok(saved) => Ok(saved),
            Err(error) => {
                let refs: Vec<String> = plan
                    .pending_secrets
                    .iter()
                    .map(|secret| secret.reference.clone())
                    .collect();
                self.delete_secrets(&refs).await;
                if new_subscription {
                    self.delete_secrets(&[url_ref]).await;
                }
                Err(error)
            }
        }
    }

    pub async fn delete_subscription(&self, subscription_id: &str) -> NetworkResult<NativeConfig> {
        let _op = self.lock_control_state().await?;
        let config = self.store.load()?;
        let active = config
            .active()
            .cloned()
            .ok_or_else(|| NetworkError::new("no_active_profile", "当前没有激活的网络配置"))?;
        let Some(subscription) = active.subscription(subscription_id).cloned() else {
            return Err(NetworkError::new("subscription_not_found", "订阅不存在"));
        };
        let node_ids: BTreeSet<String> = active
            .nodes
            .iter()
            .filter(|node| node.subscription_id.as_deref() == Some(subscription_id))
            .map(|node| node.id.clone())
            .collect();
        let managed = managed_default_groups(&active, subscription_id);
        let auto = crate::config::automatic_group(&active, Some(subscription_id));
        let mut issues = Vec::new();
        for group in &active.groups {
            if auto == Some(group)
                || managed.as_ref().is_some_and(|(auto_id, select_id)| {
                    group.id == *auto_id || group.id == *select_id
                })
            {
                continue;
            }
            for member in &group.members {
                let id = member.strip_prefix("node:").unwrap_or(member);
                if node_ids.contains(id) {
                    issues.push(ConfigIssue::blocking(
                        "subscription_nodes_referenced",
                        format!("groups[{}]", group.name),
                        format!("策略组 {} 引用了订阅节点，请先调整", group.name),
                    ));
                }
            }
        }
        for rule in &active.rules {
            if let Target::Outbound { id } = &rule.target {
                if node_ids.contains(id) {
                    issues.push(ConfigIssue::blocking(
                        "subscription_nodes_referenced",
                        format!("rules[{}]", rule.id),
                        format!("规则 {} 引用了订阅节点，请先调整", rule.label()),
                    ));
                }
            }
        }
        for policy in &active.app_policies {
            let mut refs = Vec::new();
            if let Some(target) = &policy.target {
                refs.push(target);
            }
            if let Some(target) = &policy.route_after_rules {
                refs.push(target);
            }
            for rule in &policy.rules {
                refs.push(&rule.target);
            }
            for target in refs {
                if let Target::Outbound { id } = target {
                    if node_ids.contains(id) {
                        issues.push(ConfigIssue::blocking(
                            "subscription_nodes_referenced",
                            format!("app_policies[{}]", policy.label),
                            format!("应用 {} 固定引用了订阅节点，请先调整", policy.label),
                        ));
                    }
                }
            }
        }
        if !issues.is_empty() {
            return Err(issues_to_error(issues));
        }
        let mut profile = active.clone();
        profile
            .subscriptions
            .retain(|sub| sub.id != subscription_id);
        let mut removed_refs = vec![subscription.url_ref.clone()];
        for node in profile
            .nodes
            .iter()
            .filter(|node| node.subscription_id.as_deref() == Some(subscription_id))
        {
            if let Some(reference) = node.secret_ref.clone() {
                removed_refs.push(reference);
            }
        }
        profile
            .nodes
            .retain(|node| node.subscription_id.as_deref() != Some(subscription_id));
        if let Some((auto_id, select_id)) = &managed {
            profile
                .groups
                .retain(|group| group.id != *auto_id && group.id != *select_id);
            if matches!(&profile.runtime.default_target, Target::Group { id } if id == select_id) {
                profile.runtime.default_target = Target::Direct;
            }
        }
        crate::config::sync_node_groups(
            &active,
            &mut profile,
            Some((subscription_id, &subscription.name)),
        );
        // If a group lost all members, record a clear validation failure.
        let (candidate, old_profile, mut removed) = self.build_candidate_with_profile(profile)?;
        removed.extend(removed_refs);
        self.commit_candidate(candidate, old_profile.as_ref(), &removed)
            .await
    }

    async fn auto_refresh_subscriptions(&self) {
        let Ok(config) = self.store.load() else {
            return;
        };
        let Some(profile) = config.active().cloned() else {
            return;
        };
        let now = now_ms();
        for subscription in profile.subscriptions.clone() {
            if !subscription.enabled || !subscription.auto_refresh {
                continue;
            }
            let interval_ms = u64::from(subscription.refresh_interval_hours.max(1)) * 3_600_000;
            if now.saturating_sub(subscription.updated_at_ms) < interval_ms {
                continue;
            }
            match self
                .subscription_preview_refresh_inner(&subscription.id, false)
                .await
            {
                Ok(preview) => {
                    if preview.can_confirm {
                        if let Err(error) = self
                            .subscription_confirm_inner(&preview.plan_id, false)
                            .await
                        {
                            self.record_subscription_error(&subscription.id, &error.message)
                                .await;
                        }
                    } else {
                        let message = if preview.blocking_issues.is_empty() {
                            "订阅更新需要用户确认".to_owned()
                        } else {
                            preview
                                .blocking_issues
                                .first()
                                .map(|issue| issue.message.clone())
                                .unwrap_or_else(|| "订阅更新被拒绝".to_owned())
                        };
                        self.record_subscription_error(&subscription.id, &message)
                            .await;
                    }
                }
                Err(error) => eprintln!("[network] subscription refresh: {}", error.code),
            }
        }
    }

    async fn record_subscription_error(&self, subscription_id: &str, message: &str) {
        let Ok(config) = self.store.load() else {
            return;
        };
        let mut profile = match config.active().cloned() {
            Some(profile) => profile,
            None => return,
        };
        if let Some(sub) = profile
            .subscriptions
            .iter_mut()
            .find(|sub| sub.id == subscription_id)
        {
            sub.last_error = Some(message.to_owned());
        } else {
            return;
        }
        // Persist the error note without re-applying the runtime (nodes and
        // routing are unchanged).
        let mut candidate = config;
        if let Some(slot) = candidate.profile_mut(&profile.id) {
            *slot = profile;
        }
        let _ = self.store.save(&candidate);
    }

    // ── connect / disconnect / system proxy ────────────────────

    /// Dynamic Outline keys follow the official client behaviour: fetch the
    /// hosted config when connecting. A failed refresh keeps the previous
    /// valid node untouched and records the error note; it never blocks
    /// connecting with the last good configuration.
    async fn refresh_dynamic_outline_on_connect(
        &self,
        config: &mut NativeConfig,
        profile: &mut Profile,
    ) -> NetworkResult<()> {
        let subscriptions: Vec<crate::config::Subscription> = profile
            .subscriptions
            .iter()
            .filter(|subscription| {
                subscription.kind == crate::config::SubscriptionKind::OutlineDynamic
                    && subscription.enabled
            })
            .cloned()
            .collect();
        if subscriptions.is_empty() {
            return Ok(());
        }
        let mut working = profile.clone();
        let mut applied_refresh = false;
        let mut note_changed = false;
        let mut written_refs: Vec<String> = Vec::new();
        let mut removed_refs: Vec<String> = Vec::new();
        for subscription in subscriptions {
            let store = self.secrets.clone();
            let reference = subscription.url_ref.clone();
            let raw_url = match tokio::task::spawn_blocking(move || store.get(&reference)).await {
                Ok(Ok(value)) => value,
                Ok(Err(error)) => {
                    let message = format!("读取动态 Access Key 失败：{}", error.message);
                    if let Some(slot) = working
                        .subscriptions
                        .iter_mut()
                        .find(|sub| sub.id == subscription.id)
                    {
                        if slot.last_error.as_deref() != Some(message.as_str()) {
                            slot.last_error = Some(message);
                            note_changed = true;
                        }
                    }
                    continue;
                }
                Err(error) => {
                    let message = format!("读取动态 Access Key 任务失败：{error}");
                    if let Some(slot) = working
                        .subscriptions
                        .iter_mut()
                        .find(|sub| sub.id == subscription.id)
                    {
                        slot.last_error = Some(message);
                        note_changed = true;
                    }
                    continue;
                }
            };
            let refresh = async {
                let source = outline::resolve_dynamic_url(&raw_url)?;
                let fetched = outline::fetch_config(&source.fetch_url).await?;
                let bundle = outline::analyze_payload(&fetched.payload)?;
                plan_outline_update(
                    &working,
                    Some(&subscription.id),
                    &subscription.id,
                    &subscription.name,
                    &subscription.url_ref,
                    &source.source_label,
                    &bundle,
                )
            };
            match refresh.await {
                Ok(plan) if plan.summary.blocking || !plan.blocking_issues.is_empty() => {
                    let message = plan
                        .blocking_issues
                        .first()
                        .map(|issue| issue.message.clone())
                        .unwrap_or_else(|| "动态配置更新未通过校验".to_owned());
                    if let Some(slot) = working
                        .subscriptions
                        .iter_mut()
                        .find(|sub| sub.id == subscription.id)
                    {
                        slot.last_error = Some(message);
                        note_changed = true;
                    }
                }
                Ok(plan) => match self.write_pending_secrets(&plan.pending_secrets).await {
                    Ok(()) => {
                        written_refs.extend(
                            plan.pending_secrets
                                .iter()
                                .map(|secret| secret.reference.clone()),
                        );
                        removed_refs.extend(plan.removed_secret_refs.iter().cloned());
                        working = plan.profile;
                        applied_refresh = true;
                    }
                    Err(error) => {
                        if let Some(slot) = working
                            .subscriptions
                            .iter_mut()
                            .find(|sub| sub.id == subscription.id)
                        {
                            slot.last_error = Some(error.message);
                            note_changed = true;
                        }
                    }
                },
                Err(error) => {
                    if let Some(slot) = working
                        .subscriptions
                        .iter_mut()
                        .find(|sub| sub.id == subscription.id)
                    {
                        slot.last_error = Some(error.message);
                        note_changed = true;
                    }
                }
            }
        }
        if applied_refresh {
            let now = now_ms();
            working.updated_at_ms = now;
            working.revision = profile.revision.saturating_add(1);
        }
        if !applied_refresh && !note_changed {
            return Ok(());
        }
        if let Some(slot) = config.profile_mut(&working.id) {
            *slot = working.clone();
        }
        if let Err(error) = self.store.save(config) {
            self.delete_secrets(&written_refs).await;
            return Err(error);
        }
        if !removed_refs.is_empty() {
            removed_refs.sort();
            removed_refs.dedup();
            self.delete_secrets(&removed_refs).await;
        }
        *profile = working;
        Ok(())
    }

    pub async fn set_connected(
        &self,
        enabled: bool,
        force_proxy: bool,
    ) -> NetworkResult<ConnectOutcome> {
        self.set_connected_inner(enabled, force_proxy, true).await
    }

    async fn set_connected_inner(
        &self,
        enabled: bool,
        force_proxy: bool,
        user_initiated: bool,
    ) -> NetworkResult<ConnectOutcome> {
        let _op = self.lock_control_state().await?;
        if user_initiated {
            self.secrets.begin_active_operation();
        }
        let mut warnings = Vec::new();
        if enabled {
            let mut config = self.store.load()?;
            let mut profile = config
                .active()
                .cloned()
                .ok_or_else(|| NetworkError::new("no_active_profile", "当前没有激活的网络配置"))?;
            self.refresh_dynamic_outline_on_connect(&mut config, &mut profile)
                .await?;
            let status = self.apply_profile_to_runtime(&profile, true).await?;
            if let Some(target) = self.current_target(&status) {
                if profile.inbound.system_proxy {
                    // Arm the detached recovery watchdog before the manager can
                    // write a journal or touch system settings, so a crash
                    // during takeover is still recovered independently.
                    if self.spawn_watchdog {
                        spawn_proxy_watchdog_process(&self.state_dir);
                    }
                    if let Err(error) =
                        self.mode_start(NetworkMode::SystemProxy, &EnvironmentOwnership::default())
                    {
                        warnings.push(format!(
                            "本地代理已启动，但系统代理未接管：{}",
                            error.message
                        ));
                    } else {
                        let manager = self.system_proxy.clone();
                        let target_for_task = target.clone();
                        let outcome = tokio::task::spawn_blocking(move || {
                            manager.enable(&target_for_task, force_proxy)
                        })
                        .await
                        .map_err(|error| {
                            NetworkError::with_detail(
                                "system_proxy_failed",
                                "系统代理任务失败",
                                error.to_string(),
                            )
                        })?;
                        match outcome {
                            Ok(_) => self.mode_confirm_connected(NetworkMode::SystemProxy),
                            Err(error) => {
                                let detail = mesh_error_text(&error);
                                self.mode_fail_start(NetworkMode::SystemProxy, &detail);
                                warnings
                                    .push(format!("本地代理已启动，但系统代理未接管：{detail}"));
                            }
                        }
                    }
                }
            }
            if crate::transparent::platform_supported() {
                if profile.inbound.transparent_enabled {
                    if let Err(error) = self.mode_start(
                        NetworkMode::TransparentProxy,
                        &EnvironmentOwnership::default(),
                    ) {
                        warnings.push(format!("透明应用代理桥接未能启动：{}", error.message));
                    } else if let Err(error) = self.start_transparent_bridge_inner() {
                        self.mode_fail_start(NetworkMode::TransparentProxy, &error.message);
                        warnings.push(format!("透明应用代理桥接未能启动：{}", error.message));
                    } else {
                        self.runtime.resume_dns_ingress();
                        self.mode_confirm_connected(NetworkMode::TransparentProxy);
                    }
                } else if !self.mode_owns(NetworkMode::Tun) {
                    self.mode_request_stop(NetworkMode::TransparentProxy);
                    self.stop_transparent_bridge_inner().await;
                    self.mode_confirm_stopped(NetworkMode::TransparentProxy);
                }
            }
            let system_proxy = self.system_proxy_status_async(&status).await?;
            Ok(ConnectOutcome {
                status,
                system_proxy,
                warnings,
            })
        } else {
            if self.mode_owns(NetworkMode::Tun) {
                return Err(NetworkError::new(
                    "tun_stop_incomplete",
                    "TUN 尚未停止，已保留本地代理，请重试",
                ));
            }
            // Restore the system proxy before the listener disappears.
            let status = self.runtime.status().await;
            let proxy_status = self.system_proxy_status_async(&status).await?;
            if proxy_status.owned || self.mode_owns(NetworkMode::SystemProxy) {
                self.mode_request_stop(NetworkMode::SystemProxy);
                let manager = self.system_proxy.clone();
                match tokio::task::spawn_blocking(move || manager.disable(false)).await {
                    Ok(Ok(_)) => self.mode_confirm_stopped(NetworkMode::SystemProxy),
                    Ok(Err(error)) => {
                        self.mode_fail_connected(
                            NetworkMode::SystemProxy,
                            &mesh_error_text(&error),
                        );
                        return Err(NetworkError::with_detail(
                            "system_proxy_restore_failed",
                            "系统代理未能恢复，已保留本地代理，请重试",
                            mesh_error_text(&error),
                        ));
                    }
                    Err(error) => {
                        self.mode_fail_connected(NetworkMode::SystemProxy, &error.to_string());
                        return Err(NetworkError::with_detail(
                            "system_proxy_restore_failed",
                            "系统代理恢复任务失败，已保留本地代理，请重试",
                            error.to_string(),
                        ));
                    }
                }
            }
            self.mode_request_stop(NetworkMode::TransparentProxy);
            self.stop_transparent_bridge_inner().await;
            self.mode_confirm_stopped(NetworkMode::TransparentProxy);
            let status = self.runtime.stop().await.map_err(NetworkError::from)?;
            let system_proxy = self.system_proxy_status_async(&status).await?;
            Ok(ConnectOutcome {
                status,
                system_proxy,
                warnings,
            })
        }
    }

    async fn system_proxy_status_async(
        &self,
        status: &GatewayStatus,
    ) -> NetworkResult<SystemProxyStatus> {
        let manager = self.system_proxy.clone();
        let target = self.current_target(status);
        tokio::task::spawn_blocking(move || Ok::<_, NetworkError>(manager.status(target)))
            .await
            .map_err(|error| {
                NetworkError::with_detail(
                    "system_proxy_failed",
                    "读取系统代理任务失败",
                    error.to_string(),
                )
            })?
    }

    // ── transparent application proxy bridge ─────────────────────

    /// Override the peer code-signature requirement used when the bridge
    /// starts. Production hosts pass the requirement derived from the signed
    /// extension bundle identifier and Apple team identifier.
    pub fn set_transparent_bridge_options(&self, options: TransparentBridgeOptions) {
        *self
            .transparent_options
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = options;
    }

    pub fn transparent_bridge_status(&self) -> TransparentBridgeSnapshot {
        let bridge = self
            .transparent_bridge
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        match bridge.as_ref() {
            Some(handle) => crate::transparent::bridge_snapshot(handle),
            None => TransparentBridgeSnapshot {
                running: false,
                socket_path: None,
                token_path: None,
                connected_clients: 0,
                peer_requirement_configured: self
                    .transparent_options
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .peer_requirement
                    .is_some(),
                tun_stats: None,
            },
        }
    }

    fn start_transparent_bridge_inner(&self) -> NetworkResult<TransparentBridgeInfo> {
        let mut bridge = self
            .transparent_bridge
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(handle) = bridge.as_ref() {
            return Ok(handle.info.clone());
        }
        let options = self
            .transparent_options
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let handle = crate::transparent::spawn_bridge(
            self.runtime.clone(),
            &self.transparent_ipc_dir,
            options,
        )?;
        let info = handle.info.clone();
        *bridge = Some(handle);
        Ok(info)
    }

    async fn stop_transparent_bridge_inner(&self) {
        let handle = self
            .transparent_bridge
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(handle) = handle {
            crate::transparent::stop_bridge(handle).await;
        }
    }

    /// Start the authenticated local IPC bridge. Requires a running gateway.
    pub async fn start_transparent_bridge(&self) -> NetworkResult<TransparentBridgeInfo> {
        let _op = self.lock_control_state().await?;
        let status = self.runtime.status().await;
        if status.state != GatewayState::Running {
            return Err(NetworkError::new(
                "gateway_not_running",
                "请先启动本地代理，再开启透明应用代理",
            ));
        }
        self.start_transparent_bridge_inner()
    }

    pub async fn stop_transparent_bridge(&self) -> NetworkResult<()> {
        let _op = self.lock_control_state().await?;
        self.stop_transparent_bridge_inner().await;
        Ok(())
    }

    fn persist_transparent_intent(&self, enabled: bool) -> NetworkResult<()> {
        let mut config = self.store.load()?;
        if let Some(active_id) = config.active_profile.clone() {
            if let Some(profile) = config.profile_mut(&active_id) {
                if profile.inbound.transparent_enabled != enabled {
                    profile.inbound.transparent_enabled = enabled;
                    profile.revision = profile.revision.saturating_add(1);
                    profile.updated_at_ms = now_ms();
                    self.store.save(&config)?;
                }
            }
        }
        Ok(())
    }

    /// STOP_REQUESTED → STOP_NEW_MAPPINGS: called before the host stops the
    /// extension so no new Fake-IP mapping can be created while draining.
    pub async fn begin_transparent_stop(&self) -> NetworkResult<()> {
        let _op = self.lock_control_state().await?;
        self.runtime.begin_dns_ingress_stop();
        Ok(())
    }

    /// Persist and apply the user's transparent application proxy intent.
    /// Enabling requires a running gateway and a startable bridge; failure
    /// leaves the intent unchanged.
    pub async fn set_transparent_enabled(&self, enabled: bool) -> NetworkResult<TransparentStatus> {
        let _op = self.lock_control_state().await?;
        if enabled {
            if !crate::transparent::platform_supported() {
                return Err(NetworkError::new(
                    "platform_unsupported",
                    "当前平台不支持 macOS 透明应用代理",
                ));
            }
            let status = self.runtime.status().await;
            if status.state != GatewayState::Running {
                return Err(NetworkError::new(
                    "gateway_not_running",
                    "请先启动本地代理，再开启透明应用代理",
                ));
            }
            if self.mode_state(NetworkMode::TransparentProxy) == ModeState::Connected
                && self.mode_owns(NetworkMode::TransparentProxy)
                && self.transparent_bridge_status().running
            {
                // set_connected(true) may have already restored a persisted
                // transparent intent; enabling again is idempotent.
                drop(_op);
                return self.transparent_status().await;
            }
            let active_profile = self.get_active_profile()?;
            if let Some(detail) = self.transparent_fake_ip_conflict(&active_profile).await {
                return Err(NetworkError::with_detail(
                    "transparent_fake_ip_conflict",
                    "Fake-IP 地址池与当前第三方网络地址范围冲突，已拒绝接管",
                    detail,
                ));
            }
            self.mode_start(
                NetworkMode::TransparentProxy,
                &EnvironmentOwnership::default(),
            )?;
            if let Err(error) = self.start_transparent_bridge_inner() {
                self.mode_fail_start(NetworkMode::TransparentProxy, &error.message);
                self.runtime.begin_dns_ingress_stop();
                return Err(error);
            }
            self.runtime.resume_dns_ingress();
            if let Err(error) = self.persist_transparent_intent(true) {
                self.stop_transparent_bridge_inner().await;
                self.runtime.begin_dns_ingress_stop();
                self.mode_fail_start(NetworkMode::TransparentProxy, &error.message);
                return Err(error);
            }
            self.mode_confirm_connected(NetworkMode::TransparentProxy);
        } else {
            // STOP_REQUESTED → STOP_NEW_MAPPINGS → DRAIN_OR_INVALIDATE →
            // RELEASE_OWNED_STATE. Gate new mappings before draining sessions;
            // once the bridge is stopped, quarantine active Fake-IPs (so stale
            // caches fail closed instead of reaching another domain) and
            // persist the empty mapping state.
            let tun_owns_bridge = self.mode_owns(NetworkMode::Tun);
            let transparent_owned = self.mode_owns(NetworkMode::TransparentProxy);
            self.mode_request_stop(NetworkMode::TransparentProxy);
            if tun_owns_bridge && !transparent_owned {
                // TUN reuses the same authenticated IPC bridge; a stale
                // transparent off call must not tear down the TUN session.
                self.persist_transparent_intent(false)?;
                drop(_op);
                return self.transparent_status().await;
            }
            self.runtime.begin_dns_ingress_stop();
            self.stop_transparent_bridge_inner().await;
            self.runtime.invalidate_dns_state_for_stop();
            self.persist_transparent_intent(false)?;
            self.mode_confirm_stopped(NetworkMode::TransparentProxy);
        }
        drop(_op);
        self.transparent_status().await
    }

    fn mode_start(
        &self,
        mode: NetworkMode,
        environment: &EnvironmentOwnership,
    ) -> NetworkResult<()> {
        let mut ownership = self
            .mode_ownership
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        ownership
            .request_start(mode, environment)
            .map_err(mode_error_to_network)?;
        Ok(())
    }

    fn mode_confirm_connected(&self, mode: NetworkMode) {
        let _ = self
            .mode_ownership
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .confirm_connected(mode);
    }

    fn mode_fail_start(&self, mode: NetworkMode, detail: &str) {
        self.mode_ownership
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .fail_start(mode, detail);
    }

    fn mode_fail_connected(&self, mode: NetworkMode, detail: &str) {
        self.mode_ownership
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .fail_connected(mode, detail);
    }

    fn mode_mark_conflict(&self, mode: NetworkMode, detail: &str) {
        self.mode_ownership
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .mark_conflict(mode, detail);
    }

    fn mode_request_stop(&self, mode: NetworkMode) {
        let _ = self
            .mode_ownership
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .request_stop(mode);
    }

    fn mode_confirm_stopped(&self, mode: NetworkMode) {
        let _ = self
            .mode_ownership
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .confirm_stopped(mode);
    }

    fn mode_owns(&self, mode: NetworkMode) -> bool {
        self.mode_ownership
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .owns_resources(mode)
    }

    pub fn mode_state(&self, mode: NetworkMode) -> ModeState {
        self.mode_ownership
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .state(mode)
    }

    fn mode_detail(&self, mode: NetworkMode) -> Option<String> {
        self.mode_ownership
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .last_error(mode)
            .map(str::to_owned)
    }

    pub async fn transparent_status(&self) -> NetworkResult<TransparentStatus> {
        let profile = self.get_active_profile()?;
        let gateway = self.runtime.status().await;
        let snapshot = self.transparent_bridge_status();
        let enabled = profile.inbound.transparent_enabled;
        let gateway_ready = gateway.state == GatewayState::Running;
        let detail = if !crate::transparent::platform_supported() {
            Some("platform_unsupported".to_owned())
        } else if enabled && !gateway_ready {
            Some("gateway_unavailable".to_owned())
        } else if enabled && !snapshot.running {
            Some("bridge_not_started".to_owned())
        } else if enabled {
            Some("active".to_owned())
        } else {
            None
        };
        let bridge = if snapshot.running {
            Some(TransparentBridgeInfo {
                socket_path: snapshot.socket_path.clone().unwrap_or_default(),
                token_path: snapshot.token_path.clone().unwrap_or_default(),
                protocol_version: TRANSPARENT_IPC_VERSION,
            })
        } else {
            None
        };
        Ok(TransparentStatus {
            platform_supported: crate::transparent::platform_supported(),
            enabled,
            bridge_running: snapshot.running,
            gateway_ready,
            socket_path: snapshot.socket_path,
            protocol_version: TRANSPARENT_IPC_VERSION,
            peer_requirement_configured: snapshot.peer_requirement_configured,
            connected_clients: snapshot.connected_clients,
            detail,
            bridge,
        })
    }

    /// Collects explicit ownership evidence from the live host session, the
    /// helper status (journal pending) and the readable write-ahead journal.
    async fn own_resources(&self) -> OwnResources {
        let active_own_routes = self
            .active_tun_own_routes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let own = OwnResources {
            active_ifname: self
                .native_tun
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .as_ref()
                .map(|session| session.ifname().to_owned()),
            journal_routes: active_own_routes,
            ..OwnResources::default()
        };
        let client = crate::native_tun::helper_client_from_env();
        let helper_status = match tokio::time::timeout(
            HELPER_STATUS_TIMEOUT,
            crate::native_tun::helper_status(&client),
        )
        .await
        {
            Ok(Ok(status)) => Some(status),
            _ => None,
        };
        Self::observe_tun_journal(
            own,
            helper_status.as_ref(),
            &muxlayer_native_tun::journal::default_journal_path(),
        )
    }

    fn observe_tun_journal(
        mut own: OwnResources,
        helper_status: Option<&muxlayer_native_tun::protocol::HelperStatus>,
        journal_path: &std::path::Path,
    ) -> OwnResources {
        if let Some(status) = helper_status {
            if status.active && own.active_ifname.is_none() {
                own.active_ifname = status.ifname.clone();
            }
            own.journal_pending = status.journal_pending;
        }
        match muxlayer_native_tun::journal::read_journal(journal_path) {
            Ok(Some(journal)) => {
                own.journal_present = true;
                own.journal_ifname = Some(journal.ifname.clone());
                own.journal_stage = Some(
                    match journal.stage {
                        muxlayer_native_tun::journal::JournalStage::Applying => "applying",
                        muxlayer_native_tun::journal::JournalStage::Applied => "applied",
                        muxlayer_native_tun::journal::JournalStage::Restoring => "restoring",
                        muxlayer_native_tun::journal::JournalStage::Conflict => "conflict",
                    }
                    .to_owned(),
                );
                for route in journal
                    .routes
                    .iter()
                    .filter(|route| route.interface == journal.ifname)
                    .map(|route| OwnJournalRoute {
                        interface: route.interface.clone(),
                        family: if route.destination.is_ipv4() {
                            meshvia_types::IpFamily::V4
                        } else {
                            meshvia_types::IpFamily::V6
                        },
                        destination: format!("{}/{}", route.destination, route.prefix_len),
                        network: route.destination,
                        prefix_len: route.prefix_len,
                        gateway: route.gateway.map(|gateway| gateway.to_string()),
                    })
                {
                    if !own.journal_routes.iter().any(|existing| {
                        existing.interface == route.interface
                            && existing.network == route.network
                            && existing.prefix_len == route.prefix_len
                    }) {
                        own.journal_routes.push(route);
                    }
                }
                if helper_status.is_none() {
                    let active_matches =
                        own.active_ifname.as_deref() == Some(journal.ifname.as_str());
                    if !active_matches
                        || matches!(
                            journal.stage,
                            muxlayer_native_tun::journal::JournalStage::Applying
                                | muxlayer_native_tun::journal::JournalStage::Restoring
                                | muxlayer_native_tun::journal::JournalStage::Conflict
                        )
                    {
                        own.journal_pending = true;
                    }
                }
            }
            // NotFound is Ok(None). A stat/read failure proves neither presence
            // nor absence. Prefer the helper's view of its private directory.
            Err(_) if helper_status.is_none() => {
                own.journal_stage = Some("unreadable".to_owned());
            }
            Ok(None) | Err(_) => {}
        }
        own
    }

    async fn collect_inventory(&self) -> NetworkResult<NetworkInventory> {
        let snapshot =
            meshvia_gateway::macos::collect(&meshvia_gateway::macos::SystemCommandRunner, None)
                .await
                .map_err(NetworkError::from)?;
        let own = self.own_resources().await;
        Ok(build_inventory(&snapshot, &own))
    }

    fn tun_excluded_ips_for_profile(profile: &Profile) -> NetworkResult<Vec<IpAddr>> {
        let mut upstream = Vec::new();
        for node in profile.nodes.iter().filter(|node| node.enabled) {
            if let Ok(address) = node.host.trim().parse::<IpAddr>() {
                upstream.push(address);
            }
        }
        let mut dns = Vec::new();
        for server in &profile.dns.servers {
            let literal = server
                .address
                .split_once("://")
                .map(|(_, rest)| rest)
                .unwrap_or(&server.address)
                .trim_start_matches('[')
                .split(']')
                .next()
                .unwrap_or("")
                .split('/')
                .next()
                .unwrap_or("");
            let host = literal.rsplit_once(':').map(|(host, port)| {
                if port.chars().all(|c| c.is_ascii_digit()) {
                    host
                } else {
                    literal
                }
            });
            if let Ok(address) = host.unwrap_or(literal).parse::<IpAddr>() {
                dns.push(address);
            }
        }
        let plan = meshvia_gateway::mode::plan_tun_bypass(&upstream, &dns)
            .map_err(mode_error_to_network)?;
        Ok(plan.excluded_ips)
    }

    fn plan_for_profile(
        &self,
        profile: &Profile,
        inventory: NetworkInventory,
    ) -> NetworkResult<(RoutePlan, RoutePlanRequest)> {
        let mut excluded = Self::tun_excluded_ips_for_profile(profile)?;
        // Gateway/system resolver queries to preserved LAN/third-party DNS
        // servers and the original physical resolver must also bypass the TUN
        // when covered by our capture routes (never recurse into ourselves).
        for raw in inventory.fallback_system_dns.iter().chain(
            inventory
                .preserved_dns
                .iter()
                .flat_map(|item| item.servers.iter()),
        ) {
            if let Ok(address) = raw.parse::<IpAddr>() {
                if !address.is_loopback() && !excluded.contains(&address) {
                    excluded.push(address);
                }
            }
        }
        let split_suffixes: Vec<String> = profile
            .dns
            .split
            .iter()
            .map(|rule| rule.suffix.clone())
            .collect();
        let request = coexistence::request_for_profile(
            profile.coexistence.strategy,
            &profile.coexistence.selective_capture,
            excluded,
            profile.dns.fake_ip,
            &split_suffixes,
        );
        let plan = RouteCoordinator::plan(&inventory, &request);
        Ok((plan, request))
    }

    /// Reads the real platform routes/interfaces/connected VPN services and derives the
    /// ownership facts TUN start must check. An unreadable snapshot fails
    /// closed instead of starting a tunnel over unknown third-party state.
    pub async fn tun_environment_ownership(&self) -> NetworkResult<EnvironmentOwnership> {
        if !cfg!(target_os = "macos") {
            return Err(NetworkError::new(
                "platform_unsupported",
                "当前平台不支持原生 TUN",
            ));
        }
        let profile = self.get_active_profile().unwrap_or_default();
        let inventory = self.collect_inventory().await?;
        let (plan, _) = self.plan_for_profile(&profile, inventory)?;
        Ok(ownership_from_plan(&plan))
    }

    /// Real multi-network coexistence assessment for the desktop UI. Every
    /// field comes from live system observation; no cached or simulated state.
    pub async fn tun_coexistence_status(&self) -> NetworkResult<CoexistenceView> {
        if !cfg!(target_os = "macos") {
            return Err(NetworkError::new(
                "platform_unsupported",
                "当前平台不支持原生 TUN",
            ));
        }
        let profile = self.get_active_profile().unwrap_or_default();
        let inventory = self.collect_inventory().await?;
        let (plan, _) = self.plan_for_profile(&profile, inventory.clone())?;
        let reconcile = self
            .reconcile_status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        Ok(coexistence::build_view(&plan, &inventory, reconcile))
    }

    /// Native Darwin utun start, phase 1: conflict checks, mode ownership and
    /// gateway readiness. The Tauri host then asks the privileged helper to
    /// open the real utun session and attaches its framed packet stream to
    /// the production data plane in [`Self::complete_native_tun_start`].
    pub async fn prepare_native_tun_start(
        &self,
    ) -> NetworkResult<muxlayer_native_tun::config::NativeTunConfig> {
        if !cfg!(target_os = "macos") {
            return Err(NetworkError::new(
                "platform_unsupported",
                "当前平台不支持原生 TUN",
            ));
        }
        let profile = self.get_active_profile().unwrap_or_default();
        let inventory = self.collect_inventory().await?;
        let (plan, request) = self.plan_for_profile(&profile, inventory)?;
        let _op = self.lock_control_state().await?;
        let status = self.runtime.status().await;
        if status.state != GatewayState::Running {
            return Err(NetworkError::new(
                "gateway_not_running",
                "请先启动本地代理，再开启 TUN",
            ));
        }
        // Commit-time revalidation: third-party routes may have changed after
        // the first snapshot. The helper repeats its own root preflight again.
        let fresh_inventory = self.collect_inventory().await?;
        let verified = match verify_plan_before_commit(&plan, &fresh_inventory, &request) {
            Ok(fresh) => fresh,
            Err(drift) => {
                let conflict = EnvironmentOwnership {
                    third_party_vpn: false,
                    external_default_route_owner: None,
                    conflicting_routes: true,
                    conflict: drift.new_classification.clone(),
                };
                let _ = self.mode_start(NetworkMode::Tun, &conflict);
                return Err(NetworkError::with_detail(
                    "tun_precommit_conflict",
                    drift.summary,
                    drift.fresh_plan.detail().unwrap_or_default(),
                ));
            }
        };
        self.mode_start(NetworkMode::Tun, &ownership_from_plan(&verified))?;
        if let Err(error) = self.activate_native_tun_bypass(&verified) {
            self.mode_fail_start(NetworkMode::Tun, &error.message);
            return Err(error);
        }
        let config = match self.build_native_tun_config(&verified) {
            Ok(config) => config,
            Err(error) => {
                self.release_native_tun_bypass();
                self.mode_fail_start(NetworkMode::Tun, &error.message);
                return Err(error);
            }
        };
        *self
            .pending_tun_plan
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some((verified, request));
        self.runtime.resume_dns_ingress();
        Ok(config)
    }

    fn build_native_tun_config(
        &self,
        plan: &RoutePlan,
    ) -> NetworkResult<muxlayer_native_tun::config::NativeTunConfig> {
        use muxlayer_native_tun::config::{
            generate_txn_id, NativeTunAddress, NativeTunCaptureRoute, NativeTunConfig,
        };
        let ipv4 = plan
            .capture
            .iter()
            .any(|route| route.family == meshvia_types::IpFamily::V4)
            .then(NativeTunAddress::v4);
        let ipv6 = plan.include_ipv6.then(NativeTunAddress::v6);
        let excluded_ips: Vec<IpAddr> = plan
            .bypass
            .iter()
            .filter_map(|route| route.address.parse::<IpAddr>().ok())
            .collect();
        let capture_routes = if plan.strategy == crate::config::CoexistenceStrategy::Selective {
            plan.capture
                .iter()
                .map(|route| NativeTunCaptureRoute {
                    destination: route.network,
                    prefix_len: route.prefix_len,
                })
                .collect()
        } else {
            Vec::new()
        };
        let config = NativeTunConfig {
            version: muxlayer_native_tun::config::NATIVE_TUN_VERSION,
            txn_id: generate_txn_id(),
            mtu: muxlayer_native_tun::config::DEFAULT_MTU,
            ipv4,
            ipv6,
            excluded_ips,
            capture_routes,
        };
        config.validate().map_err(|error| {
            crate::native_tun::map_mesh_error(error, "native_tun_config_invalid")
        })?;
        Ok(config)
    }

    /// Native TUN start, phase 2: attach the already opened helper session,
    /// confirm the mode and persist the intent. Any failure restores the
    /// previous stopped state.
    pub async fn complete_native_tun_start(
        &self,
        session: crate::native_tun::NativeTunSession,
    ) -> NetworkResult<TunStatus> {
        let _op = self.lock_control_state().await?;
        if self.mode_state(NetworkMode::Tun) != ModeState::Starting {
            let _ = session.stop().await;
            return Err(NetworkError::new(
                "network_mode_invalid_transition",
                "TUN 启动状态不一致，无法确认连接",
            ));
        }
        *self
            .native_tun
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(session);
        self.mode_confirm_connected(NetworkMode::Tun);
        if let Err(error) = self.persist_tun_intent(true) {
            let session = self
                .native_tun
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            self.clear_tun_coexistence_state();
            self.mode_fail_connected(NetworkMode::Tun, &error.message);
            self.runtime.begin_dns_ingress_stop();
            self.runtime.invalidate_dns_state_for_stop();
            self.mode_confirm_stopped(NetworkMode::Tun);
            drop(_op);
            if let Some(session) = session {
                let _ = session.stop().await;
            }
            return Err(error);
        }
        self.adopt_pending_tun_plan();
        drop(_op);
        self.tun_status().await
    }

    fn adopt_pending_tun_plan(&self) {
        let pending = self
            .pending_tun_plan
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some((plan, _request)) = pending {
            let own_routes: Vec<OwnJournalRoute> = plan
                .bypass
                .iter()
                .filter_map(|route| {
                    let address = route.address.parse::<IpAddr>().ok()?;
                    let prefix_len = if address.is_ipv4() { 32 } else { 128 };
                    Some(OwnJournalRoute {
                        interface: route.interface.clone(),
                        family: if address.is_ipv4() {
                            meshvia_types::IpFamily::V4
                        } else {
                            meshvia_types::IpFamily::V6
                        },
                        destination: format!("{address}/{prefix_len}"),
                        network: address,
                        prefix_len,
                        gateway: Some(route.gateway.clone()),
                    })
                })
                .collect();
            *self
                .active_tun_own_routes
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = own_routes;
            self.dns
                .set_coexistence_dns(&plan.preserved_dns, &plan.fallback_system_dns);
            *self
                .reconcile_state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                Some(coexistence::plan_signature(&plan));
            *self
                .reconcile_status
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = ReconcileStatus {
                state: "stable".to_owned(),
                last_checked_at_ms: now_ms(),
                last_event: None,
                checks: 0,
            };
        }
    }

    fn release_native_tun_bypass(&self) {
        let held = self
            .native_tun_bypass_interface
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if held.is_some() {
            meshvia_connect::platform::clear_outbound_bypass_interface();
        }
    }

    /// Pins every gateway outbound socket to the physical underlay while our
    /// native TUN captures default traffic. This is the anti-recursion hook:
    /// proxy node connections (including domain-resolved nodes), upstream DNS
    /// and control-plane calls leave on the physical interface, never back
    /// into our own utun.
    fn activate_native_tun_bypass(&self, plan: &RoutePlan) -> NetworkResult<()> {
        let interface = plan
            .physical_defaults
            .iter()
            .find(|default| default.family == meshvia_types::IpFamily::V4)
            .or_else(|| plan.physical_defaults.first())
            .map(|default| default.interface.clone())
            .or_else(|| {
                meshvia_connect::platform::select_underlay_interface(None)
                    .ok()
                    .flatten()
                    .map(|underlay| underlay.name)
            })
            .ok_or_else(|| {
                NetworkError::new(
                    "tun_outbound_bypass_unavailable",
                    "无法确定物理出口接口，原生 TUN 出站防递归未启用，已拒绝启动",
                )
            })?;
        meshvia_connect::platform::set_outbound_bypass_interface(&interface).map_err(|error| {
            NetworkError::with_detail(
                "tun_outbound_bypass_failed",
                "启用原生 TUN 出站物理接口绑定失败",
                error.context.unwrap_or_else(|| format!("{:?}", error.code)),
            )
        })?;
        *self
            .native_tun_bypass_interface
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(interface);
        Ok(())
    }

    fn clear_tun_coexistence_state(&self) {
        self.release_native_tun_bypass();
        self.active_tun_own_routes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clear();
        *self
            .pending_tun_plan
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        self.dns.clear_coexistence_dns();
        *self
            .reconcile_state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        *self
            .reconcile_status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = ReconcileStatus::default();
    }

    pub fn native_tun_owned(&self) -> bool {
        self.native_tun
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some()
    }

    fn blocking_fake_ip_conflict(plan: &RoutePlan) -> Option<String> {
        plan.findings
            .iter()
            .find(|finding| {
                finding.scenario == crate::route_coordinator::ConflictScenario::FakeIpAddressOverlap
                    && finding.is_blocking()
            })
            .map(|finding| finding.summary.clone())
    }

    async fn transparent_fake_ip_conflict(&self, profile: &Profile) -> Option<String> {
        // Production services (armed watchdog = real desktop lifecycle) check
        // live host topology. Injected test/embedded services do not own live
        // system network state and use deterministic fixtures instead.
        if !self.spawn_watchdog || !profile.dns.fake_ip {
            return None;
        }
        let inventory = self.collect_inventory().await.ok()?;
        let (plan, _) = self.plan_for_profile(profile, inventory).ok()?;
        Self::blocking_fake_ip_conflict(&plan)
    }

    /// Real SystemConfiguration change event for every takeover mode: drop
    /// cached resolver snapshots/answers so DNS follows the new network, then
    /// reconcile the mode that currently owns system traffic.
    pub async fn handle_system_network_event(&self) {
        if let Some(health) = self.runtime.recovery() {
            health.network_changed();
        }
        self.dns.handle_network_change();
        self.reconcile_network_modes().await;
    }

    /// Mode-aware dynamic reconciliation on network changes. TUN keeps its
    /// full route-plan arbitration; system proxy and transparent proxy report
    /// external changes/stopped bridges as an error instead of pretending to
    /// stay connected, without overwriting third-party network settings or
    /// silently switching to another takeover mode.
    pub async fn reconcile_network_modes(&self) {
        if self.native_tun_owned() {
            self.reconcile_native_tun().await;
            return;
        }
        if self.mode_owns(NetworkMode::SystemProxy)
            && self.mode_state(NetworkMode::SystemProxy) == ModeState::Connected
        {
            let status = self.runtime.status().await;
            if let Ok(proxy) = self.system_proxy_status_async(&status).await {
                if !proxy.owned
                    && matches!(
                        proxy.state,
                        meshvia_desktop::SystemProxyState::Overridden
                            | meshvia_desktop::SystemProxyState::Disabled
                            | meshvia_desktop::SystemProxyState::Occupied
                    )
                {
                    self.mode_fail_connected(
                        NetworkMode::SystemProxy,
                        "system_proxy_externally_changed",
                    );
                }
            }
        }
        if self.mode_owns(NetworkMode::TransparentProxy)
            && self.mode_state(NetworkMode::TransparentProxy) == ModeState::Connected
        {
            if !self.transparent_bridge_status().running {
                self.mode_fail_connected(
                    NetworkMode::TransparentProxy,
                    "transparent_bridge_stopped",
                );
            } else if let Ok(profile) = self.get_active_profile() {
                if let Some(detail) = self.transparent_fake_ip_conflict(&profile).await {
                    // A third-party TUN/interface started occupying the Fake-IP
                    // range while Smart App Proxy is live: stop our host data
                    // path (fail closed), keep third-party settings untouched,
                    // and mark the mode error instead of pretending connected.
                    self.runtime.begin_dns_ingress_stop();
                    self.stop_transparent_bridge_inner().await;
                    self.runtime.invalidate_dns_state_for_stop();
                    self.mode_fail_connected(
                        NetworkMode::TransparentProxy,
                        &format!("fake_ip_address_conflict:{detail}"),
                    );
                }
            }
        }
    }

    /// Dynamic reconciliation for an active Native TUN session. Bounded and
    /// serialized: it never fights third-party routes, never loops trying to
    /// reclaim them, and stops only MuxLayer's own takeover with a Conflict
    /// explanation when the plan becomes invalid.
    pub async fn reconcile_native_tun(&self) {
        if !self.native_tun_owned() {
            return;
        }
        if self
            .reconcile_running
            .swap(true, std::sync::atomic::Ordering::SeqCst)
        {
            return;
        }
        let _guard = ReconcileGuard(&self.reconcile_running);
        // Liveness snapshot: the data-plane task finishing early or the utun
        // interface disappearing means our own session is no longer valid.
        // `is_finished()` is the finished flag; do not invert it here.
        let session_state = {
            let guard = self
                .native_tun
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            guard
                .as_ref()
                .map(|session| (session.is_finished(), session.ifname().to_owned()))
        };
        let Some((session_finished, ifname)) = session_state else {
            return;
        };
        let profile = match self.get_active_profile() {
            Ok(profile) => profile,
            Err(_) => return,
        };
        let inventory = match self.collect_inventory().await {
            Ok(inventory) => inventory,
            Err(error) => {
                self.stop_tun_for_reconcile_conflict(
                    "inventory_unavailable",
                    Some(error.message.clone()),
                )
                .await;
                return;
            }
        };
        if session_finished || inventory.interface(&ifname).is_none() {
            let interface_present = inventory.interface(&ifname).is_some();
            eprintln!(
                "[network] native TUN session lost: session_finished={session_finished} ifname={ifname} interface_present={interface_present}"
            );
            self.stop_tun_for_reconcile_conflict(
                "native_tun_session_lost",
                Some(format!("{ifname} 已消失或数据面已结束")),
            )
            .await;
            return;
        }
        let (plan, _request) = match self.plan_for_profile(&profile, inventory) {
            Ok(value) => value,
            Err(error) => {
                self.stop_tun_for_reconcile_conflict("plan_unavailable", Some(error.message))
                    .await;
                return;
            }
        };
        let fresh = coexistence::plan_signature(&plan);
        let previous = self
            .reconcile_state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let Some(previous) = previous else {
            *self
                .reconcile_state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(fresh);
            return;
        };
        match coexistence::reconcile_change(&previous, &fresh) {
            None => {
                *self
                    .reconcile_state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(fresh);
                let mut status = self
                    .reconcile_status
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                status.state = "stable".to_owned();
                status.last_checked_at_ms = now_ms();
                status.checks = status.checks.saturating_add(1);
            }
            Some(change) if change == coexistence::ReconcileChange::DnsChanged => {
                self.dns
                    .set_coexistence_dns(&plan.preserved_dns, &plan.fallback_system_dns);
                *self
                    .reconcile_state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(fresh);
                let mut status = self
                    .reconcile_status
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                status.state = "changed".to_owned();
                status.last_checked_at_ms = now_ms();
                status.last_event = Some(change.as_str().to_owned());
                status.checks = status.checks.saturating_add(1);
            }
            Some(change) if change == coexistence::ReconcileChange::PreservedRoutesChanged => {
                *self
                    .reconcile_state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(fresh);
                let mut status = self
                    .reconcile_status
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                status.state = "changed".to_owned();
                status.last_checked_at_ms = now_ms();
                status.last_event = Some(change.as_str().to_owned());
                status.checks = status.checks.saturating_add(1);
            }
            Some(change) if change.requires_stop() => {
                eprintln!(
                    "[network] native TUN reconcile change {change:?}: previous={previous:?} fresh={fresh:?}"
                );
                self.stop_tun_for_reconcile_conflict(change.as_str(), plan.detail())
                    .await;
            }
            Some(_) => {}
        }
    }

    async fn stop_tun_for_reconcile_conflict(&self, reason: &str, detail: Option<String>) {
        eprintln!("[network] native TUN reconcile stop: reason={reason} detail={detail:?}");
        if !self.native_tun_owned() {
            return;
        }
        let stop_result = self.stop_native_tun().await;
        let mut status = self
            .reconcile_status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        status.last_checked_at_ms = now_ms();
        status.checks = status.checks.saturating_add(1);
        status.last_event = Some(reason.to_owned());
        match stop_result {
            Ok(_) => {
                let conflict_detail = match detail.filter(|value| !value.is_empty()) {
                    Some(detail) => format!("reconcile_conflict:{reason}:{detail}"),
                    None => format!("reconcile_conflict:{reason}"),
                };
                self.mode_mark_conflict(NetworkMode::Tun, &conflict_detail);
                status.state = "conflict_stopped".to_owned();
            }
            Err(error) => {
                self.mode_fail_connected(
                    NetworkMode::Tun,
                    &format!("reconcile_stop_failed:{reason}:{}", error.message),
                );
                status.state = "error".to_owned();
            }
        }
    }

    /// Stops the native TUN data plane, waits for the privileged helper to
    /// confirm route/DNS restoration (including conditional conflict
    /// detection), then confirms the mode stopped.
    ///
    /// Network recovery is kicked off before taking the serialized state
    /// lock: a slow DNS query or another control operation holding that lock
    /// must never delay cancelling the data plane or waiting for the
    /// independent helper to restore routes/DNS. Only the final bookkeeping
    /// uses the bounded state lock.
    pub async fn stop_native_tun(&self) -> NetworkResult<TunStatus> {
        self.signal_tun_stop_without_state_lock();
        let session = self
            .native_tun
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        let mut stop_detail: Option<String> = None;
        if let Some(session) = session {
            // The desired end state is the data plane stopped. A task that
            // already ended because the helper was rolled back reports an I/O
            // error here; the helper's confirmed route/DNS cleanup below is the
            // authoritative recovery result, not that stale task error.
            if let Err(error) = session.stop().await {
                eprintln!(
                    "[network] native TUN data-plane stop observed ended task: {}",
                    error.code.name()
                );
            }
            let client = crate::native_tun::helper_client_from_env();
            if let Err(error) =
                crate::native_tun::wait_helper_stopped(&client, TUN_HELPER_STOP_TIMEOUT).await
            {
                stop_detail = Some(format!("{}: {}", error.code, error.message));
            }
        }
        let _op = match tokio::time::timeout(CONTROL_STATE_LOCK_TIMEOUT, self.op.lock()).await {
            Ok(guard) => guard,
            Err(_) => {
                return Err(NetworkError::new(
                    "tun_stop_state_busy",
                    "网络状态更新较慢，请重试停止以确认恢复结果",
                ));
            }
        };
        if let Some(detail) = stop_detail {
            if self.mode_owns(NetworkMode::Tun) {
                self.mode_fail_connected(NetworkMode::Tun, &detail);
            }
            drop(_op);
            return Err(NetworkError::with_detail(
                "tun_stop_incomplete",
                "原生 TUN 数据面已停止，但特权服务未能确认路由与 DNS 已恢复",
                detail,
            ));
        }
        let transparent_owned = self.mode_owns(NetworkMode::TransparentProxy);
        if !transparent_owned {
            self.stop_transparent_bridge_inner().await;
        }
        self.clear_tun_coexistence_state();
        self.runtime.invalidate_dns_state_for_stop();
        self.persist_tun_intent(false)?;
        self.mode_confirm_stopped(NetworkMode::Tun);
        drop(_op);
        self.tun_status().await
    }

    /// Acquires the serialized control-state lock with a bound so a stuck or
    /// slow network operation can never pin every UI/control command forever.
    async fn lock_control_state(&self) -> NetworkResult<tokio::sync::MutexGuard<'_, ()>> {
        tokio::time::timeout(CONTROL_LOCK_TIMEOUT, self.op.lock())
            .await
            .map_err(|_| {
                NetworkError::new(
                    "network_control_busy",
                    "网络控制操作仍在进行或等待超时，请稍后重试",
                )
            })
    }

    /// Marks the TUN stop intent and gates DNS ingress without waiting for
    /// the serialized state lock. Safe to call from the stop path before the
    /// data plane/helper cleanup begins.
    fn signal_tun_stop_without_state_lock(&self) {
        let state = self.mode_state(NetworkMode::Tun);
        if matches!(
            state,
            ModeState::Starting
                | ModeState::Connected
                | ModeState::Stopping
                | ModeState::Recovering
                | ModeState::Error
                | ModeState::Conflict
        ) && self.mode_owns(NetworkMode::Tun)
        {
            self.runtime.begin_dns_ingress_stop();
        }
        self.mode_request_stop(NetworkMode::Tun);
    }

    /// Validates mode ownership, starts the shared authenticated IPC bridge
    /// and leaves the TUN mode in `Starting` until the host confirms the real
    /// extension accepted the session.
    pub async fn prepare_tun_start(&self) -> NetworkResult<TransparentBridgeInfo> {
        if !cfg!(target_os = "macos") {
            return Err(NetworkError::new(
                "platform_unsupported",
                "当前平台不支持原生 TUN",
            ));
        }
        let environment = self.tun_environment_ownership().await?;
        let _op = self.lock_control_state().await?;
        let status = self.runtime.status().await;
        if status.state != GatewayState::Running {
            return Err(NetworkError::new(
                "gateway_not_running",
                "请先启动本地代理，再开启 TUN",
            ));
        }
        self.mode_start(NetworkMode::Tun, &environment)?;
        if let Err(error) = self.start_transparent_bridge_inner() {
            self.mode_fail_start(NetworkMode::Tun, &error.message);
            return Err(error);
        }
        self.runtime.resume_dns_ingress();
        let snapshot = self.transparent_bridge_status();
        Ok(TransparentBridgeInfo {
            socket_path: snapshot.socket_path.unwrap_or_default(),
            token_path: snapshot.token_path.unwrap_or_default(),
            protocol_version: TRANSPARENT_IPC_VERSION,
        })
    }

    pub async fn confirm_tun_started(&self) -> NetworkResult<TunStatus> {
        let _op = self.lock_control_state().await?;
        if self.mode_state(NetworkMode::Tun) != ModeState::Starting {
            return Err(NetworkError::new(
                "network_mode_invalid_transition",
                "TUN 启动状态不一致，无法确认连接",
            ));
        }
        self.mode_confirm_connected(NetworkMode::Tun);
        if let Err(error) = self.persist_tun_intent(true) {
            self.mode_fail_connected(NetworkMode::Tun, &error.message);
            self.runtime.begin_dns_ingress_stop();
            self.stop_transparent_bridge_inner().await;
            self.runtime.invalidate_dns_state_for_stop();
            self.mode_confirm_stopped(NetworkMode::Tun);
            return Err(error);
        }
        drop(_op);
        self.tun_status().await
    }

    /// Rolls back a start that failed before the host confirmed the tunnel.
    pub async fn abort_tun_start(&self, detail: &str) -> NetworkResult<TunStatus> {
        let _op = self.lock_control_state().await?;
        let transparent_owned = self.mode_owns(NetworkMode::TransparentProxy);
        self.clear_tun_coexistence_state();
        self.mode_fail_start(NetworkMode::Tun, detail);
        if !transparent_owned {
            self.stop_transparent_bridge_inner().await;
            self.runtime.invalidate_dns_state_for_stop();
        }
        drop(_op);
        self.tun_status().await
    }

    /// Gates new Fake-IP mappings and moves TUN into `Stopping` before the
    /// host asks the extension to stop.
    pub async fn begin_tun_stop(&self) -> NetworkResult<()> {
        let _op = self.lock_control_state().await?;
        let state = self.mode_state(NetworkMode::Tun);
        if matches!(
            state,
            ModeState::Starting | ModeState::Connected | ModeState::Error | ModeState::Conflict
        ) && self.mode_owns(NetworkMode::Tun)
        {
            self.runtime.begin_dns_ingress_stop();
        }
        self.mode_request_stop(NetworkMode::Tun);
        Ok(())
    }

    pub async fn finish_tun_stop(&self) -> NetworkResult<TunStatus> {
        let _op = self.lock_control_state().await?;
        let transparent_owned = self.mode_owns(NetworkMode::TransparentProxy);
        if !transparent_owned {
            self.stop_transparent_bridge_inner().await;
        }
        self.clear_tun_coexistence_state();
        self.runtime.invalidate_dns_state_for_stop();
        self.persist_tun_intent(false)?;
        self.mode_confirm_stopped(NetworkMode::Tun);
        drop(_op);
        self.tun_status().await
    }

    pub async fn fail_tun_stop(&self, detail: &str) -> NetworkResult<TunStatus> {
        let _op = self.lock_control_state().await?;
        if self.mode_owns(NetworkMode::Tun) {
            self.mode_fail_connected(NetworkMode::Tun, detail);
        }
        drop(_op);
        self.tun_status().await
    }

    pub fn owns_tun(&self) -> bool {
        self.mode_owns(NetworkMode::Tun)
    }

    pub async fn tun_status(&self) -> NetworkResult<TunStatus> {
        let profile = self.get_active_profile()?;
        let gateway = self.runtime.status().await;
        let snapshot = self.transparent_bridge_status();
        let mode_state = self.mode_state(NetworkMode::Tun);
        let mode_detail = self.mode_detail(NetworkMode::Tun);
        let owns = self.mode_owns(NetworkMode::Tun);
        let enabled = profile.inbound.tun_enabled || owns;
        let gateway_ready = gateway.state == GatewayState::Running;
        let native_session = self
            .native_tun
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|session| (session.stats(), session.ifname().to_owned()));
        let native_active = native_session.is_some();
        let bridge_running = snapshot.running || native_active;
        let stats = native_session
            .as_ref()
            .map(|(stats, _)| stats.clone())
            .or(snapshot.tun_stats.clone());
        let detail = if !cfg!(target_os = "macos") {
            Some("platform_unsupported".to_owned())
        } else if mode_state == ModeState::Conflict {
            Some(
                mode_detail
                    .clone()
                    .unwrap_or_else(|| "mode_conflict".to_owned()),
            )
        } else if enabled && !gateway_ready {
            Some("gateway_unavailable".to_owned())
        } else if mode_state == ModeState::Connected && !bridge_running {
            Some("bridge_not_started".to_owned())
        } else if mode_state == ModeState::Starting {
            Some("starting".to_owned())
        } else if mode_state == ModeState::Stopping {
            Some("stopping".to_owned())
        } else if mode_state == ModeState::Error {
            Some(mode_detail.clone().unwrap_or_else(|| "error".to_owned()))
        } else if mode_state == ModeState::Connected {
            Some("active".to_owned())
        } else {
            None
        };
        let bridge = snapshot.running.then(|| TransparentBridgeInfo {
            socket_path: snapshot.socket_path.clone().unwrap_or_default(),
            token_path: snapshot.token_path.clone().unwrap_or_default(),
            protocol_version: TRANSPARENT_IPC_VERSION,
        });
        Ok(TunStatus {
            platform_supported: cfg!(target_os = "macos"),
            enabled,
            bridge_running,
            gateway_ready,
            socket_path: snapshot.socket_path,
            token_path: snapshot.token_path,
            protocol_version: TRANSPARENT_IPC_VERSION,
            connected_clients: if native_active {
                1
            } else {
                snapshot.connected_clients
            },
            mode_state,
            mode_detail,
            detail,
            bridge,
            stats,
        })
    }

    /// Explicit per-address Packet Tunnel excluded routes derived from
    /// configured upstream/DNS literals. Private ranges are never bypassed.
    pub fn tun_excluded_routes(&self) -> NetworkResult<Vec<String>> {
        let profile = self.get_active_profile()?;
        Ok(Self::tun_excluded_ips_for_profile(&profile)?
            .into_iter()
            .map(|address| match address {
                IpAddr::V4(v4) => format!("{v4}/32"),
                IpAddr::V6(v6) => format!("{v6}/128"),
            })
            .collect())
    }

    fn persist_tun_intent(&self, enabled: bool) -> NetworkResult<()> {
        let mut config = self.store.load()?;
        if let Some(active_id) = config.active_profile.clone() {
            if let Some(profile) = config.profile_mut(&active_id) {
                if profile.inbound.tun_enabled != enabled {
                    profile.inbound.tun_enabled = enabled;
                    profile.revision = profile.revision.saturating_add(1);
                    profile.updated_at_ms = now_ms();
                    self.store.save(&config)?;
                }
            }
        }
        Ok(())
    }

    pub async fn system_proxy_status(&self) -> NetworkResult<SystemProxyStatus> {
        let status = self.runtime.status().await;
        self.system_proxy_status_async(&status).await
    }

    /// Persist the active profile's takeover intents without re-applying the
    /// runtime. Used by the unified takeover coordinator so only one intent is
    /// stored after a successful switch, while stop-service can keep a paused
    /// selection. Revision bumps only on a real change.
    pub fn set_inbound_takeover_intents(
        &self,
        system_proxy: bool,
        transparent: bool,
        tun: bool,
    ) -> NetworkResult<()> {
        let mut config = self.store.load()?;
        let Some(active_id) = config.active_profile.clone() else {
            return Ok(());
        };
        let Some(profile) = config.profile_mut(&active_id) else {
            return Ok(());
        };
        if profile.inbound.system_proxy == system_proxy
            && profile.inbound.transparent_enabled == transparent
            && profile.inbound.tun_enabled == tun
        {
            return Ok(());
        }
        profile.inbound.system_proxy = system_proxy;
        profile.inbound.transparent_enabled = transparent;
        profile.inbound.tun_enabled = tun;
        profile.revision = profile.revision.saturating_add(1);
        profile.updated_at_ms = now_ms();
        self.store.save(&config).map(|_| ())
    }

    /// Start the shared gateway into local-listener only mode. Persisted
    /// takeover intents are ignored; takeover mode application is a separate
    /// explicit step coordinated by the host.
    pub async fn connect_local_only(&self) -> NetworkResult<ConnectOutcome> {
        let _op = self.lock_control_state().await?;
        for mode in [
            NetworkMode::SystemProxy,
            NetworkMode::TransparentProxy,
            NetworkMode::Tun,
        ] {
            if self.mode_owns(mode) {
                return Err(NetworkError::new(
                    "network_mode_conflict",
                    "已有接管模式持有系统网络资源，请先停止该接管",
                ));
            }
        }
        let mut config = self.store.load()?;
        let mut profile = config
            .active()
            .cloned()
            .ok_or_else(|| NetworkError::new("no_active_profile", "当前没有激活的网络配置"))?;
        self.refresh_dynamic_outline_on_connect(&mut config, &mut profile)
            .await?;
        let status = self.apply_profile_to_runtime(&profile, true).await?;
        let system_proxy = self.system_proxy_status_async(&status).await?;
        Ok(ConnectOutcome {
            status,
            system_proxy,
            warnings: Vec::new(),
        })
    }

    pub async fn set_system_proxy(
        &self,
        enabled: bool,
        force: bool,
    ) -> NetworkResult<SystemProxyStatus> {
        let _op = self.lock_control_state().await?;
        let status = self.runtime.status().await;
        if enabled {
            let Some(target) = self.current_target(&status) else {
                return Err(NetworkError::new(
                    "gateway_not_running",
                    "请先启动本地代理，再接管系统代理",
                ));
            };
            self.mode_start(NetworkMode::SystemProxy, &EnvironmentOwnership::default())?;
            if self.spawn_watchdog {
                spawn_proxy_watchdog_process(&self.state_dir);
            }
            let manager = self.system_proxy.clone();
            let target_task = target.clone();
            let result = tokio::task::spawn_blocking(move || manager.enable(&target_task, force))
                .await
                .map_err(|error| {
                    NetworkError::with_detail(
                        "system_proxy_failed",
                        "系统代理任务失败",
                        error.to_string(),
                    )
                })?;
            if let Err(error) = result.map_err(NetworkError::from) {
                self.mode_fail_start(NetworkMode::SystemProxy, &error.message);
                return Err(error);
            }
            self.mode_confirm_connected(NetworkMode::SystemProxy);
        } else {
            self.mode_request_stop(NetworkMode::SystemProxy);
            let manager = self.system_proxy.clone();
            let result = tokio::task::spawn_blocking(move || manager.disable(force))
                .await
                .map_err(|error| {
                    NetworkError::with_detail(
                        "system_proxy_failed",
                        "系统代理任务失败",
                        error.to_string(),
                    )
                })?;
            if let Err(error) = result.map_err(NetworkError::from) {
                self.mode_fail_connected(NetworkMode::SystemProxy, &error.message);
                return Err(error);
            }
            self.mode_confirm_stopped(NetworkMode::SystemProxy);
        }
        // Persist the user's intent on the active profile without re-applying
        // the runtime (the takeover itself is already in effect). Bump the
        // revision so stale editors get a conflict instead of overwriting it.
        if let Ok(mut config) = self.store.load() {
            if let Some(active_id) = config.active_profile.clone() {
                if let Some(profile) = config.profile_mut(&active_id) {
                    if profile.inbound.system_proxy != enabled {
                        profile.inbound.system_proxy = enabled;
                        profile.revision = profile.revision.saturating_add(1);
                        profile.updated_at_ms = now_ms();
                        let _ = self.store.save(&config);
                    }
                }
            }
        }
        let status = self.runtime.status().await;
        self.system_proxy_status_async(&status).await
    }

    // ── probes ──────────────────────────────────────────────────

    fn recovery_options(
        &self,
        profile: &Profile,
    ) -> meshvia_gateway::runtime::recovery::RecoveryOptions {
        meshvia_gateway::runtime::recovery::RecoveryOptions {
            auto_select: profile.runtime.auto_select,
            fallback_direct: profile.runtime.fallback_direct,
            interval_seconds: self.effective_probe_interval(profile),
        }
    }

    fn effective_probe_interval(&self, profile: &Profile) -> u32 {
        let mut interval = profile.runtime.probe_interval_seconds.max(5);
        for group in profile.groups.iter().filter(|group| group.enabled) {
            interval = interval.min(group.interval_seconds.max(5));
        }
        interval
    }

    pub async fn probe_node(&self, node_id: &str) -> NetworkResult<GatewayProbe> {
        let _probe_guard = self.probe_lock.lock().await;
        self.secrets.begin_active_operation();
        let profile = self.get_active_profile()?;
        let compiled = compile_profile(&profile).map_err(issues_to_error)?;
        self.measure_node(&compiled, node_id, &profile.runtime.probe_target)
            .await
    }

    async fn measure_node(
        &self,
        compiled: &crate::compile::CompiledNetwork,
        node_id: &str,
        target: &str,
    ) -> NetworkResult<GatewayProbe> {
        use meshvia_gateway::proxy::ProxyHandshake;
        let outbound = compiled
            .node_outbound_ids
            .get(node_id)
            .and_then(|id| compiled.config.outbounds.iter().find(|o| &o.id == id))
            .ok_or_else(|| NetworkError::new("node_not_found", "节点不存在"))?;
        let recovery = self.runtime.recovery().map(|r| (r.epoch(), r));
        let connector = self.runtime.probe_connector(outbound).await?;
        let measurement = crate::probe::measure(connector.as_ref(), target).await;
        let checked_at_ms = now_ms();
        let (handshake, detail) = match measurement.result {
            Ok(ms) => {
                if let Some((epoch, health)) = recovery {
                    health.record_manual_success(epoch, &outbound.id, ms, checked_at_ms);
                }
                (ProxyHandshake::Available, "verified")
            }
            Err(error) => (error.handshake(), error.reason()),
        };
        let probe = GatewayProbe {
            outbound_id: Some(outbound.id.clone()),
            kind: outbound.kind.as_str().into(),
            target: measurement.target,
            available: measurement.result.is_ok(),
            handshake,
            tcp: measurement.result.is_ok(),
            udp: None,
            latency_ms: measurement.result.ok(),
            detail: detail.into(),
            checked_at_ms,
        };
        self.last_probes
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .insert(node_id.to_owned(), probe.clone());
        Ok(probe)
    }

    pub async fn probe_all(&self) -> NetworkResult<Vec<(String, GatewayProbe)>> {
        use futures_util::{stream, StreamExt, TryStreamExt};
        let _probe_guard = self.probe_lock.lock().await;
        self.secrets.begin_active_operation();
        let profile = self.get_active_profile()?;
        let compiled = compile_profile(&profile).map_err(issues_to_error)?;
        let target = &profile.runtime.probe_target;
        let compiled = &compiled;
        let jobs: Vec<_> = profile
            .nodes
            .iter()
            .filter(|node| node.enabled)
            .enumerate()
            .map(|(index, node)| async move {
                let probe = self.measure_node(compiled, &node.id, target).await?;
                Ok::<_, NetworkError>((index, (node.id.clone(), probe)))
            })
            .collect();
        let mut completed: Vec<_> = stream::iter(jobs).buffer_unordered(6).try_collect().await?;
        completed.sort_unstable_by_key(|(index, _)| *index);
        let results = completed.into_iter().map(|(_, entry)| entry).collect();
        *self
            .last_probe_at_ms
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(now_ms());
        Ok(results)
    }

    fn record_traffic(&self, snapshot: &ConnectionSnapshot) {
        let mut totals = self
            .traffic_totals
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        let at_ms = snapshot.sampled_at_ms;
        if let Some(last) = totals.back() {
            if at_ms < last.at_ms || at_ms - last.at_ms > 4000 {
                totals.clear();
            } else if at_ms - last.at_ms < 500 {
                return;
            }
        }
        if totals.len() == 61 {
            totals.pop_front();
        }
        totals.push_back(ProxyTrafficSample {
            at_ms,
            down: snapshot.stats.download_bytes,
            up: snapshot.stats.upload_bytes,
        });
    }

    fn proxy_traffic(&self, now: u64) -> Vec<ProxyTrafficSample> {
        let totals = self
            .traffic_totals
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        totals
            .iter()
            .zip(totals.iter().skip(1))
            .filter(|(_, b)| b.at_ms <= now && now - b.at_ms < 60_000)
            .map(|(a, b)| {
                let elapsed = b.at_ms - a.at_ms;
                ProxyTrafficSample {
                    at_ms: b.at_ms,
                    down: b.down.saturating_sub(a.down).saturating_mul(1000) / elapsed,
                    up: b.up.saturating_sub(a.up).saturating_mul(1000) / elapsed,
                }
            })
            .collect()
    }

    // ── quotas ──────────────────────────────────────────────────

    pub async fn enforce_quotas(&self) -> NetworkResult<()> {
        if self.runtime.status().await.state != GatewayState::Running {
            return Ok(());
        }
        let snapshot = self.runtime.connections();
        self.record_traffic(&snapshot);
        let now = now_ms();
        let meta = self
            .quota_meta
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if meta.is_empty() {
            return Ok(());
        }
        let mut newly_blocked: Vec<String> = Vec::new();
        let mut any_unblocked = false;
        {
            let mut state = self
                .quota_state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for (policy_id, (quota, period)) in &meta {
                let entry = state
                    .entry(policy_id.clone())
                    .or_insert_with(|| QuotaRuntimeState {
                        quota: *quota,
                        period: *period,
                        period_start_ms: now,
                        used_bytes: 0,
                        seen: BTreeMap::new(),
                        blocked: false,
                    });
                if entry.quota != *quota || entry.period != *period {
                    entry.quota = *quota;
                    entry.period = *period;
                    entry.period_start_ms = now;
                    entry.used_bytes = 0;
                    entry.seen.clear();
                    if entry.blocked {
                        entry.blocked = false;
                        any_unblocked = true;
                    }
                }
                if now.saturating_sub(entry.period_start_ms)
                    >= period.seconds().saturating_mul(1000)
                {
                    entry.period_start_ms = now;
                    entry.used_bytes = 0;
                    entry.seen.clear();
                    if entry.blocked {
                        entry.blocked = false;
                        any_unblocked = true;
                    }
                }
                let mut delta = 0u64;
                let mut active_ids = BTreeSet::new();
                for conn in snapshot
                    .connections
                    .iter()
                    .filter(|conn| conn.app_policy_id.as_deref() == Some(policy_id.as_str()))
                {
                    active_ids.insert(conn.id);
                    let total = conn.upload_bytes.saturating_add(conn.download_bytes);
                    let previous = entry.seen.get(&conn.id).copied().unwrap_or(0);
                    if total > previous {
                        delta = delta.saturating_add(total - previous);
                        entry.seen.insert(conn.id, total);
                    }
                }
                entry.seen.retain(|id, _| active_ids.contains(id));
                entry.used_bytes = entry.used_bytes.saturating_add(delta);
                if entry.used_bytes >= entry.quota && !entry.blocked {
                    entry.blocked = true;
                    newly_blocked.push(policy_id.clone());
                }
            }
        }
        if newly_blocked.is_empty() && !any_unblocked {
            return Ok(());
        }
        // Disconnect active connections of newly blocked policies.
        for policy_id in &newly_blocked {
            for conn in snapshot
                .connections
                .iter()
                .filter(|conn| conn.app_policy_id.as_deref() == Some(policy_id.as_str()))
                .filter(|conn| conn.status == ConnectionStatus::Active)
            {
                self.runtime.disconnect_connection(conn.id);
            }
        }
        // Re-apply the compiled active profile with quota overrides.
        let profile = self.get_active_profile()?;
        let compiled = compile_profile(&profile).map_err(issues_to_error)?;
        let mut gateway_config = compiled.config;
        gateway_config.enabled = true;
        self.apply_quota_overrides(&mut gateway_config);
        let _ = self
            .runtime
            .apply_with_recovery(gateway_config, Some(self.recovery_options(&profile)))
            .await;
        Ok(())
    }

    pub async fn reset_policy_quota(&self, policy_id: &str) -> NetworkResult<NativeConfig> {
        let _op = self.lock_control_state().await?;
        {
            let mut state = self
                .quota_state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some(entry) = state.get_mut(policy_id) {
                entry.used_bytes = 0;
                entry.seen.clear();
                entry.period_start_ms = now_ms();
                entry.blocked = false;
            }
        }
        let profile = self.get_active_profile()?;
        if self.runtime.status().await.state == GatewayState::Running {
            let compiled = compile_profile(&profile).map_err(issues_to_error)?;
            let mut gateway_config = compiled.config;
            gateway_config.enabled = true;
            self.apply_quota_overrides(&mut gateway_config);
            self.runtime
                .apply_with_recovery(gateway_config, Some(self.recovery_options(&profile)))
                .await
                .map_err(NetworkError::from)?;
        }
        self.store.load()
    }

    // ── views ───────────────────────────────────────────────────

    async fn build_proxy_view(&self) -> NetworkResult<ProxyCenterView> {
        let config = self.store.load()?;
        let profile = config
            .active()
            .cloned()
            .ok_or_else(|| NetworkError::new("no_active_profile", "当前没有激活的网络配置"))?;
        let status = self.runtime.status().await;
        let system_proxy = self.system_proxy_status_async(&status).await?;
        let compiled = compile_profile(&profile).ok();
        let probes = self
            .last_probes
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let health = self.runtime.recovery();
        let nodes: Vec<ProxyNodeView> = profile
            .nodes
            .iter()
            .map(|node| ProxyNodeView {
                id: node.id.clone(),
                label: node.label.clone(),
                protocol: node.protocol,
                host: node.host.clone(),
                port: node.port,
                method: node.method.clone(),
                tls_sni: node.tls_sni.clone(),
                enabled: node.enabled,
                favorite: node.favorite,
                tags: node.tags.clone(),
                subscription_id: node.subscription_id.clone(),
                source: node.source.clone(),
                has_secret: node.secret_ref.is_some(),
                health: compiled
                    .as_ref()
                    .and_then(|item| item.node_outbound_ids.get(&node.id))
                    .and_then(|id| health.as_ref()?.node_health(id)),
                gateway_id: compiled
                    .as_ref()
                    .and_then(|item| item.node_outbound_ids.get(&node.id).cloned()),
                probe: probes.get(&node.id).cloned(),
            })
            .collect();
        let subscriptions = profile
            .subscriptions
            .iter()
            .map(|sub| SubscriptionView {
                id: sub.id.clone(),
                name: sub.name.clone(),
                kind: sub.kind,
                source_label: sub.source_label.clone(),
                enabled: sub.enabled,
                auto_refresh: sub.auto_refresh,
                refresh_interval_hours: sub.refresh_interval_hours,
                updated_at_ms: sub.updated_at_ms,
                last_error: sub.last_error.clone(),
                usage: sub.usage.clone(),
                node_count: profile
                    .nodes
                    .iter()
                    .filter(|node| node.subscription_id.as_deref() == Some(sub.id.as_str()))
                    .count(),
                available_count: profile
                    .nodes
                    .iter()
                    .filter(|node| {
                        node.subscription_id.as_deref() == Some(sub.id.as_str()) && node.enabled
                    })
                    .count(),
                unsupported_nodes: sub.unsupported_nodes,
            })
            .collect();
        let mut blocking_issues = profile.blocking_issues();
        if let Err(issues) = compile_profile(&profile) {
            for issue in issues {
                if !blocking_issues
                    .iter()
                    .any(|existing| existing.code == issue.code && existing.field == issue.field)
                {
                    blocking_issues.push(issue);
                }
            }
        }
        Ok(ProxyCenterView {
            recovery: self.runtime.recovery_view(),
            profile_id: profile.id.clone(),
            profile_name: profile.name.clone(),
            revision: profile.revision,
            mode: profile.runtime.mode.as_str().to_owned(),
            default_target: profile.runtime.default_target.clone(),
            default_target_label: profile.runtime.default_target.label(&profile),
            nodes,
            groups: profile.groups.clone(),
            subscriptions,
            app_ingresses: self.runtime.app_ingress_status(),
            gateway: status,
            system_proxy,
            probe_target: profile.runtime.probe_target.clone(),
            probe_interval_seconds: profile.runtime.probe_interval_seconds,
            import_issues: profile.import_issues.clone(),
            blocking_issues,
            last_probe_at_ms: *self
                .last_probe_at_ms
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()),
        })
    }

    pub async fn proxy_center(&self) -> NetworkResult<ProxyCenterView> {
        self.build_proxy_view().await
    }

    pub async fn overview(&self) -> NetworkResult<NetworkOverview> {
        let view = self.build_proxy_view().await?;
        let profile = self.get_active_profile()?;
        let connections = self.runtime.connections();
        let (latest, upload_rate, download_rate) = {
            let observer = self
                .observer
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let upload: u64 = observer
                .latest
                .traffic
                .iter()
                .map(|item| item.upload_bytes_per_sec)
                .sum();
            let download: u64 = observer
                .latest
                .traffic
                .iter()
                .map(|item| item.download_bytes_per_sec)
                .sum();
            (observer.latest.clone(), upload, download)
        };
        let gateway_stats = connections.stats.clone();
        Ok(NetworkOverview {
            proxy_traffic: self.proxy_traffic(now_ms()),
            profile_id: profile.id.clone(),
            profile_name: profile.name.clone(),
            revision: profile.revision,
            mode: profile.runtime.mode.as_str().to_owned(),
            default_target_label: profile.runtime.default_target.label(&profile),
            gateway: view.gateway,
            connections: gateway_stats,
            system_proxy: view.system_proxy,
            app_ingress_count: view.app_ingresses.len(),
            app_ingress_active: view.app_ingresses.iter().map(|item| item.active).sum(),
            observed_connections: latest.coverage.connection_count,
            observed_processes: latest.coverage.process_count,
            upload_bytes_per_sec: upload_rate,
            download_bytes_per_sec: download_rate,
            blocking_issues: view.blocking_issues.clone(),
            warning_count: profile
                .import_issues
                .iter()
                .filter(|issue| !issue.is_blocking())
                .count(),
            probe_target: view.probe_target.clone(),
            dns_cache_entries: self.dns.cache_len(),
        })
    }

    pub async fn apps_view(&self) -> NetworkResult<AppsView> {
        let profile = self.get_active_profile()?;
        let runtime_status = self.runtime.status().await;
        let ingresses = self.runtime.app_ingress_status();
        let ingress_by_id: BTreeMap<String, AppIngressRuntimeView> = ingresses
            .into_iter()
            .map(|item| (item.id.clone(), item))
            .collect();
        let quota = self
            .quota_state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let mut gateway_connections = self.runtime.connections();

        let mut policies = Vec::new();
        for policy in &profile.app_policies {
            let runtime = ingress_by_id.get(&policy.id);
            let active_connections = runtime
                .map(|item| item.active.saturating_add(item.transparent_active))
                .unwrap_or(0);
            let accepted = runtime
                .map(|item| item.accepted.saturating_add(item.transparent_accepted))
                .unwrap_or(0);
            let status = if !policy.enabled {
                "disabled".to_owned()
            } else if runtime_status.state != GatewayState::Running {
                "configured".to_owned()
            } else if runtime.is_none() {
                "unavailable".to_owned()
            } else if quota.get(&policy.id).is_some_and(|entry| entry.blocked) {
                "quota_exceeded".to_owned()
            } else if active_connections > 0 {
                "active".to_owned()
            } else {
                "configured".to_owned()
            };
            let listen = runtime
                .and_then(|item| item.listen)
                .map(|addr| addr.to_string());
            let planned_port = profile.inbound.mixed_port;
            let planned_listen =
                (policy.enabled && planned_port != 0).then(|| format!("127.0.0.1:{planned_port}"));
            let launch_listen = runtime
                .and_then(|item| item.listen)
                .map(|addr| (addr.ip().to_string(), addr.port()))
                .or_else(|| {
                    (policy.enabled && planned_port != 0)
                        .then(|| ("127.0.0.1".to_owned(), planned_port))
                });
            let launch_env = launch_listen.map(|(ip, port)| {
                crate::apps::app_proxy_environment_text(&policy.identity_key, &ip, port)
            });
            let quota_entry = quota.get(&policy.id);
            let quota_view = PolicyQuotaView {
                quota_bytes: policy.quota_bytes,
                period: policy.quota_period,
                used_bytes: quota_entry.map(|entry| entry.used_bytes).unwrap_or(0),
                period_start_ms: quota_entry.map(|entry| entry.period_start_ms).unwrap_or(0),
                exceeded: quota_entry.map(|entry| entry.blocked).unwrap_or(false),
            };
            let policy_connections: Vec<&meshvia_gateway::connections::ConnectionView> =
                gateway_connections
                    .connections
                    .iter()
                    .filter(|conn| conn.app_policy_id.as_deref() == Some(policy.id.as_str()))
                    .collect();
            policies.push(AppPolicyView {
                id: policy.id.clone(),
                identity_key: policy.identity_key.clone(),
                label: policy.label.clone(),
                mode: policy.mode,
                target_label: policy.target.as_ref().map(|target| target.label(&profile)),
                enabled: policy.enabled,
                status,
                listen,
                planned_listen,
                accepted,
                active_connections,
                upload_limit_kbps: policy.upload_limit_kbps,
                download_limit_kbps: policy.download_limit_kbps,
                max_connections: policy.max_connections,
                quota: quota_view,
                launch_env,
                rules: policy.rules.clone(),
                route_after_rules_label: policy
                    .route_after_rules
                    .as_ref()
                    .map(|target| target.label(&profile)),
                last_connection: policy_connections
                    .iter()
                    .copied()
                    .max_by_key(|conn| (conn.started_at_ms, conn.id))
                    .map(app_policy_connection_view),
                last_success: policy_connections
                    .iter()
                    .copied()
                    .filter(|conn| {
                        matches!(
                            conn.status,
                            ConnectionStatus::Active | ConnectionStatus::Closed
                        ) && conn.upload_bytes > 0
                            && conn.download_bytes > 0
                    })
                    .max_by_key(|conn| (conn.started_at_ms, conn.id))
                    .map(app_policy_connection_view),
                created_at_ms: policy.created_at_ms,
                updated_at_ms: policy.updated_at_ms,
            });
        }
        // Observed applications derived from the latest system snapshot.
        let (latest, coverage) = {
            let observer = self
                .observer
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (observer.latest.clone(), observer.latest.coverage.clone())
        };
        let mut observed: BTreeMap<String, ObservedAppSummary> = BTreeMap::new();
        for connection in &latest.connections {
            let key = connection
                .app_key
                .clone()
                .unwrap_or_else(|| "unknown".to_owned());
            let label = connection
                .app_label
                .clone()
                .or_else(|| connection.process_name.clone())
                .unwrap_or_else(|| "未知应用".to_owned());
            let entry = observed
                .entry(key.clone())
                .or_insert_with(|| ObservedAppSummary {
                    active_exits: BTreeSet::new(),
                    app_key: key.clone(),
                    label: label.clone(),
                    active_connections: 0,
                    connections: 0,
                    upload_bytes: 0,
                    download_bytes: 0,
                    pids: Vec::new(),
                    controllable: false,
                });
            entry.connections += 1;
            if connection.state != "LISTEN" && connection.remote_addr != "*" {
                entry.active_connections += 1;
            }
            entry.upload_bytes = entry.upload_bytes.saturating_add(connection.upload_bytes);
            entry.download_bytes = entry
                .download_bytes
                .saturating_add(connection.download_bytes);
            if let Some(pid) = connection.pid {
                if !entry.pids.contains(&pid) {
                    entry.pids.push(pid);
                }
            }
        }
        // Apps with an explicit policy are controllable through their ingress.
        for summary in observed.values_mut() {
            summary.controllable = profile
                .app_policies
                .iter()
                .any(|policy| policy.enabled && policy.identity_key == summary.app_key);
        }
        // Keep device totals. Attach routing evidence only through an exact
        // live socket match or the identity supplied by the gateway ingress.
        if let Some(listen) = runtime_status.listen {
            let mut snapshot = latest;
            merge_mixed_observations(&mut gateway_connections, &mut snapshot, listen);
        }
        for conn in &gateway_connections.connections {
            if conn.status != ConnectionStatus::Active
                || conn.upload_bytes == 0
                || conn.download_bytes == 0
            {
                continue;
            }
            if let (Some(key), Some(exit)) = (&conn.app_key, &conn.outbound_label) {
                if let Some(app) = observed.get_mut(key) {
                    app.active_exits.insert(exit.clone());
                }
            }
        }
        // Gateway-controlled connections mark their policy as controllable.
        for conn in &gateway_connections.connections {
            if let Some(policy_id) = conn.app_policy_id.as_deref() {
                if let Some(policy) = profile.app_policies.iter().find(|p| p.id == policy_id) {
                    let entry = observed
                        .entry(policy.identity_key.clone())
                        .or_insert_with(|| ObservedAppSummary {
                            active_exits: BTreeSet::new(),
                            app_key: policy.identity_key.clone(),
                            label: policy.label.clone(),
                            active_connections: 0,
                            connections: 0,
                            upload_bytes: 0,
                            download_bytes: 0,
                            pids: Vec::new(),
                            controllable: true,
                        });
                    entry.controllable = true;
                }
            }
        }
        let mut observed_apps: Vec<ObservedAppSummary> = observed.into_values().collect();
        observed_apps.sort_by(|left, right| {
            (right.upload_bytes + right.download_bytes)
                .cmp(&(left.upload_bytes + left.download_bytes))
        });
        Ok(AppsView {
            profile_id: profile.id.clone(),
            policies,
            observed_apps,
            coverage,
        })
    }

    // ── observation & processes ────────────────────────────────

    /// Blocking sample (runs netstat/nettop/ps). Call from a blocking thread.
    pub fn sample_observation_blocking(&self) -> ObservationSnapshot {
        let hints_map = self.dns.cache_hints();
        let hints: BTreeMap<IpAddr, DnsHint> = hints_map
            .into_iter()
            .map(|(ip, domain)| (ip, DnsHint { domain }))
            .collect();
        // While the transparent App Proxy system extension is routing system
        // traffic, `nettop` can block inside NetworkStatistics. Skip only the
        // traffic pass; netstat/lsof observation stays available.
        let transparent_active = self.transparent_bridge_status().running
            || self
                .store
                .load()
                .ok()
                .and_then(|config| config.active().map(|p| p.inbound.transparent_enabled))
                .unwrap_or(false);
        let mut observer = self
            .observer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let snapshot = observer
            .observer
            .sample_with_options(&hints, transparent_active);
        observer.latest = snapshot.clone();
        observer.last_sampled_ms = snapshot.sampled_at_ms;
        snapshot
    }

    pub async fn observe_now(self: &Arc<Self>) -> ObservationSnapshot {
        let service = self.clone_for_blocking();
        tokio::task::spawn_blocking(move || service.sample_observation_blocking())
            .await
            .unwrap_or_else(|_| self.cached_observation())
    }

    fn cached_observation(&self) -> ObservationSnapshot {
        self.observer
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .latest
            .clone()
    }

    fn clone_for_blocking(self: &Arc<Self>) -> Arc<Self> {
        self.clone()
    }

    pub fn system_observation(&self) -> ObservationSnapshot {
        self.cached_observation()
    }

    pub async fn connections_view(self: &Arc<Self>) -> UnifiedConnectionsView {
        // Refresh the system snapshot if it is older than the observer period
        // so users do not have to wait for the background loop.
        let stale = {
            let observer = self
                .observer
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            observer.last_sampled_ms == 0
                || now_ms().saturating_sub(observer.last_sampled_ms) > 2_500
        };
        let system = if stale {
            let service = self.clone_for_blocking();
            match tokio::task::spawn_blocking(move || service.sample_observation_blocking()).await {
                Ok(snapshot) => snapshot,
                Err(_) => self.cached_observation(),
            }
        } else {
            self.cached_observation()
        };
        let mut gateway = self.runtime.connections();
        let mut system = system;
        let listen = self.runtime.status().await.listen;
        if let Some(listen) = listen {
            merge_mixed_observations(&mut gateway, &mut system, listen);
        }
        let mut limitations = system.coverage.limitations.clone();
        limitations.extend(gateway.limitations.clone());
        limitations.push("代理连接与系统观测连接分别来自网关追踪器与系统套接字枚举；匹配当前混合入口和客户端地址、端口的已建立 TCP 回环重复视图已归并，其余各自保留".to_owned());
        UnifiedConnectionsView {
            gateway,
            system,
            sampled_at_ms: now_ms(),
            limitations,
        }
    }

    /// 断开指定网关连接。返回是否真的取消了仍在进行的连接；
    /// 系统观测连接不可通过网关断开，也不存在虚构的控制入口。
    pub fn disconnect_connection(&self, id: u64) -> bool {
        self.runtime.disconnect_connection(id)
    }

    /// Disconnect every active gateway connection attributed to one stable
    /// application identity (by connection app key or the active policy id).
    pub fn disconnect_app_connections(&self, app_key: &str) -> usize {
        let key = app_key.trim();
        if key.is_empty() || key.len() > 512 || key.chars().any(char::is_control) {
            return 0;
        }
        let policy_id = self.get_active_profile().ok().and_then(|profile| {
            profile
                .app_policies
                .into_iter()
                .find(|policy| policy.identity_key == key)
                .map(|policy| policy.id)
        });
        let snapshot = self.runtime.connections();
        let mut count = 0;
        for conn in snapshot.connections {
            if conn.status != ConnectionStatus::Active {
                continue;
            }
            let matches = conn.app_key.as_deref() == Some(key)
                || policy_id
                    .as_deref()
                    .is_some_and(|id| conn.app_policy_id.as_deref() == Some(id));
            if matches && self.runtime.disconnect_connection(conn.id) {
                count += 1;
            }
        }
        count
    }

    pub fn processes_view(&self) -> ProcessPageView {
        let inventory = match list_processes() {
            Ok(inventory) => inventory,
            Err(error) => ProcessInventory {
                processes: Vec::new(),
                total: 0,
                sampled_at_ms: now_ms(),
                self_uid: 0,
                limitations: vec![format!("进程清单不可用：{error}")],
            },
        };
        let (latest, last_sampled) = {
            let observer = self
                .observer
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            (observer.latest.clone(), observer.last_sampled_ms)
        };
        let mut connection_counts: BTreeMap<u32, usize> = BTreeMap::new();
        let mut app_keys: BTreeMap<u32, String> = BTreeMap::new();
        let mut app_labels: BTreeMap<u32, String> = BTreeMap::new();
        for connection in &latest.connections {
            if connection.state == "LISTEN" || connection.remote_addr == "*" {
                continue;
            }
            if let Some(pid) = connection.pid {
                *connection_counts.entry(pid).or_insert(0) += 1;
                if let Some(key) = &connection.app_key {
                    app_keys.entry(pid).or_insert_with(|| key.clone());
                }
                if let Some(label) = &connection.app_label {
                    app_labels.entry(pid).or_insert_with(|| label.clone());
                }
            }
        }
        let mut limitations = inventory.limitations.clone();
        limitations.extend(latest.coverage.limitations.clone());
        ProcessPageView {
            inventory,
            traffic: latest.traffic,
            connection_counts,
            app_keys,
            app_labels,
            sampled_at_ms: last_sampled.max(latest.sampled_at_ms),
            limitations,
        }
    }

    pub async fn terminate_process(
        &self,
        request: TerminateRequest,
    ) -> NetworkResult<TerminateResult> {
        tokio::task::spawn_blocking(move || terminate_process(&request))
            .await
            .map_err(|error| {
                NetworkError::with_detail(
                    "process_terminate_failed",
                    "进程操作任务失败",
                    error.to_string(),
                )
            })?
            .map_err(|message| NetworkError::new("process_terminate_failed", message))
    }

    // ── DNS ─────────────────────────────────────────────────────

    pub async fn dns_lookup(&self, host: &str) -> NetworkResult<DnsLookupResult> {
        self.dns.lookup(host).await
    }

    pub fn dns_state(&self) -> DnsStateView {
        DnsStateView {
            config: self.dns.config(),
            cache_entries: self.dns.cache_len(),
            cache_hits: self.dns.stats.cache_hits.load(Ordering::Relaxed),
            cache_misses: self.dns.stats.cache_misses.load(Ordering::Relaxed),
            queries: self.dns.stats.queries.load(Ordering::Relaxed),
            ingress: self.runtime.dns_ingress_stats(),
            recent: self.runtime.dns_recent_decisions(),
        }
    }

    pub fn clear_dns_cache(&self) {
        self.dns.clear_cache();
    }

    // ── HTTPS debug / MITM ─────────────────────────────────────

    pub fn https_debug_view(&self) -> HttpsDebugView {
        self.runtime.https_debug().view()
    }

    pub async fn generate_https_debug_ca(&self) -> NetworkResult<HttpsDebugView> {
        let _op = self.lock_control_state().await?;
        self.secrets.begin_active_operation();
        let ca = Arc::new(DebugCa::generate().map_err(NetworkError::from)?);
        let payload = serde_json::json!({
            "cert_pem": ca.cert_pem(),
            "key_pem": ca.key_pem().as_str(),
        })
        .to_string();
        let store = self.secrets.clone();
        tokio::task::spawn_blocking(move || store.set(CA_SECRET_REFERENCE, &payload))
            .await
            .map_err(|error| {
                NetworkError::with_detail(
                    "secret_store_failed",
                    "保存调试 CA 失败",
                    error.to_string(),
                )
            })??;
        self.runtime.https_debug().install_ca(ca);
        Ok(self.runtime.https_debug().view())
    }

    pub async fn remove_https_debug_ca(&self) -> NetworkResult<HttpsDebugView> {
        let _op = self.lock_control_state().await?;
        self.runtime.https_debug().remove_ca();
        let store = self.secrets.clone();
        tokio::task::spawn_blocking(move || store.delete(CA_SECRET_REFERENCE))
            .await
            .map_err(|error| {
                NetworkError::with_detail(
                    "secret_store_failed",
                    "删除调试 CA 失败",
                    error.to_string(),
                )
            })??;
        Ok(self.runtime.https_debug().view())
    }

    pub fn https_debug_requests(&self) -> Vec<HttpRequestView> {
        self.runtime.https_debug().requests()
    }

    pub fn clear_https_debug_capture(&self) -> usize {
        let runtime = self.runtime.https_debug();
        let before = runtime.capture().count();
        runtime.clear_capture();
        before
    }

    // ── Surge modules (transactional registry) ─────────────────

    fn modules_path(&self) -> PathBuf {
        self.state_dir.join("modules.json")
    }

    fn persist_modules(&self, registry: &ModuleRegistry) -> NetworkResult<()> {
        let payload = serde_json::json!({
            "version": 1,
            "modules": registry.installed(),
        });
        let bytes = serde_json::to_vec_pretty(&payload).map_err(|error| {
            NetworkError::with_detail(
                "module_serialize_failed",
                "序列化模块注册表失败",
                error.to_string(),
            )
        })?;
        let path = self.modules_path();
        let temp = path.with_extension("json.tmp");
        {
            use std::io::Write;
            let mut file = std::fs::OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(&temp)
                .map_err(|error| {
                    NetworkError::with_detail(
                        "module_persist_failed",
                        "写入模块注册表失败",
                        error.to_string(),
                    )
                })?;
            file.write_all(&bytes).map_err(|error| {
                NetworkError::with_detail(
                    "module_persist_failed",
                    "写入模块注册表失败",
                    error.to_string(),
                )
            })?;
            file.sync_all().map_err(|error| {
                NetworkError::with_detail(
                    "module_persist_failed",
                    "同步模块注册表失败",
                    error.to_string(),
                )
            })?;
        }
        std::fs::rename(&temp, &path).map_err(|error| {
            let _ = std::fs::remove_file(&temp);
            NetworkError::with_detail(
                "module_persist_failed",
                "保存模块注册表失败",
                error.to_string(),
            )
        })?;
        Ok(())
    }

    fn restore_modules_sync(&self) {
        let path = self.modules_path();
        let Ok(bytes) = std::fs::read(&path) else {
            return;
        };
        let modules: Vec<InstalledModule> =
            match serde_json::from_slice::<serde_json::Value>(&bytes)
                .ok()
                .and_then(|value| value.get("modules").cloned())
                .and_then(|value| serde_json::from_value(value).ok())
            {
                Some(modules) => modules,
                None => {
                    self.startup_warnings
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .push("模块注册表损坏，已忽略（未启用任何模块）".to_owned());
                    return;
                }
            };
        let mut registry = ModuleRegistry::default();
        for module in modules {
            registry.upsert(module);
        }
        // A module that can no longer activate must not be enabled silently;
        // disable it and recompute the rest.
        if registry.recompute().is_err() {
            let mut fixed = ModuleRegistry::default();
            for mut module in registry.installed().to_vec() {
                module.enabled = false;
                module.error = Some("启动恢复时模块无法启用，已停用".to_owned());
                fixed.upsert(module);
            }
            let _ = fixed.recompute();
            let _ = self.runtime.https_debug().replace_modules(fixed.clone());
            let _ = self.persist_modules(&fixed);
            self.startup_warnings
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .push("部分模块启动恢复失败，已停用并保留错误信息".to_owned());
            return;
        }
        let _ = self.runtime.https_debug().replace_modules(registry);
    }

    pub fn module_view(&self) -> ModuleSetView {
        let registry = self.runtime.https_debug().modules();
        let installed = registry.installed();
        let active_ids: BTreeSet<&str> = registry
            .active()
            .iter()
            .map(|module| module.id.as_str())
            .collect();
        ModuleSetView {
            modules: installed
                .iter()
                .map(|module| {
                    let caps = module_capabilities(&module.manifest);
                    ModuleEntryView {
                        id: module.id.clone(),
                        name: module.name.clone(),
                        enabled: module.enabled,
                        active: active_ids.contains(module.id.as_str()),
                        hosts: module.manifest.mitm_hosts.clone(),
                        rules: module.manifest.rules.len(),
                        scripts: module.manifest.scripts.len(),
                        unsupported: module.manifest.unsupported.len(),
                        external_resources: module.manifest.external_resources.clone(),
                        effective: caps.effective,
                        preview_only: caps.preview_only,
                        rule_status: caps.rule_status,
                        header_status: caps.header_status,
                        error: module.error.clone(),
                    }
                })
                .collect(),
            active: active_ids.len(),
        }
    }

    pub fn preview_module(&self, text: &str) -> NetworkResult<ModulePreviewView> {
        let manifest = parse_module(text).map_err(NetworkError::from)?;
        let authorized = self.runtime.https_debug().settings().authorized_hosts;
        let preview = module_preview(&manifest, &authorized);
        Ok(ModulePreviewView {
            name: preview.manifest.name.clone(),
            description: preview.manifest.description.clone(),
            rule_lines: preview.rule_lines.clone(),
            requested_hosts: preview.requested_hosts.clone(),
            unauthorized_hosts: preview.unauthorized_hosts.clone(),
            script_previews: preview
                .script_previews
                .iter()
                .map(|script| ModuleScriptPreviewView {
                    name: script.name.clone(),
                    stage: script.stage.clone(),
                    supported: script.supported,
                    notes: script.notes.clone(),
                })
                .collect(),
            external_resources: preview.manifest.external_resources.clone(),
            unsupported: manifest
                .unsupported
                .iter()
                .map(|line| ModuleUnsupportedView {
                    line: line.line,
                    text: line.text.clone(),
                    reason: line.reason.clone(),
                })
                .collect(),
            effective: preview.effective.clone(),
            preview_only: preview.preview_only.clone(),
            rule_status: preview.rule_status.clone(),
            header_status: preview.header_status.clone(),
            can_enable: preview.can_enable,
            blockers: preview.blockers.clone(),
            warnings: preview.warnings.clone(),
        })
    }

    pub async fn import_module(&self, text: &str) -> NetworkResult<ModuleSetView> {
        let _op = self.lock_control_state().await?;
        let manifest = parse_module(text).map_err(NetworkError::from)?;
        let id = format!("m-{}", manifest.name);
        let module = InstalledModule {
            id: id.clone(),
            name: manifest.name.clone(),
            enabled: false,
            manifest,
            approved_external: Vec::new(),
            imported_at_ms: now_ms(),
            error: None,
        };
        let previous = self.runtime.https_debug().modules();
        let mut registry = previous.clone();
        registry.upsert(module);
        self.runtime
            .https_debug()
            .replace_modules(registry.clone())
            .map_err(NetworkError::from)?;
        if let Err(error) = self.persist_modules(&registry) {
            let _ = self.runtime.https_debug().replace_modules(previous);
            return Err(error);
        }
        Ok(self.module_view())
    }

    pub async fn set_module_enabled(
        &self,
        id: &str,
        enabled: bool,
    ) -> NetworkResult<ModuleSetView> {
        let _op = self.lock_control_state().await?;
        let previous = self.runtime.https_debug().modules();
        let Some(module) = previous
            .installed()
            .iter()
            .find(|module| module.id == id)
            .cloned()
        else {
            return Err(NetworkError::new("module_not_found", "模块不存在"));
        };
        let mut updated = module;
        updated.enabled = enabled;
        let mut registry = previous.clone();
        registry.upsert(updated);
        // Activation is atomic: a failed recompute leaves the old set active.
        self.runtime
            .https_debug()
            .replace_modules(registry.clone())
            .map_err(NetworkError::from)?;
        // Persistence failure rolls back the runtime registry too, so the
        // active behaviour and the persisted state cannot diverge.
        if let Err(error) = self.persist_modules(&registry) {
            let _ = self.runtime.https_debug().replace_modules(previous);
            return Err(error);
        }
        Ok(self.module_view())
    }

    pub async fn remove_module(&self, id: &str) -> NetworkResult<ModuleSetView> {
        let _op = self.lock_control_state().await?;
        let previous = self.runtime.https_debug().modules();
        let mut registry = previous.clone();
        if !registry.remove(id) {
            return Err(NetworkError::new("module_not_found", "模块不存在"));
        }
        self.runtime
            .https_debug()
            .replace_modules(registry.clone())
            .map_err(NetworkError::from)?;
        if let Err(error) = self.persist_modules(&registry) {
            let _ = self.runtime.https_debug().replace_modules(previous);
            return Err(error);
        }
        Ok(self.module_view())
    }

    // ── AI upstream correlation ────────────────────────────────

    fn ai_ingress_listen(&self) -> Option<std::net::SocketAddr> {
        self.runtime
            .app_ingress_status()
            .into_iter()
            .find(|item| item.id == "ai_gateway")
            .and_then(|item| item.listen)
    }

    pub fn ai_shim_url(&self) -> Option<String> {
        self.ai_shim_addr
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .map(|addr| format!("http://{addr}"))
    }

    pub fn ai_correlation_view(&self) -> NetworkResult<AiCorrelationView> {
        let profile = self.get_active_profile().ok();
        let enabled = profile
            .as_ref()
            .map(|profile| profile.ai_routing.enabled)
            .unwrap_or(false);
        let snapshot = self.runtime.connections();
        let live: BTreeMap<u64, &meshvia_gateway::connections::ConnectionView> = snapshot
            .connections
            .iter()
            .map(|connection| (connection.id, connection))
            .collect();
        let correlations: Vec<AiCorrelation> = self
            .ai_correlations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .rev()
            .map(|correlation| {
                let mut refreshed = correlation.clone();
                for link in refreshed.connections.iter_mut() {
                    if let Some(connection) = live.get(&link.connection_id) {
                        *link = link_from_connection(connection);
                    }
                }
                refreshed
            })
            .collect();
        let in_flight: Vec<AiInFlightView> = self
            .ai_pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .values()
            .map(|pending| AiInFlightView {
                request_id: pending.request_id.clone(),
                client: pending.client.clone(),
                route: pending.route.clone(),
                provider_id: pending.provider_id.clone(),
                provider_name: pending.provider_name.clone(),
                provider_hosts: pending.provider_hosts.clone(),
                started_at_ms: pending.started_at_ms,
            })
            .collect();
        Ok(AiCorrelationView {
            enabled,
            ai_ingress_active: self.ai_ingress_listen().is_some(),
            shim_url: self.ai_shim_url(),
            in_flight,
            correlations,
            limitations: vec![
                "AI 请求与网络连接的关联依据专用 AI 入口连接记录、目标主机与时间窗口；一个 AI 请求可对应多个连接（重试/多连接），一个连接也可承载多个请求（连接池复用）"
                    .to_owned(),
                "M1 按供应商上游域名与全局分流规则选择 AI 出口；Agent 级独立出口在后续阶段提供".to_owned(),
                "Provider API Key 仅用于上游认证，不进入网络中心日志或连接记录".to_owned(),
                "本地/回环 Provider 走本机网络，不经代理也不参与 MITM".to_owned(),
            ],
        })
    }

    // ── misc helpers ───────────────────────────────────────────

    fn app_ingress_port(&self, profile: &Profile, policy_id: &str) -> NetworkResult<u16> {
        self.runtime
            .app_ingress_status()
            .into_iter()
            .find(|item| item.id == policy_id)
            .and_then(|item| item.listen)
            .map(|addr| addr.port())
            .or(Some(profile.inbound.mixed_port))
            .filter(|port| *port != 0)
            .ok_or_else(|| NetworkError::new("app_ingress_unavailable", "请先启动本地代理"))
    }

    pub fn app_launch_env(&self, policy_id: &str) -> NetworkResult<String> {
        let profile = self.get_active_profile()?;
        let policy = profile
            .app_policies
            .iter()
            .find(|policy| policy.id == policy_id && policy.enabled)
            .ok_or_else(|| NetworkError::new("app_policy_missing", "应用策略不存在或未启用"))?;
        let port = self.app_ingress_port(&profile, &policy.id)?;
        Ok(crate::apps::app_proxy_environment_text(
            &policy.identity_key,
            "127.0.0.1",
            port,
        ))
    }

    /// Quit the application's running processes, then launch it with the
    /// shared ingress environment. Success only means the process was
    /// started; whether it routes through the ingress is verified later from
    /// real gateway connections.
    pub async fn restart_app(
        &self,
        policy_id: &str,
    ) -> NetworkResult<crate::apps::AppRestartResult> {
        let _op = self.lock_control_state().await?;
        let profile = self.get_active_profile()?;
        let policy = profile
            .app_policies
            .iter()
            .find(|policy| policy.id == policy_id && policy.enabled)
            .cloned()
            .ok_or_else(|| NetworkError::new("app_policy_missing", "应用策略不存在或未启用"))?;
        let installed = crate::apps::list_installed_apps();
        let target = crate::apps::resolve_app_launch_target(&policy.identity_key, &installed)
            .ok_or_else(|| {
                NetworkError::new(
                    "app_restart_unsupported",
                    "未找到该应用的可执行程序，无法自动重启（仅支持已安装的 bundle 或 path 身份）",
                )
            })?;
        // A configured port is sufficient for a launch preview, but must not
        // be injected into a running app unless the shared listener is live.
        let status = self.runtime.status().await;
        let port = status
            .listen
            .filter(|_| status.state == GatewayState::Running)
            .ok_or_else(|| {
                NetworkError::new(
                    "app_ingress_unavailable",
                    "本地代理未运行，未退出应用。请先启动代理",
                )
            })?
            .port();
        let env = crate::apps::app_proxy_environment(&policy.identity_key, "127.0.0.1", port);
        let executable = target.executable.clone();
        let outcome =
            tokio::task::spawn_blocking(move || crate::apps::restart_app_process(&target, &env))
                .await
                .map_err(|error| {
                    NetworkError::with_detail(
                        "app_restart_failed",
                        "应用重启任务失败",
                        error.to_string(),
                    )
                })?
                .map_err(|detail| NetworkError::new("app_restart_failed", detail))?;
        Ok(crate::apps::AppRestartResult {
            policy_id: policy.id,
            label: policy.label,
            was_running: outcome.was_running,
            terminated: outcome.terminated,
            launched: outcome.launched,
            pid: outcome.pid,
            executable,
        })
    }
}

impl AiHooks for NetworkService {
    fn ai_started(&self, request_id: &str, client: &str, route: &str) {
        let pending = AiPendingRequest {
            model: None,
            request_id: request_id.to_owned(),
            client: client.to_owned(),
            route: route.to_owned(),
            provider_id: None,
            provider_name: None,
            provider_hosts: Vec::new(),
            started_at_ms: now_ms(),
        };
        let mut map = self
            .ai_pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if map.len() > 512 {
            map.clear();
        }
        map.insert(request_id.to_owned(), pending);
    }

    fn ai_selection(
        &self,
        request_id: &str,
        provider_id: &str,
        provider_name: &str,
        provider_hosts: &[String],
    ) {
        let mut map = self
            .ai_pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(pending) = map.get_mut(request_id) {
            if pending.provider_id.as_deref() != Some(provider_id) {
                pending.provider_hosts.clear();
            }
            pending.provider_id = Some(provider_id.to_owned());
            pending.provider_name = Some(provider_name.to_owned());
            if !provider_hosts.is_empty() {
                pending.provider_hosts = provider_hosts.to_vec();
            }
        }
    }

    fn ai_model(&self, request_id: &str, model: &str) {
        if let Some(pending) = self
            .ai_pending
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .get_mut(request_id)
        {
            pending.model = Some(model.chars().take(256).collect());
        }
    }

    fn ai_finished(&self, request_id: &str) {
        let pending = self
            .ai_pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(request_id);
        let Some(pending) = pending else {
            return;
        };
        let ended_at_ms = now_ms();
        let profile = self.get_active_profile().ok();
        let ai_enabled = profile
            .as_ref()
            .map(|profile| profile.ai_routing.enabled)
            .unwrap_or(false);
        // A saved route is only a hint when this attempt has no reported URLs.
        let mut hosts: Vec<String> = pending
            .provider_hosts
            .iter()
            .map(|host| normalize_ai_host(host))
            .filter(|host| !host.is_empty())
            .collect();
        if let (Some(profile), Some(provider_id)) = (&profile, &pending.provider_id) {
            if hosts.is_empty() {
                for route in &profile.ai_routing.providers {
                    if &route.provider_id == provider_id {
                        let host = normalize_ai_host(&route.host);
                        if !host.is_empty() {
                            hosts.push(host);
                        }
                    }
                }
            }
        }
        hosts.sort();
        hosts.dedup();
        let local_bypass = !hosts.is_empty()
            && hosts.iter().all(|host| {
                host == "localhost"
                    || host == "127.0.0.1"
                    || host == "::1"
                    || host.ends_with(".local")
            });
        let mut links: Vec<AiConnectionLink> = Vec::new();
        if !local_bypass && ai_enabled && !hosts.is_empty() {
            let snapshot = self.runtime.connections();
            for connection in &snapshot.connections {
                if connection.app_policy_id.as_deref() != Some("ai_gateway") {
                    continue;
                }
                let target = connection.target_host.trim_end_matches('.');
                if !hosts.iter().any(|host| target.eq_ignore_ascii_case(host)) {
                    continue;
                }
                let connection_start = connection.started_at_ms;
                let connection_end = connection.ended_at_ms.unwrap_or(ended_at_ms);
                if connection_start > ended_at_ms.saturating_add(500)
                    || connection_end.saturating_add(500) < pending.started_at_ms
                {
                    continue;
                }
                links.push(link_from_connection(connection));
            }
        }
        // Pooled connections have no per-request identifier. Keep candidates separate from proof.
        let gateway_controlled = false;
        let (evidence, note) = if local_bypass {
            (
                "本地/回环上游：Model Gateway 直连本机服务，不经代理".to_owned(),
                "本地模型保持本机网络".to_owned(),
            )
        } else if !ai_enabled {
            (
                "AI 网络路由未启用：Model Gateway 使用系统网络路径（连接可能由系统观测独立看到）"
                    .to_owned(),
                "如需固定出口或按供应商分流，请启用 AI 网络路由".to_owned(),
            )
        } else if !links.is_empty() {
            (
                "专用 AI 入口连接记录（目标主机 + 时间窗口匹配）".to_owned(),
                "仅为候选连接，无法确认请求的实际线路".to_owned(),
            )
        } else {
            (
                "未找到匹配的 AI 入口连接（可能为直连、请求未发出或超出关联窗口）".to_owned(),
                "未经过网关接管的请求不虚构命中规则或实际出口".to_owned(),
            )
        };
        let correlation = AiCorrelation {
            model: pending.model,
            routing_enabled: ai_enabled,
            request_id: pending.request_id.clone(),
            client: pending.client.clone(),
            route: pending.route.clone(),
            provider_id: pending.provider_id.clone(),
            provider_name: pending.provider_name.clone(),
            provider_hosts: hosts,
            started_at_ms: pending.started_at_ms,
            ended_at_ms,
            connections: links,
            gateway_controlled,
            local_bypass,
            evidence,
            note,
        };
        let mut store = self
            .ai_correlations
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        store.push_back(correlation);
        while store.len() > 256 {
            store.pop_front();
        }
    }
}

fn normalize_ai_host(raw: &str) -> String {
    let trimmed = raw.trim();
    let host = if let Some(rest) = trimmed.split_once("://") {
        rest.1.split(['/', '?', '#']).next().unwrap_or(rest.1)
    } else {
        trimmed.split(['/', '?', '#']).next().unwrap_or(trimmed)
    };
    let host = host
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(host)
        .trim_matches(|c| c == '[' || c == ']');
    let host = host.rsplit_once(':').map(|(h, _)| h).unwrap_or(host);
    host.trim_end_matches('.').to_ascii_lowercase()
}

fn link_from_connection(
    connection: &meshvia_gateway::connections::ConnectionView,
) -> AiConnectionLink {
    AiConnectionLink {
        connection_id: connection.id,
        target_host: connection.target_host.clone(),
        target_port: connection.target_port,
        outbound_id: connection.outbound_id.clone(),
        outbound_label: connection.outbound_label.clone(),
        outbound_kind: connection.outbound_kind.clone(),
        rule_id: connection.rule_id.clone(),
        rule_label: connection.rule_label.clone(),
        upload_bytes: connection.upload_bytes,
        download_bytes: connection.download_bytes,
        status: connection.status.as_str().to_owned(),
        active: matches!(
            connection.status,
            ConnectionStatus::Connecting | ConnectionStatus::Active
        ),
    }
}

async fn run_ai_shim(
    listener: tokio::net::TcpListener,
    weak: Weak<NetworkService>,
    cancel: CancellationToken,
) {
    loop {
        let accepted = tokio::select! {
            _ = cancel.cancelled() => break,
            accepted = listener.accept() => accepted,
        };
        let Ok((stream, _)) = accepted else {
            break;
        };
        let weak = weak.clone();
        tokio::spawn(async move {
            handle_ai_shim_connection(stream, weak).await;
        });
    }
}

async fn handle_ai_shim_connection(mut client: tokio::net::TcpStream, weak: Weak<NetworkService>) {
    use tokio::io::AsyncReadExt as _;
    use tokio::io::AsyncWriteExt as _;
    let mut head = Vec::new();
    let mut byte = [0u8; 1];
    while !head.ends_with(b"\r\n\r\n") && head.len() < 64 * 1024 {
        match client.read_exact(&mut byte).await {
            Ok(_) => head.push(byte[0]),
            Err(_) => return,
        }
    }
    if !head.ends_with(b"\r\n\r\n") {
        let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
        return;
    }
    let text = String::from_utf8_lossy(&head).into_owned();
    let first_line = text.lines().next().unwrap_or("").to_owned();
    let mut parts = first_line.split_whitespace();
    let method = parts.next().unwrap_or("");
    let target = parts.next().unwrap_or("");
    let version = parts.next().unwrap_or("HTTP/1.1");
    let ai_listen = weak
        .upgrade()
        .and_then(|service| service.ai_ingress_listen());
    if method.eq_ignore_ascii_case("CONNECT") {
        if let Some(ai_listen) = ai_listen {
            // Fail closed: the dedicated AI ingress is expected but could not
            // be reached; never silently fall back to direct egress.
            let Ok(mut upstream) = meshvia_connect::platform::connect_tcp_addr(ai_listen).await
            else {
                let _ = client
                    .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
                return;
            };
            if upstream.write_all(&head).await.is_err() {
                return;
            }
            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            return;
        }
        let Some((host, port)) = split_shim_authority(target) else {
            let _ = client.write_all(b"HTTP/1.1 400 Bad Request\r\n\r\n").await;
            return;
        };
        match meshvia_connect::platform::connect_tcp(host.as_str(), port).await {
            Ok(mut upstream) => {
                if client
                    .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                    .await
                    .is_err()
                {
                    return;
                }
                let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
            }
            Err(_) => {
                let _ = client
                    .write_all(b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    .await;
            }
        }
        return;
    }
    // Absolute-form HTTP proxy request.
    if let Some(ai_listen) = ai_listen {
        let Ok(mut upstream) = meshvia_connect::platform::connect_tcp_addr(ai_listen).await else {
            let _ = client
                .write_all(
                    b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
            return;
        };
        if upstream.write_all(&head).await.is_err() {
            return;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        return;
    }
    let Some((host, port, path)) = parse_shim_absolute(target) else {
        let _ = client
            .write_all(
                b"HTTP/1.1 400 Bad Request\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            )
            .await;
        return;
    };
    match meshvia_connect::platform::connect_tcp(host.as_str(), port).await {
        Ok(mut upstream) => {
            let rest = text
                .split_once("\r\n")
                .map(|(_, rest)| rest)
                .unwrap_or("\r\n");
            let rewritten = format!("{method} {path} {version}\r\n{rest}");
            if upstream.write_all(rewritten.as_bytes()).await.is_err() {
                return;
            }
            let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        }
        Err(_) => {
            let _ = client
                .write_all(
                    b"HTTP/1.1 502 Bad Gateway\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
                )
                .await;
        }
    }
}

fn split_shim_authority(value: &str) -> Option<(String, u16)> {
    if let Some(rest) = value.strip_prefix('[') {
        let (host, tail) = rest.split_once(']')?;
        let port = tail.strip_prefix(':')?.parse::<u16>().ok()?;
        return (port != 0).then(|| (host.to_owned(), port));
    }
    let (host, port) = value.rsplit_once(':')?;
    let port = port.parse::<u16>().ok()?;
    (!host.is_empty() && port != 0).then(|| (host.to_owned(), port))
}

fn parse_shim_absolute(value: &str) -> Option<(String, u16, String)> {
    let (scheme, rest) = value.split_once("://")?;
    if !scheme.eq_ignore_ascii_case("http") && !scheme.eq_ignore_ascii_case("https") {
        return None;
    }
    let default_port = if scheme.eq_ignore_ascii_case("https") {
        443
    } else {
        80
    };
    let (authority, path) = match rest.find('/') {
        Some(index) => (&rest[..index], &rest[index..]),
        None => (rest, "/"),
    };
    let (host, port) = match split_shim_authority(authority) {
        Some(pair) => pair,
        None => (authority.to_owned(), default_port),
    };
    if host.is_empty() {
        return None;
    }
    Some((host, port, path.to_owned()))
}

#[cfg(test)]
mod outline_service_tests {
    use super::*;
    use crate::secret::MemorySecretStore;

    #[tokio::test]
    async fn outline_dynamic_preview_confirm_and_refresh_keep_stable_identity() {
        let dir = std::env::temp_dir().join(format!(
            "muxlayer-outline-dynamic-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let secrets = Arc::new(MemorySecretStore::default());
        let service =
            NetworkService::open_with(&dir, secrets.clone(), SystemProxyManager::new(&dir))
                .unwrap();

        let url = "https://keys.example.com/config.json";
        let payload1 = r#"{"server":"outline1.example","server_port":8388,"password":"first-password","method":"chacha20-ietf-poly1305"}"#;
        let bundle1 = outline::analyze_payload(payload1).unwrap();
        let preview1 = service
            .outline_plan_preview(
                None,
                url,
                "Outline Key".to_owned(),
                "Outline · keys.example.com".to_owned(),
                bundle1,
            )
            .unwrap();
        assert!(preview1.can_confirm, "{:?}", preview1.blocking_issues);
        let saved = service
            .subscription_confirm(&preview1.plan_id)
            .await
            .unwrap();
        let active = saved.active().unwrap().clone();
        assert_eq!(active.nodes.len(), 1);
        assert_eq!(active.subscriptions.len(), 1);
        assert_eq!(
            active.subscriptions[0].kind,
            crate::config::SubscriptionKind::OutlineDynamic
        );
        assert_eq!(active.nodes[0].label, "Outline Key");
        assert_eq!(active.nodes[0].source, "outline");
        let node_id = active.nodes[0].id.clone();
        let old_secret_ref = active.nodes[0].secret_ref.clone().unwrap();
        assert_eq!(secrets.get(&old_secret_ref).unwrap(), "first-password");
        let url_ref = active.subscriptions[0].url_ref.clone();
        assert_eq!(secrets.get(&url_ref).unwrap(), url);

        // Bind an app policy to the dynamic Outline node.
        let mut bound = active.clone();
        bound.app_policies.push(crate::config::AppPolicy {
            id: "app_dynamic".to_owned(),
            identity_key: "path:/opt/dynamic-app".to_owned(),
            label: "dynamic-app".to_owned(),
            mode: crate::config::AppPolicyMode::Fixed,
            target: Some(Target::Outbound {
                id: node_id.clone(),
            }),
            rules: Vec::new(),
            route_after_rules: None,
            upload_limit_kbps: None,
            download_limit_kbps: None,
            max_connections: None,
            quota_bytes: None,
            quota_period: None,
            enabled: true,
            created_at_ms: 1,
            updated_at_ms: 1,
        });
        let bound = service.save_profile(bound).await.unwrap();
        assert!(bound.active().unwrap().blocking_issues().is_empty());

        // Hosted config changes server, port, cipher and password.
        let payload2 = r#"{"server":"outline2.example","server_port":8443,"password":"second-password","method":"aes-256-gcm"}"#;
        let bundle2 = outline::analyze_payload(payload2).unwrap();
        let subscription = bound.active().unwrap().subscriptions[0].clone();
        let preview2 = service
            .outline_plan_preview(
                Some(&subscription.id),
                url,
                subscription.name.clone(),
                subscription.source_label.clone(),
                bundle2,
            )
            .unwrap();
        assert!(preview2.can_confirm, "{:?}", preview2.blocking_issues);
        assert_eq!(preview2.summary.updated, 1);
        let saved2 = service
            .subscription_confirm(&preview2.plan_id)
            .await
            .unwrap();
        let active2 = saved2.active().unwrap().clone();
        assert_eq!(active2.nodes.len(), 1);
        let node2 = &active2.nodes[0];
        assert_eq!(node2.id, node_id);
        assert_eq!(node2.host, "outline2.example");
        assert_eq!(node2.port, 8443);
        assert_eq!(node2.method.as_deref(), Some("aes-256-gcm"));
        let new_secret_ref = node2.secret_ref.clone().unwrap();
        assert_ne!(new_secret_ref, old_secret_ref);
        assert_eq!(secrets.get(&new_secret_ref).unwrap(), "second-password");
        assert!(
            secrets.get(&old_secret_ref).is_err(),
            "rotated secret must be removed only after commit succeeds"
        );
        assert_eq!(secrets.get(&url_ref).unwrap(), url);
        assert_eq!(active2.subscriptions.len(), 1);
        assert_eq!(active2.subscriptions[0].id, subscription.id);
        assert_eq!(active2.subscriptions[0].url_ref, url_ref);
        assert!(matches!(
            &active2.app_policy("app_dynamic").unwrap().target,
            Some(Target::Outbound { id }) if *id == node_id
        ));
        assert!(active2.blocking_issues().is_empty());

        // A failed remote refresh leaves the previous valid config untouched.
        secrets
            .set(&url_ref, "https://127.0.0.1:9/unreachable.json")
            .unwrap();
        let error = service
            .subscription_preview_refresh(&subscription.id)
            .await
            .unwrap_err();
        assert!(
            !format!("{error:?}").contains("unreachable.json"),
            "fetch errors must not leak the secret URL path"
        );
        let still = service.get_active_profile().unwrap();
        assert_eq!(still.nodes.len(), 1);
        assert_eq!(still.nodes[0].host, "outline2.example");
        assert_eq!(still.nodes[0].port, 8443);
        assert_eq!(secrets.get(&new_secret_ref).unwrap(), "second-password");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn outline_dynamic_refresh_failure_on_connect_keeps_last_good_config() {
        let dir = std::env::temp_dir().join(format!(
            "muxlayer-outline-connect-failure-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let secrets = Arc::new(MemorySecretStore::default());
        let service =
            NetworkService::open_with(&dir, secrets.clone(), SystemProxyManager::new(&dir))
                .unwrap();
        let payload = r#"{"server":"outline1.example","server_port":8388,"password":"good-password","method":"chacha20-ietf-poly1305"}"#;
        let bundle = outline::analyze_payload(payload).unwrap();
        let preview = service
            .outline_plan_preview(
                None,
                "https://keys.example.com/config.json",
                "Outline Key".to_owned(),
                "Outline · keys.example.com".to_owned(),
                bundle,
            )
            .unwrap();
        service
            .subscription_confirm(&preview.plan_id)
            .await
            .unwrap();
        let mut config = service.store.load().unwrap();
        let mut profile = config.active().unwrap().clone();
        let old_node = profile.nodes[0].clone();
        let old_revision = profile.revision;
        let sub_id = profile.subscriptions[0].id.clone();
        let url_ref = profile.subscriptions[0].url_ref.clone();
        secrets
            .set(&url_ref, "https://127.0.0.1:9/missing.json")
            .unwrap();
        service
            .refresh_dynamic_outline_on_connect(&mut config, &mut profile)
            .await
            .unwrap();
        assert_eq!(profile.nodes.len(), 1);
        assert_eq!(profile.nodes[0].id, old_node.id);
        assert_eq!(profile.nodes[0].host, "outline1.example");
        assert_eq!(profile.nodes[0].secret_ref, old_node.secret_ref);
        assert_eq!(
            secrets.get(&old_node.secret_ref.clone().unwrap()).unwrap(),
            "good-password"
        );
        let subscription = profile
            .subscriptions
            .iter()
            .find(|sub| sub.id == sub_id)
            .unwrap();
        assert!(subscription.last_error.is_some());
        assert!(!subscription
            .last_error
            .as_deref()
            .unwrap()
            .contains("missing.json"));
        assert_eq!(
            profile.revision, old_revision,
            "a failed refresh must not bump the profile revision"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tun_control_tests {
    use super::*;
    use crate::config::{DnsServer, DnsServerProtocol, ProxyNode, ProxyProtocol};
    use crate::secret::MemorySecretStore;

    fn temp_service_dir(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "muxlayer-tun-control-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn test_service(dir: &PathBuf) -> Arc<NetworkService> {
        let secrets = Arc::new(MemorySecretStore::default());
        NetworkService::open_with(dir, secrets, SystemProxyManager::new(dir)).unwrap()
    }

    #[tokio::test]
    async fn restart_app_waits_for_control_changes_before_reading_policy() {
        let dir = temp_service_dir("restart-lock");
        let service = test_service(&dir);
        let held = service.op.lock().await;
        let pending = tokio::time::timeout(
            std::time::Duration::from_millis(50),
            service.restart_app("missing"),
        )
        .await;
        drop(held);
        assert!(pending.is_err());
        assert_eq!(
            service.restart_app("missing").await.unwrap_err().code,
            "app_policy_missing"
        );
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn stop_native_tun_is_bounded_while_the_state_lock_is_busy() {
        let dir = temp_service_dir("stop-lock");
        let service = test_service(&dir);
        let held = service.op.lock().await;
        let outcome =
            tokio::time::timeout(std::time::Duration::from_secs(3), service.stop_native_tun())
                .await;
        drop(held);
        assert!(
            outcome.is_ok(),
            "stop must be bounded and must not wait indefinitely for the state lock"
        );
        let error = outcome
            .unwrap()
            .expect_err("bookkeeping cannot complete while the state lock is held");
        assert_eq!(error.code, "tun_stop_state_busy");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn stop_native_tun_accepts_failed_data_plane_task_when_helper_confirms_recovery() {
        let dir = temp_service_dir("stop-session-error");
        let sock = std::env::temp_dir().join(format!(
            "muxlayer-stop-session-{}-{}.sock",
            std::process::id(),
            now_ms()
        ));
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = muxlayer_native_tun::protocol::read_control_line(&mut stream)
                .await
                .unwrap()
                .unwrap();
            muxlayer_native_tun::protocol::write_control_line(
                &mut stream,
                &muxlayer_native_tun::protocol::HelperReply::ok_status(
                    muxlayer_native_tun::protocol::HelperStatus {
                        version: muxlayer_native_tun::NATIVE_TUN_VERSION,
                        ..muxlayer_native_tun::protocol::HelperStatus::default()
                    },
                    "unused",
                ),
            )
            .await
            .unwrap();
        });
        let previous = std::env::var_os("MUXLAYER_TUN_HELPER_SOCKET");
        std::env::set_var("MUXLAYER_TUN_HELPER_SOCKET", &sock);
        let service = test_service(&dir);
        service
            .mode_start(NetworkMode::Tun, &EnvironmentOwnership::default())
            .unwrap();
        service.mode_confirm_connected(NetworkMode::Tun);
        *service
            .native_tun
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(
            crate::native_tun::NativeTunSession::failed_for_test(service.runtime.clone()),
        );
        let outcome = service.stop_native_tun().await;
        match previous {
            Some(value) => std::env::set_var("MUXLAYER_TUN_HELPER_SOCKET", value),
            None => std::env::remove_var("MUXLAYER_TUN_HELPER_SOCKET"),
        }
        server.await.unwrap();
        let _ = std::fs::remove_file(&sock);
        let _ = std::fs::remove_dir_all(&dir);
        assert!(
            outcome.is_ok(),
            "helper-confirmed recovery must not be reported as failed because the old data-plane task ended early: {outcome:?}"
        );
        assert_eq!(
            service.mode_state(NetworkMode::Tun),
            ModeState::Disconnected
        );
    }

    #[tokio::test]
    async fn failed_tun_stop_prevents_gateway_shutdown() {
        let dir = temp_service_dir("failed-stop");
        let service = test_service(&dir);
        service
            .apply_profile_to_runtime(&Profile::default(), true)
            .await
            .unwrap();
        service
            .mode_start(NetworkMode::Tun, &EnvironmentOwnership::default())
            .unwrap();
        service.mode_confirm_connected(NetworkMode::Tun);
        service.begin_tun_stop().await.unwrap();
        service.fail_tun_stop("timeout").await.unwrap();
        assert!(service.set_connected(false, false).await.is_err());
        assert!(service.tun_status().await.unwrap().gateway_ready);
        service.finish_tun_stop().await.unwrap();
        service.set_connected(false, false).await.unwrap();
        assert!(!service.tun_status().await.unwrap().gateway_ready);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn tun_mode_ownership_rejects_overlap_and_external_conflicts() {
        let dir = temp_service_dir("ownership");
        let service = test_service(&dir);
        service
            .mode_start(
                NetworkMode::TransparentProxy,
                &EnvironmentOwnership::default(),
            )
            .unwrap();
        service.mode_confirm_connected(NetworkMode::TransparentProxy);
        let error = service
            .mode_start(NetworkMode::Tun, &EnvironmentOwnership::default())
            .unwrap_err();
        assert_eq!(error.code, "network_mode_conflict");
        assert_eq!(
            service.mode_state(NetworkMode::Tun),
            ModeState::Disconnected
        );
        assert!(service.mode_owns(NetworkMode::TransparentProxy));

        service.mode_request_stop(NetworkMode::TransparentProxy);
        service.mode_confirm_stopped(NetworkMode::TransparentProxy);
        let conflict = EnvironmentOwnership {
            third_party_vpn: true,
            external_default_route_owner: None,
            conflicting_routes: false,
            conflict: TunConflictKind::NoConflict,
        };
        let error = service.mode_start(NetworkMode::Tun, &conflict).unwrap_err();
        assert_eq!(error.code, "network_mode_conflict");
        assert_eq!(service.mode_state(NetworkMode::Tun), ModeState::Conflict);
        assert!(!service.mode_owns(NetworkMode::Tun));

        // Clean environment recovers from CONFLICT, then blocks system proxy.
        service
            .mode_start(NetworkMode::Tun, &EnvironmentOwnership::default())
            .unwrap();
        service.mode_confirm_connected(NetworkMode::Tun);
        assert_eq!(service.mode_state(NetworkMode::Tun), ModeState::Connected);
        let error = service
            .mode_start(NetworkMode::SystemProxy, &EnvironmentOwnership::default())
            .unwrap_err();
        assert_eq!(error.code, "network_mode_conflict");
        service.mode_request_stop(NetworkMode::Tun);
        service.mode_confirm_stopped(NetworkMode::Tun);
        assert_eq!(
            service.mode_state(NetworkMode::Tun),
            ModeState::Disconnected
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn network_change_marks_stopped_transparent_bridge_as_error() {
        let dir = temp_service_dir("dynamic-transparent");
        let service = test_service(&dir);
        service
            .apply_profile_to_runtime(&Profile::default(), false)
            .await
            .unwrap();
        service
            .mode_start(
                NetworkMode::TransparentProxy,
                &EnvironmentOwnership::default(),
            )
            .unwrap();
        service.mode_confirm_connected(NetworkMode::TransparentProxy);
        assert!(!service.transparent_bridge_status().running);
        service.reconcile_network_modes().await;
        assert_eq!(
            service.mode_state(NetworkMode::TransparentProxy),
            ModeState::Error
        );
        assert!(service.mode_owns(NetworkMode::TransparentProxy));
        assert_eq!(
            service
                .mode_detail(NetworkMode::TransparentProxy)
                .as_deref(),
            Some("transparent_bridge_stopped")
        );
        service.mode_request_stop(NetworkMode::TransparentProxy);
        service.mode_confirm_stopped(NetworkMode::TransparentProxy);
        assert!(!service.mode_owns(NetworkMode::TransparentProxy));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn tun_excluded_routes_only_use_explicit_unicast_endpoints() {
        let dir = temp_service_dir("bypass");
        let service = test_service(&dir);
        let profile = Profile {
            nodes: vec![
                ProxyNode {
                    id: "node_v4".to_owned(),
                    label: "v4".to_owned(),
                    protocol: ProxyProtocol::Socks5,
                    host: "203.0.113.10".to_owned(),
                    port: 1080,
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
                },
                ProxyNode {
                    id: "node_domain".to_owned(),
                    label: "domain".to_owned(),
                    protocol: ProxyProtocol::Socks5,
                    host: "node.example".to_owned(),
                    port: 443,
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
                },
            ],
            dns: DnsConfig {
                servers: vec![DnsServer {
                    id: "dns_1".to_owned(),
                    name: "DNS".to_owned(),
                    protocol: DnsServerProtocol::Udp,
                    address: "192.0.2.53".to_owned(),
                    via: None,
                }],
                ..DnsConfig::default()
            },
            ..Profile::default()
        };
        service.save_profile(profile).await.unwrap();
        let routes = service.tun_excluded_routes().unwrap();
        assert_eq!(
            routes,
            vec!["192.0.2.53/32".to_owned(), "203.0.113.10/32".to_owned()]
        );
        assert!(!routes.iter().any(|route| route == "0.0.0.0/0"));
        assert!(!routes.iter().any(|route| route == "10.0.0.0/8"));
        assert!(!routes.iter().any(|route| route == "192.168.0.0/16"));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(test)]
mod tun_coexistence_service_tests {
    use super::*;

    fn minimal_plan(classification: TunConflictKind) -> RoutePlan {
        RoutePlan {
            strategy: crate::config::CoexistenceStrategy::Auto,
            inventory_generation: 1,
            classification,
            findings: Vec::new(),
            capture: Vec::new(),
            bypass: Vec::new(),
            preserved: Vec::new(),
            physical_defaults: Vec::new(),
            include_ipv6: false,
            preserved_dns: Vec::new(),
            fallback_system_dns: Vec::new(),
        }
    }

    #[test]
    fn unreadable_journal_requires_helper_evidence_and_never_implies_recovery() {
        use muxlayer_native_tun::protocol::HelperStatus;

        // A non-directory parent gives a deterministic metadata error even as root.
        let executable = std::env::current_exe().unwrap();
        let path = executable.join("journal.json");
        for pending in [false, true] {
            let helper = HelperStatus {
                journal_pending: pending,
                ..Default::default()
            };
            let own =
                NetworkService::observe_tun_journal(OwnResources::default(), Some(&helper), &path);
            assert_eq!(own.journal_pending, pending);
            assert!(own.journal_stage.is_none());
        }
        let missing = executable.with_extension("absent-journal");
        assert_eq!(
            NetworkService::observe_tun_journal(OwnResources::default(), None, &missing),
            OwnResources::default()
        );
        let own = NetworkService::observe_tun_journal(OwnResources::default(), None, &path);
        assert_eq!(own.journal_stage.as_deref(), Some("unreadable"));
        assert!(!own.journal_present && !own.journal_pending);
    }

    #[test]
    fn fake_ip_overlap_finding_is_detected_for_transparent_preflight() {
        use crate::route_coordinator::{ConflictFinding, ConflictScenario};
        let mut plan = minimal_plan(TunConflictKind::NoConflict);
        plan.findings.push(ConflictFinding {
            scenario: ConflictScenario::FakeIpAddressOverlap,
            classification: TunConflictKind::Explicit(
                "fake_ip_route_conflict:198.18.0.0/15".to_owned(),
            ),
            summary: "第三方路由 198.18.0.0/15 占用 Fake-IP 地址池范围".to_owned(),
            evidence: Vec::new(),
        });
        assert_eq!(
            NetworkService::blocking_fake_ip_conflict(&plan).as_deref(),
            Some("第三方路由 198.18.0.0/15 占用 Fake-IP 地址池范围")
        );
        let clean = minimal_plan(TunConflictKind::NoConflict);
        assert!(NetworkService::blocking_fake_ip_conflict(&clean).is_none());
    }

    #[test]
    fn ownership_mapping_allows_coexistence_and_blocks_real_conflicts() {
        let clean = ownership_from_plan(&minimal_plan(TunConflictKind::NoConflict));
        assert_eq!(clean.conflict, TunConflictKind::NoConflict);
        assert!(!clean.conflicting_routes);
        assert!(!clean.third_party_vpn);
        assert!(clean.external_default_route_owner.is_none());

        let global = ownership_from_plan(&minimal_plan(TunConflictKind::Explicit(
            "third_party_global_default:utun7".to_owned(),
        )));
        assert_eq!(
            global.external_default_route_owner.as_deref(),
            Some("utun7")
        );
        assert!(global.conflicting_routes);
        assert!(matches!(global.conflict, TunConflictKind::Explicit(_)));

        let partial = ownership_from_plan(&minimal_plan(TunConflictKind::Partial(
            "exclusive_mode_third_party_routes:utun6".to_owned(),
        )));
        assert!(partial.conflicting_routes);
        assert!(matches!(partial.conflict, TunConflictKind::Partial(_)));
    }
}

#[cfg(test)]
mod loopback_evidence_tests {
    use super::*;
    use crate::observer::Transport;
    use meshvia_gateway::connections::{
        ConnectionMeta, ConnectionProtocol, ConnectionTracker, IngressTag, NoProcessLookup,
    };

    fn snapshots() -> (ConnectionSnapshot, ObservationSnapshot) {
        let tracker = ConnectionTracker::new(Arc::new(NoProcessLookup));
        let meta = ConnectionMeta {
            protocol: ConnectionProtocol::HttpConnect,
            target: ProxyTarget::new("example.org", 443).unwrap(),
            source: "127.0.0.1:50001".parse().unwrap(),
        };
        tracker.begin(meta.clone()).finish_closed(None);
        tracker
            .begin_with_ingress(meta.clone(), IngressTag::tun())
            .mark_active();
        tracker.begin(meta).mark_active();
        let system = serde_json::from_value(serde_json::json!({
            "connections": [{
                "id":"client", "origin":"system_observed", "transport":"tcp", "family":"ipv4",
                "local_addr":"127.0.0.1", "local_port":50001, "remote_addr":"127.0.0.1",
                "remote_port":60482, "app_key":"bundle:client", "state":"ESTABLISHED",
                "domain_evidence":"unknown", "ingress":"system", "upload_bytes":10, "download_bytes":20,
                "observed_at_ms":now_ms(), "controllable":false, "exit_verified":false
            }],
            "traffic":[], "sampled_at_ms":now_ms(),
            "coverage":{"source":"test", "process_count":1, "connection_count":1,
                        "active_processes_with_traffic":1, "limitations":[]}
        })).unwrap();
        (tracker.snapshot(), system)
    }

    #[tokio::test]
    async fn apps_report_matched_active_gateway_exit_without_a_saved_policy() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let dir = std::env::temp_dir().join(format!(
            "muxlayer-app-route-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let service = NetworkService::open_with(
            &dir,
            Arc::new(crate::secret::MemorySecretStore::default()),
            SystemProxyManager::new(&dir),
        )
        .unwrap();
        let listen = service
            .connect_local_only()
            .await
            .unwrap()
            .status
            .listen
            .unwrap();
        let server = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = server.local_addr().unwrap();
        let mut stream = tokio::net::TcpStream::connect(listen).await.unwrap();
        stream
            .write_all(format!("CONNECT {addr} HTTP/1.1\r\nHost: {addr}\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let (mut peer, _) = server.accept().await.unwrap();
        let mut buf = vec![0; 256];
        let n = stream.read(&mut buf).await.unwrap();
        assert!(buf[..n].starts_with(b"HTTP/1.1 200"));
        stream.write_all(b"a").await.unwrap();
        assert_eq!(peer.read_u8().await.unwrap(), b'a');
        peer.write_all(b"b").await.unwrap();
        assert_eq!(stream.read_u8().await.unwrap(), b'b');
        let (_, mut system) = snapshots();
        system.connections[0].local_port = stream.local_addr().unwrap().port();
        system.connections[0].remote_port = listen.port();
        service.observer.lock().unwrap().latest = system;
        let apps = serde_json::to_value(service.apps_view().await.unwrap()).unwrap();
        service.set_connected(false, false).await.unwrap();
        drop(service);
        std::fs::remove_dir_all(dir).unwrap();
        assert_eq!(apps["observed_apps"][0]["active_exits"][0], "DIRECT");
    }

    #[tokio::test]
    async fn reused_port_does_not_relabel_closed_or_tun_connections() {
        let (mut gateway, mut system) = snapshots();
        merge_mixed_observations(
            &mut gateway,
            &mut system,
            "127.0.0.1:60482".parse().unwrap(),
        );
        assert!(system.connections.is_empty());
        assert_eq!(gateway.connections.len(), 3);
        for row in &gateway.connections {
            let expected = (row.status == ConnectionStatus::Active && row.ingress == "mixed")
                .then_some("bundle:client");
            assert_eq!(row.app_key.as_deref(), expected, "{}", row.id);
        }
    }

    #[tokio::test]
    async fn app_evidence_rejects_conflicting_pid_or_bundle() {
        for (pid, key) in [(Some(45), None), (Some(44), Some("bundle:other"))] {
            let (mut g, mut s) = snapshots();
            s.connections[0].pid = Some(44);
            let before = s.connections.clone();
            let index = g
                .connections
                .iter()
                .position(|c| c.status == ConnectionStatus::Active && c.ingress == "mixed")
                .unwrap();
            g.connections[index].process_pid = pid;
            g.connections[index].app_key = key.map(str::to_owned);
            merge_mixed_observations(&mut g, &mut s, "127.0.0.1:60482".parse().unwrap());
            assert_eq!(g.connections[index].app_key.as_deref(), key);
            assert_eq!(s.connections, before);
        }
    }

    #[tokio::test]
    async fn unrelated_observations_keep_their_own_identity_and_visibility() {
        let (gateway, system) = snapshots();
        let client = &system.connections[0];
        let mut udp = client.clone();
        udp.transport = Transport::Udp;
        let mut stale = client.clone();
        stale.observed_at_ms = 1;
        let mut closed = client.clone();
        closed.state = "TIME_WAIT".into();
        let mut other_source = client.clone();
        other_source.local_addr = "127.0.0.2".into();
        let mut other_listener = client.clone();
        other_listener.remote_addr = "::1".into();
        let mut ambiguous = client.clone();
        ambiguous.app_key = Some("bundle:other".into());
        for rows in [
            vec![udp],
            vec![stale],
            vec![closed],
            vec![other_source],
            vec![other_listener],
            vec![client.clone(), ambiguous],
        ] {
            let mut g = gateway.clone();
            let mut s = system.clone();
            s.connections = rows.clone();
            merge_mixed_observations(&mut g, &mut s, "127.0.0.1:60482".parse().unwrap());
            assert_eq!(s.connections, rows);
            assert!(g.connections.iter().all(|c| c.app_key.is_none()));
        }
    }
}

#[cfg(test)]
mod takeover_intent_tests {
    use super::*;
    use crate::secret::MemorySecretStore;

    fn temp_service(tag: &str) -> (PathBuf, Arc<NetworkService>) {
        let dir = std::env::temp_dir().join(format!(
            "muxlayer-takeover-intent-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let secrets = Arc::new(MemorySecretStore::default());
        let service =
            NetworkService::open_with(&dir, secrets, SystemProxyManager::new(&dir)).unwrap();
        (dir, service)
    }

    #[tokio::test]
    async fn takeover_intents_are_exclusive_and_idempotent_in_persisted_profile() {
        let (dir, service) = temp_service("persist");
        let before = service.get_active_profile().unwrap();
        service
            .set_inbound_takeover_intents(false, true, false)
            .unwrap();
        let selected = service.get_active_profile().unwrap();
        assert!(!selected.inbound.system_proxy);
        assert!(selected.inbound.transparent_enabled);
        assert!(!selected.inbound.tun_enabled);
        assert_eq!(selected.revision, before.revision + 1);
        service
            .set_inbound_takeover_intents(false, true, false)
            .unwrap();
        let repeated = service.get_active_profile().unwrap();
        assert_eq!(repeated.revision, selected.revision);
        service
            .set_inbound_takeover_intents(false, false, false)
            .unwrap();
        let cleared = service.get_active_profile().unwrap();
        assert!(!cleared.inbound.system_proxy);
        assert!(!cleared.inbound.transparent_enabled);
        assert!(!cleared.inbound.tun_enabled);
        assert_eq!(cleared.revision, selected.revision + 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn local_only_start_ignores_persisted_takeover_intents() {
        let (dir, service) = temp_service("local-only");
        service
            .set_inbound_takeover_intents(true, true, true)
            .unwrap();
        let outcome = service.connect_local_only().await.unwrap();
        assert_eq!(outcome.status.state, GatewayState::Running);
        assert!(!outcome.system_proxy.owned);
        assert!(!service.mode_owns(NetworkMode::SystemProxy));
        assert!(!service.mode_owns(NetworkMode::TransparentProxy));
        assert!(!service.mode_owns(NetworkMode::Tun));
        let transparent = service.transparent_status().await.unwrap();
        assert!(!transparent.bridge_running);
        let tun = service.tun_status().await.unwrap();
        assert!(!tun.bridge_running);
        // Starting the shared gateway must not mutate the paused selection.
        let profile = service.get_active_profile().unwrap();
        assert!(profile.inbound.system_proxy);
        assert!(profile.inbound.transparent_enabled);
        assert!(profile.inbound.tun_enabled);
        service.set_connected(false, false).await.unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[tokio::test]
    async fn probe_all_surfaces_secret_resolution_errors_instead_of_ignoring_them() {
        let dir = std::env::temp_dir().join(format!(
            "muxlayer-probe-error-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let service = NetworkService::open_with(
            &dir,
            Arc::new(MemorySecretStore::default()),
            SystemProxyManager::new(&dir),
        )
        .unwrap();
        let mut profile = Profile::default();
        profile.nodes = vec![ProxyNode {
            id: "node_missing_secret".to_owned(),
            label: "missing secret".to_owned(),
            protocol: ProxyProtocol::Shadowsocks,
            host: "127.0.0.1".to_owned(),
            port: 1080,
            method: Some("aes-256-gcm".to_owned()),
            secret_ref: Some("node/missing".to_owned()),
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
        }];
        profile.runtime.probe_target = "127.0.0.1:1".to_owned();
        service.save_profile(profile).await.unwrap();
        let error = service
            .probe_all()
            .await
            .expect_err("probe_all must not hide per-node credential errors as an empty success");
        assert_eq!(error.code, "secret_store_failed");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
