//! Gateway runtime: the single owner of the loopback mixed ingress.
//!
//! The runtime is deliberately independent of Tauri and of the desktop
//! configuration file. The desktop persists user intent and calls `apply`;
//! this module owns the applied generation, the listener, the Outbound
//! Registry instance and the visible lifecycle. It never installs system
//! routes, changes DNS or the system proxy, and it never falls back to Direct
//! after a selected outbound fails verification.

use std::collections::BTreeMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};
use tokio::sync::{watch, Mutex};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::connections::{ConnectionTracker, OutboundRef, RuleRef};
use crate::inbound::{
    DirectOutbound, InboundCounters, InboundLimits, InboundOutbound, InboundServer, InboundStatus,
    IngressRouter, NativeProxyOutbound, RouteDecision, RouteFailure, RouteFailureKind, RouterSlot,
};
use crate::outbound::{
    OutboundAuthorization, OutboundCapabilities, OutboundHealth, OutboundId, OutboundKind,
    OutboundLifecycle, OutboundRegistration, OutboundRegistry, OutboundState, ProviderId,
};
use crate::policy::{
    CompiledOutbound, CompiledPolicy, CompiledTarget, GatewayMode, GatewayRuleConfig,
    PolicyDecision, RuleTarget, DEFAULT_RULE_ID,
};
use crate::process_lookup::default_process_lookup;
use crate::proxy::{
    self, NativeProxyConfig, ProxyCredentials, ProxyHandshake, ProxyProbe, ProxyProtocol,
    ProxyTarget,
};
use crate::shadowsocks::{ShadowsocksClient, ShadowsocksOutbound};
use crate::snapshot::ProxyEndpoint;

pub const DEFAULT_PROBE_TARGET: &str = "example.com:80";

/// The platform secure store is the only source of Shadowsocks passwords.
/// Errors are surfaced; there is no in-memory or file fallback hidden here.
#[async_trait]
pub trait SecretResolver: Send + Sync {
    async fn resolve(&self, reference: &str) -> Result<Zeroizing<String>, MeshError>;
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GatewayOutboundKind {
    HttpConnect,
    Socks5,
    Shadowsocks,
}

impl GatewayOutboundKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HttpConnect => "http_connect",
            Self::Socks5 => "socks5",
            Self::Shadowsocks => "shadowsocks",
        }
    }

    fn outbound_kind(self) -> OutboundKind {
        match self {
            Self::HttpConnect => OutboundKind::HttpProxy,
            Self::Socks5 => OutboundKind::Socks5Proxy,
            Self::Shadowsocks => OutboundKind::Shadowsocks,
        }
    }

    fn provider_id(self) -> &'static str {
        match self {
            Self::HttpConnect | Self::Socks5 => "native",
            Self::Shadowsocks => "outline",
        }
    }

    fn capabilities(self) -> OutboundCapabilities {
        match self {
            Self::HttpConnect => OutboundCapabilities {
                tcp: true,
                // HTTP CONNECT has no UDP association.
                udp: false,
                ipv4: true,
                ipv6: true,
                dns: true,
                full_tunnel: false,
                subnet_forwarding: false,
                remote_sharing: false,
            },
            Self::Socks5 => OutboundCapabilities {
                tcp: true,
                // The native SOCKS5 client implements UDP ASSOCIATE. The
                // protocol capability is declared here; the data plane is
                // proven separately by the ingress tests.
                udp: true,
                ipv4: true,
                ipv6: true,
                dns: true,
                full_tunnel: false,
                subnet_forwarding: false,
                remote_sharing: false,
            },
            Self::Shadowsocks => OutboundCapabilities {
                tcp: true,
                udp: true,
                ipv4: true,
                ipv6: true,
                dns: true,
                full_tunnel: true,
                subnet_forwarding: false,
                remote_sharing: false,
            },
        }
    }
}

fn default_enabled() -> bool {
    true
}

/// One user-owned outbound. The id is the registry-derived identity; a record
/// whose id does not match its kind/provider/endpoint is rejected instead of
/// silently shadowing another node.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GatewayOutboundConfig {
    pub id: String,
    pub label: String,
    pub kind: GatewayOutboundKind,
    pub endpoint: ProxyEndpoint,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub method: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret_reference: Option<String>,
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subscription_id: Option<String>,
}

/// A subscription is a source of managed nodes, not a node itself. The raw
/// subscription URL may contain a bearer token and is stored only as a secret
/// reference; `source` is a redacted display string safe for the UI.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GatewaySubscriptionConfig {
    pub id: String,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url_reference: Option<String>,
    #[serde(default)]
    pub updated_at_ms: u64,
}

impl GatewayOutboundConfig {
    pub fn registration(&self) -> Result<OutboundRegistration, MeshError> {
        ProxyTarget::new(self.endpoint.host.as_str(), self.endpoint.port)?;
        let secret_reference = self.secret_reference.clone();
        let configuration_reference = match self.kind {
            GatewayOutboundKind::HttpConnect | GatewayOutboundKind::Socks5 => {
                format!("{}:{}", self.kind.as_str(), self.endpoint.label())
            }
            GatewayOutboundKind::Shadowsocks => {
                let method = self.method.as_deref().ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "a Shadowsocks outbound needs an encryption method",
                    )
                })?;
                // The secret reference is not part of the registry identity;
                // validate() and build_outbound() enforce that it is present
                // before a node can be started. Allowing it to be absent here
                // lets the desktop derive an id before it stores the secret.
                format!(
                    "shadowsocks:{}:{}:{}",
                    method, self.endpoint.host, self.endpoint.port
                )
            }
        };
        Ok(OutboundRegistration {
            provider_id: ProviderId::parse(self.kind.provider_id())?,
            device_id: None,
            kind: self.kind.outbound_kind(),
            endpoint: Some(self.endpoint.clone()),
            capabilities: self.kind.capabilities(),
            // The user explicitly added this node to the local gateway, so the
            // registry does not require a remote grant. Automatic discovery is
            // a different path and never creates a config entry by itself.
            authorization: OutboundAuthorization::NotRequired,
            configuration_reference: Some(configuration_reference),
            secret_reference,
        })
    }

    pub fn derived_id(&self) -> Result<OutboundId, MeshError> {
        self.registration()?.id()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct GatewayConfig {
    #[serde(default)]
    pub enabled: bool,
    /// 0 chooses an available loopback port; any other value is used as-is and
    /// a conflict fails the start instead of silently moving the port.
    #[serde(default)]
    pub listen_port: u16,
    /// `None` means Direct in the legacy sense; in Rule mode it is the target
    /// of the default rule (and of `RuleTarget::DefaultExit`). A named
    /// outbound must exist and be enabled.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default_outbound: Option<String>,
    #[serde(default)]
    pub mode: GatewayMode,
    /// Ordered, first-match-wins rules. The default rule is separate so it
    /// cannot be reordered or hidden.
    #[serde(default)]
    pub rules: Vec<GatewayRuleConfig>,
    #[serde(default)]
    pub default_target: RuleTarget,
    #[serde(default)]
    pub outbounds: Vec<GatewayOutboundConfig>,
    #[serde(default)]
    pub subscriptions: Vec<GatewaySubscriptionConfig>,
}

impl GatewayConfig {
    pub fn validate(&self) -> Result<(), MeshError> {
        if self.outbounds.len() > 256 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "最多只能配置 256 个代理节点",
            ));
        }
        let mut ids = std::collections::BTreeSet::new();
        let mut identities = std::collections::BTreeSet::new();
        for outbound in &self.outbounds {
            if outbound.label.trim().is_empty() || outbound.label.chars().count() > 64 {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "gateway outbound label must be 1..=64 characters",
                ));
            }
            let derived = outbound.derived_id()?;
            if derived.as_str() != outbound.id {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "gateway outbound id does not match its identity",
                ));
            }
            if !ids.insert(outbound.id.clone()) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "the same gateway outbound id is listed twice",
                ));
            }
            let identity = format!(
                "{}|{}|{}",
                outbound.kind.as_str(),
                outbound.endpoint.host,
                outbound.endpoint.port
            );
            if !identities.insert(identity) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "the same gateway endpoint is listed twice",
                ));
            }
            if let Some(subscription) = &outbound.subscription_id {
                if !self
                    .subscriptions
                    .iter()
                    .any(|entry| entry.id == *subscription)
                {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "a node references a subscription that is not configured",
                    ));
                }
            }
            if outbound.kind == GatewayOutboundKind::Shadowsocks {
                let method = outbound.method.as_deref().unwrap_or_default();
                if method.trim().is_empty()
                    || outbound
                        .secret_reference
                        .as_deref()
                        .unwrap_or_default()
                        .is_empty()
                {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "a Shadowsocks outbound needs a method and a secret reference",
                    ));
                }
            }
        }
        if self.subscriptions.len() > 64 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "最多只能配置 64 个订阅",
            ));
        }
        let mut subscription_ids = std::collections::BTreeSet::new();
        for subscription in &self.subscriptions {
            if subscription.id.is_empty()
                || subscription.id.chars().count() > 64
                || !subscription.id.chars().all(|character| {
                    character.is_ascii_alphanumeric() || matches!(character, '-' | '_')
                })
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "subscription id is invalid",
                ));
            }
            if !subscription_ids.insert(subscription.id.clone()) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "the same subscription id is listed twice",
                ));
            }
            if subscription.name.trim().is_empty()
                || subscription.name.chars().count() > 64
                || subscription.name.chars().any(char::is_control)
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "subscription name must be 1..=64 characters",
                ));
            }
            if let Some(source) = &subscription.source {
                if source.chars().count() > 256 || source.chars().any(char::is_control) {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "subscription source display is invalid",
                    ));
                }
            }
            if let Some(reference) = &subscription.url_reference {
                if reference.is_empty()
                    || reference.chars().count() > 256
                    || reference.chars().any(char::is_control)
                    || reference.chars().any(char::is_whitespace)
                {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "subscription URL reference is invalid",
                    ));
                }
            }
        }
        if let Some(default) = &self.default_outbound {
            let outbound = self
                .outbounds
                .iter()
                .find(|outbound| outbound.id == *default)
                .ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "the default gateway outbound is not configured",
                    )
                })?;
            if !outbound.enabled {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "the default gateway outbound is disabled",
                ));
            }
        }
        let compiled_outbounds: Vec<CompiledOutbound> = self
            .outbounds
            .iter()
            .map(|outbound| CompiledOutbound {
                id: outbound.id.clone(),
                label: outbound.label.clone(),
                kind: outbound.kind.as_str().to_owned(),
                enabled: outbound.enabled,
            })
            .collect();
        // Compiling here catches duplicate rule ids, invalid values, missing
        // node references and the default rule target before anything is
        // persisted or applied.
        CompiledPolicy::compile(
            self.mode,
            &self.rules,
            &self.default_target,
            self.default_outbound.as_deref(),
            &compiled_outbounds,
        )?;
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GatewayState {
    Disabled,
    Starting,
    Running,
    Recovering,
    Stopping,
    Failed,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum GatewaySelection {
    Direct,
    Outbound { id: String },
}

#[derive(Debug, Clone, Serialize)]
pub struct GatewayStatus {
    pub state: GatewayState,
    pub detail: String,
    pub listen: Option<SocketAddr>,
    /// Applied configuration generation. It advances on every `apply` attempt,
    /// including a failed one, so an old status cannot be mistaken for the new
    /// configuration.
    pub generation: u64,
    pub selected: Option<GatewaySelection>,
    pub counters: Option<InboundStatus>,
    pub error: Option<MeshError>,
    pub updated_at_ms: u64,
}

impl GatewayStatus {
    fn initial() -> Self {
        Self {
            state: GatewayState::Disabled,
            detail: "gateway has not been applied".to_owned(),
            listen: None,
            generation: 0,
            selected: None,
            counters: None,
            error: None,
            updated_at_ms: now_ms(),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct GatewayOutboundView {
    pub id: String,
    pub label: String,
    pub kind: GatewayOutboundKind,
    pub endpoint: ProxyEndpoint,
    pub method: Option<String>,
    pub enabled: bool,
    pub is_default: bool,
    pub state: OutboundState,
    pub latency_ms: Option<u64>,
    pub detail: Option<String>,
    pub subscription_id: Option<String>,
    pub has_credentials: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct GatewayRuleView {
    pub id: String,
    pub kind: crate::policy::GatewayRuleKind,
    pub value: String,
    pub target: RuleTarget,
    pub target_label: String,
    pub hits: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GatewayDefaultRuleView {
    pub target: RuleTarget,
    pub target_label: String,
    pub hits: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct GatewaySubscriptionView {
    pub id: String,
    pub name: String,
    pub source: Option<String>,
    pub updated_at_ms: u64,
    pub node_count: usize,
    pub refreshable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct GatewayView {
    pub config: GatewayConfig,
    pub status: GatewayStatus,
    pub outbounds: Vec<GatewayOutboundView>,
    pub rules: Vec<GatewayRuleView>,
    pub default_rule: GatewayDefaultRuleView,
    pub subscriptions: Vec<GatewaySubscriptionView>,
}

struct GatewayRouting {
    policy: CompiledPolicy,
    outbounds: BTreeMap<String, Arc<dyn InboundOutbound>>,
    direct: Arc<dyn InboundOutbound>,
    dns_timeout: Duration,
}

impl GatewayRouting {
    fn target_udp(&self, target: &CompiledTarget) -> bool {
        if target.is_direct() {
            return true;
        }
        if target.is_reject() {
            return false;
        }
        target
            .outbound_id
            .as_ref()
            .and_then(|id| self.outbounds.get(id))
            .is_some_and(|outbound| outbound.udp_supported())
    }
}

#[async_trait]
impl IngressRouter for GatewayRouting {
    async fn route(&self, target: &ProxyTarget) -> Result<RouteDecision, RouteFailure> {
        let mut resolved: Vec<IpAddr> = Vec::new();
        let mut attempts = 0;
        let decision = loop {
            attempts += 1;
            match self.policy.decide(target, &resolved) {
                PolicyDecision::Matched {
                    rule_id,
                    rule_label,
                    target,
                    resolved_ips,
                } => {
                    break (rule_id, rule_label, target, resolved_ips);
                }
                PolicyDecision::NeedDns => {
                    if attempts > 1 {
                        return Err(RouteFailure {
                            kind: RouteFailureKind::DnsFailure,
                            rule: None,
                            outbound: None,
                            error: MeshError::with_context(
                                ErrorCode::DnsResolutionFailed,
                                "CIDR rule matching still requires DNS after resolution",
                            ),
                        });
                    }
                    resolved =
                        resolve_host(&target.host, self.dns_timeout)
                            .await
                            .map_err(|error| RouteFailure {
                                kind: RouteFailureKind::DnsFailure,
                                rule: None,
                                outbound: None,
                                error,
                            })?;
                }
            }
        };
        let (rule_id, rule_label, target, resolved_ips) = decision;
        let rule = RuleRef {
            id: rule_id,
            label: rule_label,
        };
        if target.is_reject() {
            return Err(RouteFailure {
                kind: RouteFailureKind::RuleRejected,
                rule: Some(rule),
                outbound: None,
                error: MeshError::with_context(ErrorCode::PermissionDenied, "网关规则拒绝了该连接"),
            });
        }
        if target.is_direct() {
            return Ok(RouteDecision {
                rule,
                outbound: OutboundRef {
                    id: "direct".to_owned(),
                    label: "DIRECT".to_owned(),
                    kind: "direct".to_owned(),
                },
                connector: self.direct.clone(),
                resolved_ips,
            });
        }
        let Some(id) = target.outbound_id.as_deref() else {
            return Err(RouteFailure {
                kind: RouteFailureKind::OutboundUnavailable,
                rule: Some(rule),
                outbound: None,
                error: MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "网关规则没有可用的出口",
                ),
            });
        };
        let outbound = OutboundRef {
            id: id.to_owned(),
            label: target.label.clone(),
            kind: target.kind.clone(),
        };
        if !target.enabled {
            return Err(RouteFailure {
                kind: RouteFailureKind::OutboundUnavailable,
                rule: Some(rule),
                outbound: Some(outbound),
                error: MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("节点 {} 已在代理页禁用", target.label),
                ),
            });
        }
        let Some(connector) = self.outbounds.get(id).cloned() else {
            return Err(RouteFailure {
                kind: RouteFailureKind::OutboundUnavailable,
                rule: Some(rule),
                outbound: Some(outbound),
                error: MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("节点 {} 当前不可用", target.label),
                ),
            });
        };
        Ok(RouteDecision {
            rule,
            outbound,
            connector,
            resolved_ips,
        })
    }

    fn udp_capable(&self) -> bool {
        match self.policy.mode {
            GatewayMode::Direct => true,
            GatewayMode::Global => self.target_udp(&self.policy.global),
            GatewayMode::Rule => {
                self.policy
                    .rules
                    .iter()
                    .any(|rule| self.target_udp(&rule.target))
                    || self.target_udp(&self.policy.default.target)
            }
        }
    }
}

async fn resolve_host(host: &str, timeout: Duration) -> Result<Vec<IpAddr>, MeshError> {
    let addresses = tokio::time::timeout(timeout, tokio::net::lookup_host((host, 0u16)))
        .await
        .map_err(|_| {
            MeshError::with_context(
                ErrorCode::PlatformTimeout,
                format!("resolving {host} for CIDR matching timed out"),
            )
        })?
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::DnsResolutionFailed,
                format!("resolving {host} for CIDR matching failed: {error}"),
            )
        })?;
    let mut seen = std::collections::BTreeSet::new();
    let mut result = Vec::new();
    for address in addresses {
        if seen.insert(address.ip()) {
            result.push(address.ip());
        }
    }
    if result.is_empty() {
        return Err(MeshError::with_context(
            ErrorCode::DnsResolutionFailed,
            format!("{host} did not resolve to any address"),
        ));
    }
    Ok(result)
}

/// A UI-facing probe result. `udp: None` means the UDP data plane was not
/// exercised; it is never upgraded to a success from a capability declaration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GatewayProbe {
    pub outbound_id: Option<String>,
    pub kind: String,
    pub target: String,
    pub available: bool,
    pub handshake: ProxyHandshake,
    pub tcp: bool,
    pub udp: Option<bool>,
    pub latency_ms: Option<u64>,
    pub detail: String,
    pub checked_at_ms: u64,
}

#[derive(Debug, Clone)]
pub struct GatewayOptions {
    pub probe_target: ProxyTarget,
    pub probe_timeout: Duration,
    pub stop_timeout: Duration,
}

impl Default for GatewayOptions {
    fn default() -> Self {
        Self {
            probe_target: ProxyTarget::new("example.com", 80).expect("valid default probe target"),
            probe_timeout: Duration::from_secs(5),
            stop_timeout: Duration::from_secs(5),
        }
    }
}

pub struct GatewayRuntime {
    secrets: Arc<dyn SecretResolver>,
    options: GatewayOptions,
    inner: Arc<Inner>,
    /// Opt-in HTTPS debugging state. It exists even when disabled so the UI can
    /// read the (empty) capture and the settings without a separate lifecycle.
    https_debug: Arc<crate::https_intercept::HttpsDebugRuntime>,
}

struct Inner {
    /// Serializes apply/stop and the monitor's failure transition.
    op: Mutex<()>,
    /// Both mutexes are only held across pure state reads/writes. Keeping them
    /// synchronous lets Drop cancel a listener that would otherwise outlive
    /// the desktop service in tests or on shutdown.
    active: StdMutex<Option<ActiveGateway>>,
    registry: StdMutex<OutboundRegistry>,
    status: StdMutex<GatewayStatus>,
    next_generation: AtomicU64,
    tracker: Arc<ConnectionTracker>,
}

struct ActiveGateway {
    generation: u64,
    cancel: CancellationToken,
    cancel_requested: bool,
    exit: Arc<ServerExit>,
    task: JoinHandle<()>,
    listen: SocketAddr,
    counters: Arc<InboundCounters>,
    router: Arc<RouterSlot>,
}

struct ServerExit {
    tx: watch::Sender<Option<Result<(), MeshError>>>,
}

impl ServerExit {
    fn result(&self) -> Option<Result<(), MeshError>> {
        self.tx.borrow().clone()
    }

    async fn wait(&self, timeout: Duration) -> bool {
        if self.result().is_some() {
            return true;
        }
        let mut rx = self.tx.subscribe();
        tokio::time::timeout(timeout, async {
            while rx.borrow().is_none() {
                if rx.changed().await.is_err() {
                    return;
                }
            }
        })
        .await
        .is_ok()
    }
}

impl GatewayRuntime {
    pub fn new(secrets: Arc<dyn SecretResolver>, options: GatewayOptions) -> Arc<Self> {
        Arc::new(Self {
            secrets,
            options,
            https_debug: Arc::new(crate::https_intercept::HttpsDebugRuntime::default()),
            inner: Arc::new(Inner {
                op: Mutex::new(()),
                active: StdMutex::new(None),
                registry: StdMutex::new(OutboundRegistry::new()),
                status: StdMutex::new(GatewayStatus::initial()),
                next_generation: AtomicU64::new(0),
                tracker: ConnectionTracker::new(default_process_lookup()),
            }),
        })
    }

    pub fn https_debug(&self) -> Arc<crate::https_intercept::HttpsDebugRuntime> {
        self.https_debug.clone()
    }

    pub fn connections(&self) -> crate::connections::ConnectionSnapshot {
        self.inner.tracker.snapshot()
    }

    pub fn disconnect_connection(&self, id: u64) -> bool {
        self.inner.tracker.disconnect(id)
    }

    /// Apply a complete configuration. The previous listener is stopped
    /// first; if the new configuration fails verification or binding, the
    /// runtime stays `Failed` with no listener. There is no fallback to the
    /// previous outbound and no fallback to Direct.
    pub async fn apply(
        self: &Arc<Self>,
        config: GatewayConfig,
    ) -> Result<GatewayStatus, MeshError> {
        config.validate()?;
        if config.enabled && config.listen_port != 0 {
            ensure_no_self_loop(
                &config,
                SocketAddr::from(([127, 0, 0, 1], config.listen_port)),
            )?;
        }
        let generation = self.inner.next_generation.fetch_add(1, Ordering::SeqCst) + 1;
        let _operation = self.inner.op.lock().await;
        let active_info = {
            let active = self
                .inner
                .active
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            active
                .as_ref()
                .map(|gateway| (gateway.listen, gateway.router.clone()))
        };
        if config.enabled {
            if let Some((listen, _)) = &active_info {
                if config.listen_port == 0 || config.listen_port == listen.port() {
                    // Reject an auto-port self loop before touching the
                    // running listener, so the old state stays truthful.
                    ensure_no_self_loop(&config, *listen)?;
                }
            }
        }
        let registry = {
            let previous = self
                .inner
                .registry
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            build_registry(&config, Some(&previous))
        };
        let registry = match registry {
            Ok(registry) => registry,
            Err(error) => {
                if active_info.is_none() {
                    self.set_failed(&error);
                }
                return Err(error);
            }
        };
        let routing = if config.enabled {
            match self.build_routing(&config).await {
                Ok(routing) => Some(routing),
                Err(error) => {
                    if active_info.is_none() {
                        self.set_failed(&error);
                    }
                    return Err(error);
                }
            }
        } else {
            None
        };
        *self
            .inner
            .registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = registry;
        if !config.enabled {
            if let Err(error) = self.stop_active().await {
                self.set_failed(&error);
                return Err(error);
            }
            self.set_status(disabled_status(generation, "gateway is disabled"));
            return Ok(self.status().await);
        }

        let routing = routing.expect("enabled gateways have a routing table");
        let can_reuse = active_info.as_ref().is_some_and(|(listen, _)| {
            config.listen_port == 0 || config.listen_port == listen.port()
        });
        if can_reuse {
            let reused = {
                let active = self
                    .inner
                    .active
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                active.as_ref().map(|active| {
                    // Hot update: existing tunnels keep the Arc they already
                    // routed to; only new connections read the new table.
                    active.router.replace(routing.clone());
                    active.listen
                })
            };
            if let Some(listen) = reused {
                self.set_status(running_status(&config, listen, generation));
                return Ok(self.status().await);
            }
        }

        let was_running = active_info.is_some();
        if let Err(error) = self.stop_active().await {
            self.set_failed(&error);
            return Err(error);
        }
        let state = if was_running {
            GatewayState::Recovering
        } else {
            GatewayState::Starting
        };
        self.set_status(GatewayStatus {
            state,
            detail: "gateway is starting".to_owned(),
            listen: None,
            generation,
            selected: selected_for(&config),
            counters: None,
            error: None,
            updated_at_ms: now_ms(),
        });

        let slot = RouterSlot::new(routing);
        let bind = SocketAddr::from(([127, 0, 0, 1], config.listen_port));
        let server = match InboundServer::bind_routed_with_debug(
            bind,
            slot.clone(),
            InboundLimits::default(),
            self.inner.tracker.clone(),
            Some(self.https_debug.clone()),
        )
        .await
        {
            Ok(server) => server,
            Err(error) => {
                self.set_failed(&error);
                return Err(error);
            }
        };
        let listen = match server.local_addr() {
            Ok(listen) => listen,
            Err(error) => {
                self.set_failed(&error);
                return Err(error);
            }
        };
        if let Err(error) = ensure_no_self_loop(&config, listen) {
            drop(server);
            self.set_failed(&error);
            return Err(error);
        }
        let counters = server.counters();
        let cancel = CancellationToken::new();
        let server_cancel = cancel.clone();
        let (tx, _) = watch::channel::<Option<Result<(), MeshError>>>(None);
        let exit = Arc::new(ServerExit { tx });
        let sender = exit.tx.clone();
        let task = tokio::spawn(async move {
            let result = server.run(server_cancel).await;
            let _ = sender.send(Some(result));
        });
        self.spawn_monitor(generation, exit.tx.subscribe());
        *self
            .inner
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ActiveGateway {
            generation,
            cancel,
            cancel_requested: false,
            exit,
            task,
            listen,
            counters,
            router: slot,
        });
        self.set_status(running_status(&config, listen, generation));
        Ok(self.status().await)
    }

    /// Stop the loopback listener. The operation is bounded; a listener that
    /// does not stop is reported as a failure, not as a clean shutdown.
    pub async fn stop(self: &Arc<Self>) -> Result<GatewayStatus, MeshError> {
        let _operation = self.inner.op.lock().await;
        if let Err(error) = self.stop_active().await {
            self.set_failed(&error);
            return Err(error);
        }
        let generation = self.inner.next_generation.load(Ordering::SeqCst);
        self.set_status(GatewayStatus {
            state: GatewayState::Disabled,
            detail: "gateway stopped by the user".to_owned(),
            listen: None,
            generation,
            selected: None,
            counters: None,
            error: None,
            updated_at_ms: now_ms(),
        });
        Ok(self.status().await)
    }

    pub async fn status(&self) -> GatewayStatus {
        let active = self
            .inner
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut counters = None;
        let mut unexpected = None;
        if let Some(current) = active.as_ref() {
            counters = Some(current.counters.snapshot(current.listen));
            if !current.cancel_requested {
                if let Some(outcome) = current.exit.result() {
                    unexpected = Some(match outcome {
                        Err(error) => error,
                        Ok(()) => MeshError::with_context(
                            ErrorCode::InternalError,
                            "the loopback ingress stopped without a cancellation request",
                        ),
                    });
                }
            }
        }
        let state = self.current_state();
        drop(active);
        if let Some(error) = unexpected {
            if matches!(
                state,
                GatewayState::Running | GatewayState::Starting | GatewayState::Recovering
            ) {
                self.set_failed(&error);
            }
        }
        let mut status = self
            .inner
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        if matches!(
            status.state,
            GatewayState::Running | GatewayState::Recovering
        ) {
            status.counters = counters;
        }
        status
    }

    pub async fn view(&self, config: &GatewayConfig) -> GatewayView {
        let status = self.status().await;
        let registry = self
            .inner
            .registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let now = now_ms();
        let outbounds = config
            .outbounds
            .iter()
            .map(|outbound| {
                let registered = OutboundId::parse(&outbound.id)
                    .ok()
                    .and_then(|id| registry.get(&id));
                let state = registered
                    .map(|registered| registered.state(now))
                    .unwrap_or(OutboundState::Discovered);
                let latency_ms = registered
                    .and_then(|registered| registered.health.as_ref())
                    .and_then(|health| health.latency_ms);
                let detail = registered
                    .and_then(|registered| registered.health.as_ref())
                    .map(|health| health.detail.clone())
                    .or_else(|| registered.and_then(|registered| registered.last_error.clone()));
                GatewayOutboundView {
                    id: outbound.id.clone(),
                    label: outbound.label.clone(),
                    kind: outbound.kind,
                    endpoint: outbound.endpoint.clone(),
                    method: outbound.method.clone(),
                    enabled: outbound.enabled,
                    is_default: config.default_outbound.as_deref() == Some(outbound.id.as_str()),
                    state,
                    latency_ms,
                    detail,
                    subscription_id: outbound.subscription_id.clone(),
                    has_credentials: outbound.secret_reference.is_some(),
                }
            })
            .collect();
        let hits = self.inner.tracker.rule_hits();
        let rules = config
            .rules
            .iter()
            .map(|rule| GatewayRuleView {
                id: rule.id.clone(),
                kind: rule.kind,
                value: rule
                    .normalized_value()
                    .unwrap_or_else(|_| rule.value.trim().to_owned()),
                target: rule.target.clone(),
                target_label: target_label(config, &rule.target),
                hits: hits.get(&rule.id).map(|entry| entry.hits).unwrap_or(0),
            })
            .collect();
        let default_rule = GatewayDefaultRuleView {
            target: config.default_target.clone(),
            target_label: target_label(config, &config.default_target),
            hits: hits
                .get(DEFAULT_RULE_ID)
                .map(|entry| entry.hits)
                .unwrap_or(0),
        };
        let subscriptions = config
            .subscriptions
            .iter()
            .map(|subscription| GatewaySubscriptionView {
                id: subscription.id.clone(),
                name: subscription.name.clone(),
                source: subscription.source.clone(),
                updated_at_ms: subscription.updated_at_ms,
                node_count: config
                    .outbounds
                    .iter()
                    .filter(|outbound| {
                        outbound.subscription_id.as_deref() == Some(&subscription.id)
                    })
                    .count(),
                refreshable: subscription.url_reference.is_some(),
            })
            .collect();
        GatewayView {
            config: config.clone(),
            status,
            outbounds,
            rules,
            default_rule,
            subscriptions,
        }
    }

    /// Probe one outbound (or Direct when `id` is `None`) with a real protocol
    /// exchange. The registry health is updated, but the result is returned
    /// even if the outbound is not the current default.
    pub async fn probe_outbound(
        &self,
        config: &GatewayConfig,
        id: Option<&str>,
        target: &ProxyTarget,
    ) -> Result<GatewayProbe, MeshError> {
        config.validate()?;
        let probe = match id {
            None => probe_direct(target, self.options.probe_timeout).await,
            Some(id) => {
                let outbound = config
                    .outbounds
                    .iter()
                    .find(|outbound| outbound.id == id)
                    .ok_or_else(|| {
                        MeshError::with_context(
                            ErrorCode::InvalidConfiguration,
                            "gateway outbound is not configured",
                        )
                    })?;
                self.probe_config(outbound, target).await?
            }
        };
        if let Some(id) = id {
            self.record_probe(id, &probe);
        }
        Ok(probe)
    }

    async fn probe_config(
        &self,
        outbound: &GatewayOutboundConfig,
        target: &ProxyTarget,
    ) -> Result<GatewayProbe, MeshError> {
        match outbound.kind {
            GatewayOutboundKind::HttpConnect | GatewayOutboundKind::Socks5 => {
                let protocol = match outbound.kind {
                    GatewayOutboundKind::HttpConnect => ProxyProtocol::HttpConnect,
                    GatewayOutboundKind::Socks5 => ProxyProtocol::Socks5,
                    GatewayOutboundKind::Shadowsocks => unreachable!(),
                };
                let credentials = self.resolve_credentials(outbound).await?;
                let probe = proxy::probe_with_credentials(
                    protocol,
                    &outbound.endpoint,
                    credentials.as_ref(),
                    target,
                    self.options.probe_timeout,
                )
                .await;
                Ok(proxy_probe_to_gateway(Some(&outbound.id), &probe))
            }
            GatewayOutboundKind::Shadowsocks => {
                let method = outbound.method.as_deref().ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "a Shadowsocks outbound needs a method",
                    )
                })?;
                let reference = outbound.secret_reference.as_deref().ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "a Shadowsocks outbound needs a secret reference",
                    )
                })?;
                let secret = self.secrets.resolve(reference).await?;
                let client = ShadowsocksClient::new(
                    &outbound.endpoint,
                    method,
                    &secret,
                    self.options.probe_timeout,
                )?;
                let probe = client.probe(target, self.options.probe_timeout).await;
                Ok(proxy_probe_to_gateway(Some(&outbound.id), &probe))
            }
        }
    }

    async fn resolve_credentials(
        &self,
        outbound: &GatewayOutboundConfig,
    ) -> Result<Option<ProxyCredentials>, MeshError> {
        if !matches!(
            outbound.kind,
            GatewayOutboundKind::HttpConnect | GatewayOutboundKind::Socks5
        ) {
            return Ok(None);
        }
        let Some(reference) = outbound.secret_reference.as_deref() else {
            return Ok(None);
        };
        let secret = self.secrets.resolve(reference).await?;
        ProxyCredentials::from_secret(&secret).map(Some)
    }

    async fn build_routing(
        &self,
        config: &GatewayConfig,
    ) -> Result<Arc<GatewayRouting>, MeshError> {
        let direct: Arc<dyn InboundOutbound> =
            Arc::new(DirectOutbound::new(OutboundId::parse("ob_direct")?));
        let mut outbounds: BTreeMap<String, Arc<dyn InboundOutbound>> = BTreeMap::new();
        for outbound in config.outbounds.iter().filter(|outbound| outbound.enabled) {
            outbounds.insert(outbound.id.clone(), self.build_outbound(outbound).await?);
        }
        let compiled_outbounds: Vec<CompiledOutbound> = config
            .outbounds
            .iter()
            .map(|outbound| CompiledOutbound {
                id: outbound.id.clone(),
                label: outbound.label.clone(),
                kind: outbound.kind.as_str().to_owned(),
                enabled: outbound.enabled,
            })
            .collect();
        let policy = CompiledPolicy::compile(
            config.mode,
            &config.rules,
            &config.default_target,
            config.default_outbound.as_deref(),
            &compiled_outbounds,
        )?;
        Ok(Arc::new(GatewayRouting {
            policy,
            outbounds,
            direct,
            dns_timeout: Duration::from_secs(5),
        }))
    }

    async fn build_outbound(
        &self,
        outbound: &GatewayOutboundConfig,
    ) -> Result<Arc<dyn InboundOutbound>, MeshError> {
        let id = OutboundId::parse(&outbound.id)?;
        match outbound.kind {
            GatewayOutboundKind::HttpConnect | GatewayOutboundKind::Socks5 => {
                let protocol = match outbound.kind {
                    GatewayOutboundKind::HttpConnect => ProxyProtocol::HttpConnect,
                    GatewayOutboundKind::Socks5 => ProxyProtocol::Socks5,
                    GatewayOutboundKind::Shadowsocks => unreachable!(),
                };
                let config = NativeProxyConfig {
                    protocol,
                    endpoint: outbound.endpoint.clone(),
                    secret_reference: outbound.secret_reference.clone(),
                };
                let credentials = self.resolve_credentials(outbound).await?;
                Ok(Arc::new(NativeProxyOutbound::new_with_credentials(
                    id,
                    config,
                    credentials,
                    self.options.probe_timeout,
                )?))
            }
            GatewayOutboundKind::Shadowsocks => {
                let method = outbound.method.as_deref().ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "a Shadowsocks outbound needs a method",
                    )
                })?;
                let reference = outbound.secret_reference.as_deref().ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "a Shadowsocks outbound needs a secret reference",
                    )
                })?;
                let secret = self.secrets.resolve(reference).await?;
                Ok(Arc::new(ShadowsocksOutbound::new(
                    id,
                    &outbound.endpoint,
                    method,
                    &secret,
                    self.options.probe_timeout,
                )?))
            }
        }
    }

    fn record_probe(&self, id: &str, probe: &GatewayProbe) {
        let Ok(id) = OutboundId::parse(id) else {
            return;
        };
        let mut registry = self
            .inner
            .registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(existing) = registry.get(&id) else {
            return;
        };
        let now = probe.checked_at_ms;
        if existing.lifecycle != OutboundLifecycle::Available {
            let _ = registry.begin_verification(&id, now);
        }
        if probe.available {
            let _ = registry.mark_available(
                &id,
                OutboundHealth {
                    latency_ms: probe.latency_ms,
                    checked_at_ms: now,
                    detail: probe.detail.clone(),
                },
            );
        } else {
            registry.mark_unavailable(&id, probe.detail.clone(), now);
        }
    }

    fn spawn_monitor(
        self: &Arc<Self>,
        generation: u64,
        mut receiver: watch::Receiver<Option<Result<(), MeshError>>>,
    ) {
        let weak: Weak<Self> = Arc::downgrade(self);
        tokio::spawn(async move {
            loop {
                if receiver.borrow().is_some() {
                    break;
                }
                if receiver.changed().await.is_err() {
                    return;
                }
            }
            if let Some(runtime) = weak.upgrade() {
                runtime.on_server_exit(generation).await;
            }
        });
    }

    async fn on_server_exit(self: &Arc<Self>, generation: u64) {
        let _operation = self.inner.op.lock().await;
        let active = self
            .inner
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(current) = active.as_ref() else {
            return;
        };
        if current.generation != generation || current.cancel_requested {
            return;
        }
        let error = match current.exit.result() {
            Some(Err(error)) => error,
            _ => MeshError::with_context(
                ErrorCode::InternalError,
                "the loopback ingress stopped without a cancellation request",
            ),
        };
        drop(active);
        self.set_failed(&error);
    }

    async fn stop_active(&self) -> Result<(), MeshError> {
        if self
            .inner
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .is_some()
        {
            let generation = self.inner.next_generation.load(Ordering::SeqCst);
            let previous = self
                .inner
                .status
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            self.set_status(GatewayStatus {
                state: GatewayState::Stopping,
                detail: "gateway is stopping".to_owned(),
                listen: previous.listen,
                generation,
                selected: previous.selected,
                counters: None,
                error: None,
                updated_at_ms: now_ms(),
            });
        }
        let Some(mut active) = self
            .inner
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
        else {
            return Ok(());
        };
        active.cancel_requested = true;
        active.cancel.cancel();
        if !active.exit.wait(self.options.stop_timeout).await {
            active.task.abort();
            return Err(MeshError::with_context(
                ErrorCode::StopTimeout,
                "the loopback ingress did not stop within the shutdown bound",
            ));
        }
        let _ = tokio::time::timeout(self.options.stop_timeout, &mut active.task).await;
        Ok(())
    }

    fn current_state(&self) -> GatewayState {
        self.inner
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .state
    }

    fn set_status(&self, status: GatewayStatus) {
        *self
            .inner
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = status;
    }

    fn set_failed(&self, error: &MeshError) {
        let mut status = self
            .inner
            .status
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        status.state = GatewayState::Failed;
        status.detail = format!("gateway failed: {}", error.code.name());
        status.listen = None;
        status.counters = None;
        status.error = Some(error.clone());
        status.updated_at_ms = now_ms();
    }
}

impl Drop for GatewayRuntime {
    fn drop(&mut self) {
        if let Ok(mut active) = self.inner.active.lock() {
            if let Some(mut gateway) = active.take() {
                gateway.cancel_requested = true;
                gateway.cancel.cancel();
                gateway.task.abort();
            }
        }
    }
}

fn selected_for(config: &GatewayConfig) -> Option<GatewaySelection> {
    Some(match config.default_outbound.as_deref() {
        None => GatewaySelection::Direct,
        Some(id) => GatewaySelection::Outbound { id: id.to_owned() },
    })
}

fn target_label(config: &GatewayConfig, target: &RuleTarget) -> String {
    match target {
        RuleTarget::Direct => "直连".to_owned(),
        RuleTarget::Reject => "拒绝".to_owned(),
        RuleTarget::DefaultExit => match config.default_outbound.as_deref() {
            None => "默认出口（直连）".to_owned(),
            Some(id) => config
                .outbounds
                .iter()
                .find(|outbound| outbound.id == id)
                .map(|outbound| format!("默认出口（{}）", outbound.label))
                .unwrap_or_else(|| "默认出口（节点已移除）".to_owned()),
        },
        RuleTarget::Outbound { id } => config
            .outbounds
            .iter()
            .find(|outbound| outbound.id == *id)
            .map(|outbound| outbound.label.clone())
            .unwrap_or_else(|| "节点已移除".to_owned()),
    }
}

fn running_status(config: &GatewayConfig, listen: SocketAddr, generation: u64) -> GatewayStatus {
    let default = config
        .default_outbound
        .as_deref()
        .and_then(|id| {
            config
                .outbounds
                .iter()
                .find(|outbound| outbound.id == id)
                .map(|outbound| outbound.label.as_str())
        })
        .unwrap_or("DIRECT");
    GatewayStatus {
        state: GatewayState::Running,
        detail: format!(
            "loopback mixed ingress is listening; mode {}; default exit {}",
            config.mode.as_str(),
            default
        ),
        listen: Some(listen),
        generation,
        selected: selected_for(config),
        counters: None,
        error: None,
        updated_at_ms: now_ms(),
    }
}

fn disabled_status(generation: u64, detail: impl Into<String>) -> GatewayStatus {
    GatewayStatus {
        state: GatewayState::Disabled,
        detail: detail.into(),
        listen: None,
        generation,
        selected: None,
        counters: None,
        error: None,
        updated_at_ms: now_ms(),
    }
}

fn ensure_no_self_loop(config: &GatewayConfig, listen: SocketAddr) -> Result<(), MeshError> {
    if let Some(outbound) = config
        .outbounds
        .iter()
        .filter(|outbound| outbound.enabled)
        .find(|outbound| outbound_is_own_listener(&outbound.endpoint, listen))
    {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!(
                "enabled outbound {} points at the gateway's own listen port (proxy loop)",
                outbound.label
            ),
        ));
    }
    Ok(())
}

fn outbound_is_own_listener(endpoint: &ProxyEndpoint, listen: SocketAddr) -> bool {
    endpoint.port == listen.port()
        && (endpoint.host.eq_ignore_ascii_case("localhost")
            || endpoint
                .host
                .parse::<std::net::IpAddr>()
                .map(|ip| ip.is_loopback())
                .unwrap_or(false))
}

fn build_registry(
    config: &GatewayConfig,
    previous: Option<&OutboundRegistry>,
) -> Result<OutboundRegistry, MeshError> {
    let mut registry = OutboundRegistry::new();
    let now = now_ms();
    for outbound in &config.outbounds {
        let registration = outbound.registration()?;
        let id = registry.register(registration, now)?;
        if id.as_str() != outbound.id {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "gateway outbound id does not match its identity",
            ));
        }
        if let Some(previous) = previous.and_then(|registry| registry.get(&id)) {
            let unchanged = registry.get(&id).is_some_and(|current| {
                current.configuration_reference == previous.configuration_reference
                    && current.secret_reference == previous.secret_reference
            });
            if unchanged {
                if let Some(current) = registry.get_mut(&id) {
                    current.lifecycle = previous.lifecycle;
                    current.health = previous.health.clone();
                    current.last_error = previous.last_error.clone();
                    current.updated_at_ms = previous.updated_at_ms;
                }
            }
        }
        registry.set_enabled(&id, outbound.enabled, now)?;
    }
    Ok(registry)
}

fn proxy_probe_to_gateway(id: Option<&str>, probe: &ProxyProbe) -> GatewayProbe {
    GatewayProbe {
        outbound_id: id.map(ToOwned::to_owned),
        kind: probe.protocol.as_str().to_owned(),
        target: probe.target.authority(),
        available: probe.is_available(),
        handshake: probe.handshake,
        tcp: probe.tcp_connect_supported,
        udp: probe.udp_supported,
        latency_ms: probe.latency_ms,
        detail: probe.detail.clone(),
        checked_at_ms: probe.observed_at_ms,
    }
}

async fn probe_direct(target: &ProxyTarget, timeout: Duration) -> GatewayProbe {
    let started = Instant::now();
    let outcome = tokio::time::timeout(
        timeout,
        tokio::net::TcpStream::connect((target.host.as_str(), target.port)),
    )
    .await;
    let (handshake, detail) = match outcome {
        Ok(Ok(_)) => (
            ProxyHandshake::Available,
            format!("direct TCP connection to {} succeeded", target.authority()),
        ),
        Ok(Err(error)) => (
            ProxyHandshake::Unreachable,
            format!(
                "direct TCP connection to {} failed: {error}",
                target.authority()
            ),
        ),
        Err(_) => (
            ProxyHandshake::Timeout,
            format!("direct TCP connection to {} timed out", target.authority()),
        ),
    };
    GatewayProbe {
        outbound_id: None,
        kind: "direct".to_owned(),
        target: target.authority(),
        available: handshake == ProxyHandshake::Available,
        handshake,
        tcp: handshake == ProxyHandshake::Available,
        udp: None,
        latency_ms: Some(started.elapsed().as_millis() as u64),
        detail,
        checked_at_ms: now_ms(),
    }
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
    use std::collections::BTreeMap;

    use async_trait::async_trait;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::net::{TcpListener, TcpStream, UdpSocket};

    use crate::shadowsocks::tests::{
        endpoint, spawn_shadowsocks_dual_server, spawn_shadowsocks_tcp_server, spawn_tcp_echo,
        spawn_udp_echo, METHOD, PASSWORD,
    };

    #[derive(Default)]
    struct StaticSecrets(BTreeMap<String, Zeroizing<String>>);

    impl StaticSecrets {
        fn new(reference: &str, secret: &str) -> Self {
            let mut map = BTreeMap::new();
            map.insert(reference.to_owned(), Zeroizing::new(secret.to_owned()));
            Self(map)
        }
    }

    #[async_trait]
    impl SecretResolver for StaticSecrets {
        async fn resolve(&self, reference: &str) -> Result<Zeroizing<String>, MeshError> {
            self.0
                .get(reference)
                .map(|secret| Zeroizing::new(secret.to_string()))
                .ok_or_else(|| {
                    MeshError::with_context(ErrorCode::SecretStoreFailed, "missing test secret")
                })
        }
    }

    async fn socks5_round_trip(proxy: SocketAddr, target: SocketAddr) -> Vec<u8> {
        let mut client = TcpStream::connect(proxy).await.unwrap();
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut greeting = [0u8; 2];
        client.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [5, 0]);
        let mut request = vec![5, 1, 0, 1];
        request.extend_from_slice(&[127, 0, 0, 1]);
        request.extend_from_slice(&target.port().to_be_bytes());
        client.write_all(&request).await.unwrap();
        let mut reply = [0u8; 10];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[1], 0);
        client.write_all(b"ping").await.unwrap();
        let mut echo = [0u8; 4];
        client.read_exact(&mut echo).await.unwrap();
        echo.to_vec()
    }

    fn options_for(target: SocketAddr) -> GatewayOptions {
        GatewayOptions {
            probe_target: ProxyTarget::new(target.ip().to_string(), target.port()).unwrap(),
            probe_timeout: Duration::from_secs(2),
            stop_timeout: Duration::from_secs(2),
        }
    }

    async fn open_udp_association(proxy: SocketAddr) -> (TcpStream, SocketAddr) {
        let mut client = TcpStream::connect(proxy).await.unwrap();
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut greeting = [0u8; 2];
        client.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [5, 0]);
        client
            .write_all(&[5, 3, 0, 1, 0, 0, 0, 0, 0, 0])
            .await
            .unwrap();
        let mut reply = [0u8; 10];
        client.read_exact(&mut reply).await.unwrap();
        assert_eq!(reply[1], 0);
        let relay = SocketAddr::from((
            std::net::Ipv4Addr::new(reply[4], reply[5], reply[6], reply[7]),
            u16::from_be_bytes([reply[8], reply[9]]),
        ));
        (client, relay)
    }

    #[tokio::test]
    async fn udp_ingress_reaches_a_target_through_native_shadowsocks() {
        let tcp_echo = spawn_tcp_echo().await;
        let udp_echo = spawn_udp_echo().await;
        let (server, cancel) = spawn_shadowsocks_dual_server(METHOD, PASSWORD).await;
        let (config, _) = shadowsocks_config(server, PASSWORD);
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::new("test/shadowsocks", PASSWORD)),
            options_for(tcp_echo),
        );
        let status = runtime.apply(config).await.unwrap();
        assert_eq!(status.state, GatewayState::Running);
        let listen = status.listen.unwrap();
        let (_control, relay) = open_udp_association(listen).await;
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut request = vec![0u8, 0, 0, 1];
        request.extend_from_slice(&[127, 0, 0, 1]);
        request.extend_from_slice(&udp_echo.port().to_be_bytes());
        request.extend_from_slice(b"ss-udp");
        client.send_to(&request, relay).await.unwrap();
        let mut buffer = [0u8; 4096];
        let (read, _) = tokio::time::timeout(Duration::from_secs(3), client.recv_from(&mut buffer))
            .await
            .expect("UDP through native Shadowsocks must reach the target")
            .unwrap();
        assert_eq!(&buffer[10..read], b"ss-udp");
        runtime.stop().await.unwrap();
        cancel.cancel();
    }

    #[tokio::test]
    async fn direct_gateway_starts_serves_and_stops() {
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::default()),
            GatewayOptions::default(),
        );
        let status = runtime
            .apply(GatewayConfig {
                enabled: true,
                listen_port: 0,
                default_outbound: None,
                outbounds: Vec::new(),
                ..GatewayConfig::default()
            })
            .await
            .unwrap();
        assert_eq!(status.state, GatewayState::Running);
        let listen = status.listen.expect("a bound listener has an address");
        assert!(listen.ip().is_loopback());
        let echo = spawn_tcp_echo().await;
        assert_eq!(socks5_round_trip(listen, echo).await, b"ping");

        let stopped = runtime.stop().await.unwrap();
        assert_eq!(stopped.state, GatewayState::Disabled);
        assert!(stopped.listen.is_none());
        // Do not probe the old port afterwards: a parallel test can reuse an
        // ephemeral port and turn a shutdown check into a false failure. The
        // bounded stop above waits for the ingress task to end; the
        // InboundServer tests separately cover listener closure.
    }

    #[tokio::test]
    async fn a_conflicting_fixed_port_fails_closed() {
        let occupied = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = occupied.local_addr().unwrap().port();
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::default()),
            GatewayOptions::default(),
        );
        let error = runtime
            .apply(GatewayConfig {
                enabled: true,
                listen_port: port,
                default_outbound: None,
                outbounds: Vec::new(),
                ..GatewayConfig::default()
            })
            .await
            .expect_err("a fixed occupied port must not be moved silently");
        assert_eq!(error.code, ErrorCode::PlatformIo);
        let status = runtime.status().await;
        assert_eq!(status.state, GatewayState::Failed);
        assert!(status.listen.is_none());
    }

    fn shadowsocks_config(server: SocketAddr, _password: &str) -> (GatewayConfig, String) {
        let base = GatewayOutboundConfig {
            id: String::new(),
            label: "test shadowsocks".to_owned(),
            kind: GatewayOutboundKind::Shadowsocks,
            endpoint: endpoint(server),
            method: Some(METHOD.to_owned()),
            secret_reference: Some("test/shadowsocks".to_owned()),
            enabled: true,
            subscription_id: None,
        };
        let id = base.derived_id().unwrap().to_string();
        let outbound = GatewayOutboundConfig {
            id: id.clone(),
            ..base
        };
        (
            GatewayConfig {
                enabled: true,
                listen_port: 0,
                default_outbound: Some(id.clone()),
                outbounds: vec![outbound],
                ..GatewayConfig::default()
            },
            id,
        )
    }

    fn add_shadowsocks_node(config: &mut GatewayConfig, label: &str, server: SocketAddr) -> String {
        let base = GatewayOutboundConfig {
            id: String::new(),
            label: label.to_owned(),
            kind: GatewayOutboundKind::Shadowsocks,
            endpoint: endpoint(server),
            method: Some(METHOD.to_owned()),
            secret_reference: Some("test/shadowsocks".to_owned()),
            enabled: true,
            subscription_id: None,
        };
        let id = base.derived_id().unwrap().to_string();
        config.outbounds.push(GatewayOutboundConfig {
            id: id.clone(),
            ..base
        });
        id
    }

    async fn http_connect_tunnel(proxy: SocketAddr, target: SocketAddr) -> TcpStream {
        let mut stream = TcpStream::connect(proxy).await.unwrap();
        stream
            .write_all(format!("CONNECT {target} HTTP/1.1\r\nHost: {target}\r\n\r\n").as_bytes())
            .await
            .unwrap();
        let mut buffer = Vec::new();
        let mut byte = [0u8; 1];
        while buffer.len() < 4096 {
            stream.read_exact(&mut byte).await.unwrap();
            buffer.push(byte[0]);
            if buffer.ends_with(b"\r\n\r\n") {
                break;
            }
        }
        assert!(
            String::from_utf8_lossy(&buffer).starts_with("HTTP/1.1 200"),
            "unexpected CONNECT response: {}",
            String::from_utf8_lossy(&buffer)
        );
        stream
    }

    async fn exchange_tunnel(stream: &mut TcpStream, payload: &[u8]) {
        stream.write_all(payload).await.unwrap();
        let mut echo = vec![0u8; payload.len()];
        stream.read_exact(&mut echo).await.unwrap();
        assert_eq!(&echo, payload);
    }

    async fn spawn_echo_at(ip: &str) -> SocketAddr {
        let listener = TcpListener::bind((ip, 0)).await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buffer = [0u8; 4096];
                    loop {
                        let Ok(read) = stream.read(&mut buffer).await else {
                            return;
                        };
                        if read == 0 {
                            return;
                        }
                        if stream.write_all(&buffer[..read]).await.is_err() {
                            return;
                        }
                    }
                });
            }
        });
        address
    }

    async fn socks5_connect_code(proxy: SocketAddr, host: &str, port: u16) -> u8 {
        let mut client = TcpStream::connect(proxy).await.unwrap();
        client.write_all(&[5, 1, 0]).await.unwrap();
        let mut greeting = [0u8; 2];
        client.read_exact(&mut greeting).await.unwrap();
        assert_eq!(greeting, [5, 0]);
        let mut request = vec![5, 1, 0, 1];
        let address: std::net::Ipv4Addr = host.parse().unwrap();
        request.extend_from_slice(&address.octets());
        request.extend_from_slice(&port.to_be_bytes());
        client.write_all(&request).await.unwrap();
        let mut reply = [0u8; 10];
        client.read_exact(&mut reply).await.unwrap();
        reply[1]
    }

    async fn wait_for_connection(
        runtime: &Arc<GatewayRuntime>,
        mut predicate: impl FnMut(&crate::connections::ConnectionView) -> bool,
    ) -> crate::connections::ConnectionView {
        for _ in 0..80 {
            if let Some(connection) = runtime
                .connections()
                .connections
                .into_iter()
                .find(|connection| predicate(connection))
            {
                return connection;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
        }
        panic!("expected connection was not recorded");
    }

    #[tokio::test]
    async fn shadowsocks_gateway_carries_real_traffic_end_to_end() {
        let echo = spawn_tcp_echo().await;
        let (server, cancel) = spawn_shadowsocks_tcp_server(METHOD, PASSWORD).await;
        let (config, _) = shadowsocks_config(server, PASSWORD);
        config.validate().unwrap();
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::new("test/shadowsocks", PASSWORD)),
            options_for(echo),
        );
        let status = runtime.apply(config).await.unwrap();
        assert_eq!(status.state, GatewayState::Running);
        let listen = status.listen.unwrap();
        assert_eq!(socks5_round_trip(listen, echo).await, b"ping");
        let stopped = runtime.stop().await.unwrap();
        assert_eq!(stopped.state, GatewayState::Disabled);
        cancel.cancel();
    }

    #[tokio::test]
    async fn wrong_shadowsocks_password_starts_the_ingress_and_records_a_real_failure() {
        let echo = spawn_tcp_echo().await;
        let (server, cancel) = spawn_shadowsocks_tcp_server(METHOD, PASSWORD).await;
        let (config, _) = shadowsocks_config(server, PASSWORD);
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::new("test/shadowsocks", "wrong-password")),
            GatewayOptions {
                probe_timeout: Duration::from_secs(1),
                ..options_for(echo)
            },
        );
        // A wrong node password is not a reason to hide the listener: the
        // failure must be visible per connection and must not fall back.
        let status = runtime.apply(config).await.unwrap();
        assert_eq!(status.state, GatewayState::Running);
        let listen = status.listen.unwrap();
        assert!(!socks5_attempt(listen, echo).await);

        let mut snapshot = runtime.connections();
        for _ in 0..40 {
            if snapshot
                .connections
                .iter()
                .any(|connection| connection.status == crate::connections::ConnectionStatus::Failed)
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(25)).await;
            snapshot = runtime.connections();
        }
        let failed = snapshot
            .connections
            .iter()
            .find(|connection| connection.status == crate::connections::ConnectionStatus::Failed)
            .expect("the failed connection must be recorded");
        assert!(failed.failure.is_some());
        assert_eq!(snapshot.stats.failed_connections, 1);
        assert_eq!(runtime.status().await.state, GatewayState::Running);
        assert!(runtime.status().await.listen.is_some());
        runtime.stop().await.unwrap();
        cancel.cancel();
    }

    async fn socks5_attempt(proxy: SocketAddr, target: SocketAddr) -> bool {
        let Ok(mut client) = TcpStream::connect(proxy).await else {
            return false;
        };
        if client.write_all(&[5, 1, 0]).await.is_err() {
            return false;
        }
        let mut greeting = [0u8; 2];
        if client.read_exact(&mut greeting).await.is_err() || greeting != [5, 0] {
            return false;
        }
        let mut request = vec![5, 1, 0, 1];
        request.extend_from_slice(&[127, 0, 0, 1]);
        request.extend_from_slice(&target.port().to_be_bytes());
        if client.write_all(&request).await.is_err() {
            return false;
        }
        let mut reply = [0u8; 10];
        if client.read_exact(&mut reply).await.is_err() || reply[1] != 0 {
            return false;
        }
        if client.write_all(b"ping").await.is_err() {
            return false;
        }
        let mut echo = [0u8; 4];
        client.read_exact(&mut echo).await.is_ok() && echo == *b"ping"
    }

    #[tokio::test]
    async fn switching_the_default_exit_keeps_the_old_tunnel_on_its_node() {
        let echo = spawn_tcp_echo().await;
        let (server_a, cancel_a) = spawn_shadowsocks_tcp_server(METHOD, PASSWORD).await;
        let (server_b, cancel_b) = spawn_shadowsocks_tcp_server(METHOD, PASSWORD).await;
        let (mut config, id_a) = shadowsocks_config(server_a, PASSWORD);
        let id_b = add_shadowsocks_node(&mut config, "node B", server_b);
        config.default_outbound = Some(id_a.clone());
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::new("test/shadowsocks", PASSWORD)),
            options_for(echo),
        );
        let status = runtime.apply(config.clone()).await.unwrap();
        let listen = status.listen.unwrap();
        let mut old_tunnel = http_connect_tunnel(listen, echo).await;
        exchange_tunnel(&mut old_tunnel, b"before-switch").await;
        let old = wait_for_connection(&runtime, |connection| {
            connection.status == crate::connections::ConnectionStatus::Active
                && connection.outbound_label.as_deref() == Some("test shadowsocks")
        })
        .await;

        config.default_outbound = Some(id_b.clone());
        let status = runtime.apply(config.clone()).await.unwrap();
        assert_eq!(status.state, GatewayState::Running);
        // The listener and the old tunnel survived the rule/exit update.
        assert_eq!(status.listen, Some(listen));
        exchange_tunnel(&mut old_tunnel, b"after-switch").await;

        assert_eq!(socks5_round_trip(listen, echo).await, b"ping");
        let new_connection = wait_for_connection(&runtime, |connection| {
            connection.status == crate::connections::ConnectionStatus::Active
                && (connection.outbound_label.as_deref() == Some("node B"))
        })
        .await;
        assert_eq!(
            new_connection.rule_id.as_deref(),
            Some(crate::policy::DEFAULT_RULE_ID)
        );
        let old_after = runtime
            .connections()
            .connections
            .into_iter()
            .find(|connection| connection.id == old.id)
            .unwrap();
        assert_eq!(
            old_after.outbound_label.as_deref(),
            Some("test shadowsocks")
        );
        assert_eq!(
            old_after.status,
            crate::connections::ConnectionStatus::Active
        );

        assert!(runtime.disconnect_connection(old.id));
        let mut byte = [0u8; 1];
        let read = tokio::time::timeout(Duration::from_secs(2), old_tunnel.read(&mut byte)).await;
        assert!(matches!(read, Ok(Ok(0)) | Ok(Err(_)) | Err(_)));
        let closed = wait_for_connection(&runtime, |connection| {
            connection.id == old.id
                && connection.status == crate::connections::ConnectionStatus::Closed
        })
        .await;
        assert!(!closed.disconnectable);
        runtime.stop().await.unwrap();
        cancel_a.cancel();
        cancel_b.cancel();
    }

    #[tokio::test]
    async fn rules_select_direct_proxy_and_reject_and_share_the_connection_data() {
        let local_echo = spawn_tcp_echo().await;
        let proxy_echo = spawn_echo_at("::1").await;
        let (server, cancel) = spawn_shadowsocks_tcp_server(METHOD, PASSWORD).await;
        let (mut config, _) = shadowsocks_config(server, PASSWORD);
        config.rules = vec![
            GatewayRuleConfig {
                id: "r-direct".to_owned(),
                kind: crate::policy::GatewayRuleKind::IpCidr,
                value: "127.0.0.1/32".to_owned(),
                target: RuleTarget::Direct,
            },
            GatewayRuleConfig {
                id: "r-reject".to_owned(),
                kind: crate::policy::GatewayRuleKind::IpCidr,
                value: "203.0.113.0/24".to_owned(),
                target: RuleTarget::Reject,
            },
        ];
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::new("test/shadowsocks", PASSWORD)),
            options_for(local_echo),
        );
        let status = runtime.apply(config.clone()).await.unwrap();
        let listen = status.listen.unwrap();

        assert_eq!(socks5_round_trip(listen, local_echo).await, b"ping");
        let direct = wait_for_connection(&runtime, |connection| {
            connection.rule_id.as_deref() == Some("r-direct")
        })
        .await;
        assert_eq!(direct.outbound_label.as_deref(), Some("DIRECT"));
        assert!(direct.upload_bytes > 0);
        assert!(direct.download_bytes > 0);

        assert_eq!(socks5_connect_code(listen, "203.0.113.9", 443).await, 0x02);
        let rejected = wait_for_connection(&runtime, |connection| {
            connection.rule_id.as_deref() == Some("r-reject")
        })
        .await;
        assert_eq!(
            rejected.status,
            crate::connections::ConnectionStatus::Rejected
        );
        assert_eq!(
            rejected.failure.as_ref().map(|failure| failure.category),
            Some(crate::connections::FailureCategory::RuleRejected)
        );

        // ::1 is not matched by either rule and follows the default exit.
        let mut tunnel = http_connect_tunnel(listen, proxy_echo).await;
        exchange_tunnel(&mut tunnel, b"via-proxy").await;
        drop(tunnel);
        let default = wait_for_connection(&runtime, |connection| {
            connection.rule_id.as_deref() == Some(crate::policy::DEFAULT_RULE_ID)
                && connection.target_host == "::1"
        })
        .await;
        assert_eq!(default.outbound_label.as_deref(), Some("test shadowsocks"));

        let view = runtime.view(&config).await;
        assert_eq!(
            view.rules
                .iter()
                .find(|rule| rule.id == "r-direct")
                .unwrap()
                .hits,
            1
        );
        assert_eq!(
            view.rules
                .iter()
                .find(|rule| rule.id == "r-reject")
                .unwrap()
                .hits,
            1
        );
        assert_eq!(view.default_rule.hits, 1);
        assert_eq!(
            view.default_rule.target_label,
            "默认出口（test shadowsocks）"
        );
        runtime.stop().await.unwrap();
        cancel.cancel();
    }

    #[tokio::test]
    async fn a_default_outbound_pointing_at_the_gateway_port_is_rejected_before_binding() {
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::default()),
            GatewayOptions::default(),
        );
        let reserved = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = reserved.local_addr().unwrap().port();
        drop(reserved);
        let base = GatewayOutboundConfig {
            id: String::new(),
            label: "self loop".to_owned(),
            kind: GatewayOutboundKind::HttpConnect,
            endpoint: ProxyEndpoint {
                host: "127.0.0.1".to_owned(),
                port,
            },
            method: None,
            secret_reference: None,
            enabled: true,
            subscription_id: None,
        };
        let id = base.derived_id().unwrap().to_string();
        let error = runtime
            .apply(GatewayConfig {
                enabled: true,
                listen_port: port,
                default_outbound: Some(id.clone()),
                outbounds: vec![GatewayOutboundConfig { id, ..base }],
                ..GatewayConfig::default()
            })
            .await
            .expect_err("a self-referential default must be rejected");
        assert_eq!(error.code, ErrorCode::InvalidConfiguration);
        assert!(error
            .context
            .as_deref()
            .unwrap_or_default()
            .contains("proxy loop"));
        let status = runtime.status().await;
        assert_eq!(status.state, GatewayState::Disabled);
        assert!(status.listen.is_none());
    }

    #[tokio::test]
    async fn a_rejected_loop_configuration_does_not_disturb_a_running_gateway() {
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::default()),
            GatewayOptions::default(),
        );
        let running = runtime
            .apply(GatewayConfig {
                enabled: true,
                listen_port: 0,
                default_outbound: None,
                outbounds: Vec::new(),
                ..GatewayConfig::default()
            })
            .await
            .unwrap();
        assert_eq!(running.state, GatewayState::Running);
        let listen = running.listen.unwrap();

        let reserved = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = reserved.local_addr().unwrap().port();
        drop(reserved);
        let base = GatewayOutboundConfig {
            id: String::new(),
            label: "self loop".to_owned(),
            kind: GatewayOutboundKind::Socks5,
            endpoint: ProxyEndpoint {
                host: "localhost".to_owned(),
                port,
            },
            method: None,
            secret_reference: None,
            enabled: true,
            subscription_id: None,
        };
        let id = base.derived_id().unwrap().to_string();
        runtime
            .apply(GatewayConfig {
                enabled: true,
                listen_port: port,
                default_outbound: Some(id.clone()),
                outbounds: vec![GatewayOutboundConfig { id, ..base }],
                ..GatewayConfig::default()
            })
            .await
            .expect_err("a self-referential default must be rejected");
        let status = runtime.status().await;
        assert_eq!(status.state, GatewayState::Running);
        assert_eq!(status.listen, Some(listen));
        runtime.stop().await.unwrap();
    }

    #[tokio::test]
    async fn disabled_configuration_does_not_bind_or_start_an_outbound() {
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::default()),
            GatewayOptions::default(),
        );
        let status = runtime
            .apply(GatewayConfig {
                enabled: false,
                listen_port: 0,
                default_outbound: None,
                outbounds: Vec::new(),
                ..GatewayConfig::default()
            })
            .await
            .unwrap();
        assert_eq!(status.state, GatewayState::Disabled);
        assert!(status.listen.is_none());
    }

    async fn spawn_http_target() -> SocketAddr {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tokio::spawn(async move {
            loop {
                let Ok((mut stream, _)) = listener.accept().await else {
                    return;
                };
                tokio::spawn(async move {
                    let mut buffer = [0u8; 4096];
                    let _ = stream.read(&mut buffer).await;
                    let _ = stream
                        .write_all(
                            b"HTTP/1.1 200 OK\r\ncontent-length: 7\r\nconnection: close\r\n\r\nmeshvia",
                        )
                        .await;
                });
            }
        });
        address
    }

    /// Live dogfood, not part of the deterministic gate: exercises HTTPS
    /// through the native Shadowsocks adapter against a controlled server.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires outbound internet to example.com"]
    async fn shadowsocks_runtime_carries_curl_https() {
        let (server, cancel) = spawn_shadowsocks_tcp_server(METHOD, PASSWORD).await;
        let (config, _) = shadowsocks_config(server, PASSWORD);
        let options = GatewayOptions {
            probe_target: ProxyTarget::new("example.com", 80).unwrap(),
            ..GatewayOptions::default()
        };
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::new("test/shadowsocks", PASSWORD)),
            options,
        );
        let status = runtime.apply(config).await.unwrap();
        assert_eq!(status.state, GatewayState::Running);
        let listen = status.listen.unwrap();
        let output = std::process::Command::new("curl")
            .args([
                "-sS",
                "--max-time",
                "15",
                "--noproxy",
                "",
                "-x",
                &format!("http://{listen}"),
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "https://example.com",
            ])
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .output()
            .expect("curl is available in the gate environment");
        assert!(
            output.status.success(),
            "curl through native Shadowsocks failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "200");
        runtime.stop().await.unwrap();
        cancel.cancel();
    }

    /// Live dogfood: a real developer tool (git) over HTTPS CONNECT through
    /// the MeshVia ingress. This does not modify any global git or proxy
    /// configuration; the proxy is passed with `-c` for this command only.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires outbound internet to github.com"]
    async fn git_ls_remote_through_the_gateway() {
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::default()),
            GatewayOptions::default(),
        );
        let status = runtime
            .apply(GatewayConfig {
                enabled: true,
                listen_port: 0,
                default_outbound: None,
                outbounds: Vec::new(),
                ..GatewayConfig::default()
            })
            .await
            .unwrap();
        let listen = status.listen.unwrap();
        let proxy = format!("http://{listen}");
        let output = std::process::Command::new("git")
            .args([
                "-c",
                &format!("http.proxy={proxy}"),
                "-c",
                &format!("https.proxy={proxy}"),
                "ls-remote",
                "https://github.com/rust-lang/rust",
                "HEAD",
            ])
            .env("GIT_TERMINAL_PROMPT", "0")
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .output()
            .expect("git is available in the gate environment");
        assert!(
            output.status.success(),
            "git through the gateway failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("HEAD"), "unexpected git output: {stdout}");
        runtime.stop().await.unwrap();
    }

    /// Live dogfood, not part of the deterministic gate: requires the user's
    /// efanapp listener and outbound internet. Run explicitly with
    /// `cargo test -p meshvia-gateway efanapp_runtime -- --ignored`.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires efanapp on 127.0.0.1:7898 and outbound internet"]
    async fn efanapp_runtime_carries_curl_https() {
        let base = GatewayOutboundConfig {
            id: String::new(),
            label: "efanapp 7898".to_owned(),
            kind: GatewayOutboundKind::HttpConnect,
            endpoint: ProxyEndpoint {
                host: "127.0.0.1".to_owned(),
                port: 7898,
            },
            method: None,
            secret_reference: None,
            enabled: true,
            subscription_id: None,
        };
        let id = base.derived_id().unwrap().to_string();
        let config = GatewayConfig {
            enabled: true,
            listen_port: 0,
            default_outbound: Some(id.clone()),
            outbounds: vec![GatewayOutboundConfig { id, ..base }],
            ..GatewayConfig::default()
        };
        let options = GatewayOptions {
            probe_target: ProxyTarget::new("example.com", 443).unwrap(),
            ..GatewayOptions::default()
        };
        let runtime = GatewayRuntime::new(Arc::new(StaticSecrets::default()), options);
        let status = runtime.apply(config).await.unwrap();
        assert_eq!(status.state, GatewayState::Running);
        let listen = status.listen.unwrap();
        let output = std::process::Command::new("curl")
            .args([
                "-sS",
                "--max-time",
                "15",
                "--noproxy",
                "",
                "-x",
                &format!("http://{listen}"),
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                "https://example.com",
            ])
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .output()
            .expect("curl is available in the gate environment");
        assert!(
            output.status.success(),
            "curl through efanapp failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "200");
        runtime.stop().await.unwrap();
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn curl_reaches_http_target_through_native_shadowsocks() {
        let target = spawn_http_target().await;
        let (server, cancel) = spawn_shadowsocks_tcp_server(METHOD, PASSWORD).await;
        let (config, _) = shadowsocks_config(server, PASSWORD);
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::new("test/shadowsocks", PASSWORD)),
            options_for(target),
        );
        let status = runtime.apply(config).await.unwrap();
        assert_eq!(status.state, GatewayState::Running);
        let listen = status.listen.unwrap();
        let output = std::process::Command::new("curl")
            .args([
                "-sS",
                "--max-time",
                "5",
                "--noproxy",
                "",
                "-x",
                &format!("http://{listen}"),
                &format!("http://{target}/"),
            ])
            .env_remove("ALL_PROXY")
            .env_remove("all_proxy")
            .env_remove("NO_PROXY")
            .env_remove("no_proxy")
            .output()
            .expect("curl is available in the gate environment");
        assert!(
            output.status.success(),
            "curl through native Shadowsocks failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "meshvia");
        runtime.stop().await.unwrap();
        cancel.cancel();
    }
}
