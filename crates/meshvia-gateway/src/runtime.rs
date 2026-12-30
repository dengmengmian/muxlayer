//! Gateway runtime: the single owner of the loopback mixed ingress.
//!
//! The runtime is deliberately independent of Tauri and of the desktop
//! configuration file. The desktop persists user intent and calls `apply`;
//! this module owns the applied generation, the listener, the Outbound
//! Registry instance and the visible lifecycle. It never installs system
//! routes or changes DNS or the system proxy. Default-route fallback requires
//! an explicit policy and confirmed failures of all eligible candidates.
pub mod recovery;
use recovery::{Recovery, RecoveryOptions};

use std::collections::{BTreeMap, BTreeSet};
use std::net::{IpAddr, SocketAddr};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::{Duration, Instant};

use async_trait::async_trait;
use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};
use tokio::sync::{watch, Mutex};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::connections::{ConnectionTracker, IngressTag, OutboundRef, ProcessLookup, RuleRef};
use crate::dns_ingress::{
    DnsDecisionView, DnsIngressContext, DnsIngressState, DnsIngressStatsView, GatewayDnsConfig,
};
use crate::inbound::{
    AnyTlsOutbound, DirectOutbound, HostResolver, InboundCounters, InboundLimits, InboundOutbound,
    InboundServer, InboundStatus, IngressRouter, NativeProxyOutbound, RateController,
    RouteDecision, RouteFailure, RouteFailureKind, RouterSlot, SystemHostResolver, TrojanOutbound,
};
use crate::outbound::{
    OutboundAuthorization, OutboundCapabilities, OutboundHealth, OutboundId, OutboundKind,
    OutboundLifecycle, OutboundRegistration, OutboundRegistry, OutboundState, ProviderId,
};
use crate::policy::{
    validate_target_with_groups, CompiledOutbound, CompiledPolicy, CompiledTarget,
    GatewayGroupConfig, GatewayGroupKind, GatewayMode, GatewayRuleConfig, GatewayRuleSetConfig,
    PolicyDecision, RuleTarget, DEFAULT_RULE_ID,
};
use crate::process_lookup::default_process_lookup;
use crate::proxy::{
    self, NativeProxyConfig, ProxyCredentials, ProxyHandshake, ProxyProbe, ProxyProtocol,
    ProxyTarget,
};
use crate::shadowsocks::{ShadowsocksClient, ShadowsocksOutbound};
use crate::snapshot::ProxyEndpoint;
use crate::transparent::{TransparentDecision, TransparentIdentity, TransparentSelection};

pub const DEFAULT_PROBE_TARGET: &str = "example.com:80";

/// The platform secure store is the only source of Shadowsocks passwords.
/// Errors are surfaced; there is no in-memory or file fallback hidden here.
#[async_trait]
pub trait SecretResolver: Send + Sync {
    fn may_prompt(&self) -> bool {
        false
    }
    async fn resolve(&self, reference: &str) -> Result<Zeroizing<String>, MeshError>;
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum GatewayOutboundKind {
    HttpConnect,
    HttpsProxy,
    Socks5,
    Shadowsocks,
    Trojan,
    AnyTls,
}

impl GatewayOutboundKind {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HttpConnect => "http_connect",
            Self::HttpsProxy => "https_proxy",
            Self::Socks5 => "socks5",
            Self::Shadowsocks => "shadowsocks",
            Self::Trojan => "trojan",
            Self::AnyTls => "anytls",
        }
    }

    pub const fn uses_tls(self) -> bool {
        matches!(self, Self::HttpsProxy | Self::Trojan | Self::AnyTls)
    }

    fn outbound_kind(self) -> OutboundKind {
        match self {
            Self::HttpConnect => OutboundKind::HttpProxy,
            Self::HttpsProxy => OutboundKind::HttpsProxy,
            Self::Socks5 => OutboundKind::Socks5Proxy,
            Self::Shadowsocks => OutboundKind::Shadowsocks,
            Self::Trojan => OutboundKind::Trojan,
            Self::AnyTls => OutboundKind::AnyTls,
        }
    }

    fn provider_id(self) -> &'static str {
        match self {
            Self::HttpConnect | Self::HttpsProxy | Self::Socks5 | Self::Trojan | Self::AnyTls => {
                "native"
            }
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
            Self::HttpsProxy => OutboundCapabilities {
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
            Self::Trojan | Self::AnyTls => OutboundCapabilities {
                tcp: true,
                // Trojan/AnyTLS UDP framing is not implemented in M1.
                udp: false,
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
    /// Optional TLS SNI override for HTTPS proxy / Trojan / AnyTLS nodes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub server_name: Option<String>,
    /// Per-node opt-out of upstream certificate verification, mirrored from an
    /// imported `skip-cert-verify: true`. Off by default.
    #[serde(default)]
    pub tls_insecure: bool,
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
            GatewayOutboundKind::HttpsProxy
            | GatewayOutboundKind::Trojan
            | GatewayOutboundKind::AnyTls => format!(
                "{}:{}:{}",
                self.kind.as_str(),
                self.endpoint.label(),
                self.server_name.as_deref().unwrap_or("")
            ),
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

/// Policy applied by a dedicated application-scoped ingress listener.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum AppIngressPolicy {
    /// Inherit the global policy (smart routing: rule / global / direct mode).
    Inherit,
    /// Always connect directly.
    Direct,
    /// Reject every connection from this application.
    Reject,
    /// Fixed exit: a node or a policy group.
    Target { target: RuleTarget },
    /// Apply bypass rules first. When the pinned exit is unavailable, only
    /// allow named global direct rules, never the catch-all exit.
    Pinned {
        target: RuleTarget,
        bypass: Vec<GatewayRuleConfig>,
        direct_rule_ids: Vec<String>,
    },
    /// Application-specific rules evaluated first; unmatched connections use
    /// `fallback` when present, otherwise the global policy.
    Custom {
        #[serde(default)]
        rules: Vec<GatewayRuleConfig>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        fallback: Option<RuleTarget>,
    },
}

/// A shared or explicitly bound ingress for one application policy. The stable
/// `id` is the native application policy id; `app_key` is the stable identity
/// key (`bundle:...`, `path:...`, `name:...`, `launch:...`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GatewayAppIngressConfig {
    pub id: String,
    pub app_key: String,
    pub label: String,
    #[serde(default)]
    pub listen_port: Option<u16>,
    pub policy: AppIngressPolicy,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upload_limit_bps: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub download_limit_bps: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_connections: Option<u32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct AppIngressRuntimeView {
    pub id: String,
    pub app_key: String,
    pub label: String,
    pub listen: Option<SocketAddr>,
    pub accepted: u64,
    pub rejected: u64,
    pub active: u64,
    /// Transparent proxy flows accepted by this application policy since the
    /// running generation started.
    #[serde(default)]
    pub transparent_accepted: u64,
    #[serde(default)]
    pub transparent_active: u64,
    pub max_connections: usize,
    pub upload_limit_bps: Option<u64>,
    pub download_limit_bps: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct GatewayConfig {
    #[serde(default)]
    pub enabled: bool,
    /// 0 chooses an available loopback port. Fixed ports are strict unless
    /// the host explicitly allows a temporary port on conflict.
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
    #[serde(default)]
    pub rule_sets: Vec<GatewayRuleSetConfig>,
    #[serde(default)]
    pub groups: Vec<GatewayGroupConfig>,
    #[serde(default)]
    pub app_ingresses: Vec<GatewayAppIngressConfig>,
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
            if matches!(
                outbound.kind,
                GatewayOutboundKind::Trojan | GatewayOutboundKind::AnyTls
            ) && outbound
                .secret_reference
                .as_deref()
                .unwrap_or_default()
                .is_empty()
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "a Trojan/AnyTLS outbound needs a password secret reference",
                ));
            }
            if outbound.kind.uses_tls() {
                if let Some(server_name) = &outbound.server_name {
                    if server_name.trim().is_empty()
                        || server_name.len() > 253
                        || server_name
                            .chars()
                            .any(|c| c.is_whitespace() || c.is_control())
                        || server_name.contains('/')
                    {
                        return Err(MeshError::with_context(
                            ErrorCode::InvalidConfiguration,
                            "TLS server name is invalid",
                        ));
                    }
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
        CompiledPolicy::compile_with_extensions(
            self.mode,
            &self.rules,
            &self.default_target,
            self.default_outbound.as_deref(),
            &compiled_outbounds,
            &self.rule_sets,
            &self.groups,
        )?;
        if self.app_ingresses.len() > 64 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "最多只能配置 64 个应用入口",
            ));
        }
        let group_ids: BTreeSet<String> =
            self.groups.iter().map(|group| group.id.clone()).collect();
        let mut ingress_ids = BTreeSet::new();
        let mut ingress_ports = BTreeSet::new();
        for ingress in &self.app_ingresses {
            if !valid_ingress_id(&ingress.id) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "应用入口 id 格式无效",
                ));
            }
            if !ingress_ids.insert(ingress.id.clone()) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "应用入口 id 重复",
                ));
            }
            if ingress.app_key.trim().is_empty()
                || ingress.app_key.len() > 256
                || ingress.app_key.chars().any(char::is_control)
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "应用身份键无效",
                ));
            }
            if ingress.label.trim().is_empty()
                || ingress.label.chars().count() > 64
                || ingress.label.chars().any(char::is_control)
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "应用入口名称需为 1..=64 个字符",
                ));
            }
            let port = ingress.listen_port.unwrap_or(0);
            if port != 0 && !ingress_ports.insert(port) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("应用入口端口 {} 重复", port),
                ));
            }
            if port != 0 && port == self.listen_port {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("应用入口端口 {} 与主入口端口冲突", port),
                ));
            }
            if ingress
                .upload_limit_bps
                .is_some_and(|value| value == 0 || value > 10_000_000_000)
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "应用上传限速无效",
                ));
            }
            if ingress
                .download_limit_bps
                .is_some_and(|value| value == 0 || value > 10_000_000_000)
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "应用下载限速无效",
                ));
            }
            if ingress
                .max_connections
                .is_some_and(|value| value == 0 || value > 1024)
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "应用并发连接上限需为 1..=1024",
                ));
            }
            match &ingress.policy {
                AppIngressPolicy::Inherit | AppIngressPolicy::Direct | AppIngressPolicy::Reject => {
                }
                AppIngressPolicy::Target { target } => {
                    validate_target_with_groups(target, &ids, &group_ids)?;
                }
                AppIngressPolicy::Pinned { target, bypass, .. } => {
                    validate_target_with_groups(target, &ids, &group_ids)?;
                    CompiledPolicy::compile_with_extensions(
                        GatewayMode::Rule,
                        bypass,
                        target,
                        None,
                        &compiled_outbounds,
                        &self.rule_sets,
                        &self.groups,
                    )?;
                }
                AppIngressPolicy::Custom { rules, fallback } => {
                    if rules.is_empty() && fallback.is_none() {
                        return Err(MeshError::with_context(
                            ErrorCode::InvalidConfiguration,
                            "自定义应用策略至少需要一条规则或回退出口",
                        ));
                    }
                    if let Some(target) = fallback {
                        validate_target_with_groups(target, &ids, &group_ids)?;
                    }
                    let default_target = fallback.clone().unwrap_or(RuleTarget::Direct);
                    CompiledPolicy::compile_with_extensions(
                        GatewayMode::Rule,
                        rules,
                        &default_target,
                        None,
                        &compiled_outbounds,
                        &self.rule_sets,
                        &self.groups,
                    )?;
                }
            }
        }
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
    pub app_ingresses: Vec<AppIngressRuntimeView>,
}

#[derive(Debug, Default, Clone)]
struct GroupRuntimeState {
    sticky: BTreeMap<String, StickySelection>,
    round_robin: BTreeMap<String, usize>,
}

#[derive(Debug, Clone)]
struct StickySelection {
    member: String,
    since: Instant,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ResolvedExit {
    Direct,
    Reject,
    Outbound(String),
}

#[derive(Debug, Clone, Copy)]
struct MemberHealth {
    known: bool,
    available: bool,
    latency_ms: Option<u64>,
}

const MAX_GROUP_DEPTH: usize = 8;

#[derive(Clone)]
struct GatewayRouting {
    recovery: Option<Arc<Recovery>>,
    policy: CompiledPolicy,
    outbounds: BTreeMap<String, Arc<dyn InboundOutbound>>,
    compiled_outbounds: BTreeMap<String, CompiledOutbound>,
    direct: Arc<dyn InboundOutbound>,
    dns_timeout: Duration,
    registry: Arc<StdMutex<OutboundRegistry>>,
    group_state: Arc<StdMutex<GroupRuntimeState>>,
    resolver: Arc<dyn HostResolver>,
    process_lookup: Arc<dyn ProcessLookup>,
}

impl GatewayRouting {
    fn target_udp(&self, target: &CompiledTarget) -> bool {
        if target.is_direct() {
            return true;
        }
        if target.is_reject() {
            return false;
        }
        if let Some(group_id) = target.group_id.as_deref() {
            return self.group_udp_capable(group_id, &mut BTreeSet::new());
        }
        target
            .outbound_id
            .as_ref()
            .and_then(|id| self.outbounds.get(id))
            .is_some_and(|outbound| outbound.udp_supported())
    }

    fn group_udp_capable(&self, group_id: &str, visiting: &mut BTreeSet<String>) -> bool {
        if !visiting.insert(group_id.to_owned()) {
            return false;
        }
        let Some(group) = self.policy.groups.get(group_id) else {
            return false;
        };
        let result = group.members.iter().any(|member| {
            if member == "direct" {
                return true;
            }
            if member == "reject" {
                return false;
            }
            if let Some(outbound) = self.outbounds.get(member) {
                return outbound.udp_supported();
            }
            if self.policy.groups.contains_key(member) {
                return self.group_udp_capable(member, visiting);
            }
            false
        });
        visiting.remove(group_id);
        result
    }

    fn member_health(&self, outbound_id: &str) -> MemberHealth {
        if let Some(recovery) = &self.recovery {
            return recovery.health(outbound_id);
        }
        let Ok(id) = OutboundId::parse(outbound_id) else {
            return MemberHealth {
                known: false,
                available: false,
                latency_ms: None,
            };
        };
        let registry = self
            .registry
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(outbound) = registry.get(&id) else {
            return MemberHealth {
                known: false,
                available: false,
                latency_ms: None,
            };
        };
        let state = outbound.state(now_ms());
        let latency_ms = outbound
            .health
            .as_ref()
            .and_then(|health| health.latency_ms);
        match state {
            OutboundState::Available | OutboundState::Degraded => MemberHealth {
                known: true,
                available: true,
                latency_ms,
            },
            OutboundState::Unavailable | OutboundState::Unsupported => MemberHealth {
                known: true,
                available: false,
                latency_ms,
            },
            _ => MemberHealth {
                known: false,
                available: true,
                latency_ms,
            },
        }
    }

    /// Flatten a member (which may be a nested group) into concrete exits in
    /// declaration order for latency/fallback/balance strategies.
    fn flatten_member(&self, member: &str, out: &mut Vec<ResolvedExit>, depth: usize) {
        if depth > MAX_GROUP_DEPTH {
            return;
        }
        match member {
            "direct" => out.push(ResolvedExit::Direct),
            "reject" => out.push(ResolvedExit::Reject),
            other => {
                if let Some(group) = self.policy.groups.get(other) {
                    if group.kind == GatewayGroupKind::Select {
                        if let Some(selected) = group.selected.as_ref().or(group.members.first()) {
                            self.flatten_member(selected, out, depth + 1);
                        }
                        return;
                    }
                    for nested in &group.members {
                        self.flatten_member(nested, out, depth + 1);
                    }
                } else if self.compiled_outbounds.contains_key(other) {
                    out.push(ResolvedExit::Outbound(other.to_owned()));
                }
            }
        }
    }

    #[allow(clippy::result_large_err)]
    fn resolve_group(
        &self,
        rule: &RuleRef,
        group_id: &str,
        depth: usize,
    ) -> Result<ResolvedExit, RouteFailure> {
        if depth > MAX_GROUP_DEPTH {
            return Err(self.group_failure(rule, group_id, "策略组嵌套层级超过上限"));
        }
        let Some(group) = self.policy.groups.get(group_id) else {
            return Err(self.group_failure(rule, group_id, "策略组不存在"));
        };
        match group.kind {
            GatewayGroupKind::Select => {
                let member = group
                    .selected
                    .clone()
                    .or_else(|| group.members.first().cloned())
                    .ok_or_else(|| self.group_failure(rule, group_id, "策略组没有成员"))?;
                self.resolve_member(rule, &member, depth + 1)
            }
            GatewayGroupKind::Fallback => {
                for member in &group.members {
                    if member == "reject" {
                        continue;
                    }
                    match self.resolve_member(rule, member, depth + 1) {
                        Ok(member_exit) => {
                            match &member_exit {
                                ResolvedExit::Outbound(id) => {
                                    let health = self.member_health(id);
                                    if health.known && !health.available {
                                        continue;
                                    }
                                }
                                ResolvedExit::Direct => {}
                                ResolvedExit::Reject => continue,
                            }
                            return Ok(member_exit);
                        }
                        Err(_) => continue,
                    }
                }
                Err(self.group_failure(rule, group_id, "故障转移策略组没有可用成员"))
            }
            GatewayGroupKind::UrlTest => {
                let mut leaves = Vec::new();
                for member in &group.members {
                    self.flatten_member(member, &mut leaves, depth + 1);
                }
                let mut best: Option<(ResolvedExit, u64)> = None;
                let mut first_usable: Option<ResolvedExit> = None;
                for exit in &leaves {
                    match exit {
                        ResolvedExit::Reject => continue,
                        ResolvedExit::Direct => {
                            if first_usable.is_none() {
                                first_usable = Some(ResolvedExit::Direct);
                            }
                            continue;
                        }
                        ResolvedExit::Outbound(id) => {
                            let health = self.member_health(id);
                            if health.known && !health.available {
                                continue;
                            }
                            if first_usable.is_none() {
                                first_usable = Some(ResolvedExit::Outbound(id.clone()));
                            }
                            if let Some(latency) = health.latency_ms {
                                let better = best
                                    .as_ref()
                                    .map(|(_, best_latency)| latency < *best_latency)
                                    .unwrap_or(true);
                                if better {
                                    best = Some((ResolvedExit::Outbound(id.clone()), latency));
                                }
                            }
                        }
                    }
                }
                let Some((candidate_exit, candidate_latency)) =
                    best.or_else(|| first_usable.map(|exit| (exit, u64::MAX)))
                else {
                    return Err(self.group_failure(rule, group_id, "延迟优选策略组没有可用成员"));
                };
                let candidate_id = match &candidate_exit {
                    ResolvedExit::Direct => "direct".to_owned(),
                    ResolvedExit::Outbound(id) => id.clone(),
                    ResolvedExit::Reject => "reject".to_owned(),
                };
                let mut state = self
                    .group_state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                if let Some(sticky) = state.sticky.get(group_id).cloned() {
                    let sticky_usable = match self.resolve_member(rule, &sticky.member, depth + 1) {
                        Ok(exit) => match &exit {
                            ResolvedExit::Reject => false,
                            ResolvedExit::Direct => true,
                            ResolvedExit::Outbound(id) => {
                                let health = self.member_health(id);
                                !health.known || health.available
                            }
                        },
                        Err(_) => false,
                    };
                    let sticky_latency = match &sticky.member {
                        member if self.compiled_outbounds.contains_key(member) => {
                            self.member_health(member).latency_ms.unwrap_or(u64::MAX)
                        }
                        _ => u64::MAX,
                    };
                    let cooling = sticky.since.elapsed()
                        < Duration::from_secs(u64::from(group.cooldown_seconds));
                    let better_enough = candidate_latency != u64::MAX
                        && sticky_latency != u64::MAX
                        && candidate_latency.saturating_add(u64::from(group.tolerance_ms))
                            < sticky_latency;
                    if sticky_usable && (cooling || !better_enough) {
                        if let Ok(exit) = self.resolve_member(rule, &sticky.member, depth + 1) {
                            return Ok(exit);
                        }
                    }
                }
                let member_for_sticky = if self.recovery.is_some() {
                    candidate_id.clone()
                } else {
                    group
                        .members
                        .iter()
                        .find(|member| {
                            let mut leaves = Vec::new();
                            self.flatten_member(member, &mut leaves, depth + 1);
                            leaves.iter().any(|leaf| match (leaf, &candidate_exit) {
                                (ResolvedExit::Direct, ResolvedExit::Direct) => true,
                                (ResolvedExit::Outbound(a), ResolvedExit::Outbound(b)) => a == b,
                                _ => false,
                            })
                        })
                        .cloned()
                        .unwrap_or(candidate_id)
                };
                state.sticky.insert(
                    group_id.to_owned(),
                    StickySelection {
                        member: member_for_sticky,
                        since: Instant::now(),
                    },
                );
                Ok(candidate_exit)
            }
            GatewayGroupKind::LoadBalance => {
                let mut leaves = Vec::new();
                for member in &group.members {
                    self.flatten_member(member, &mut leaves, depth + 1);
                }
                let usable: Vec<ResolvedExit> = leaves
                    .into_iter()
                    .filter(|exit| match exit {
                        ResolvedExit::Reject => false,
                        ResolvedExit::Direct => true,
                        ResolvedExit::Outbound(id) => {
                            let health = self.member_health(id);
                            !health.known || health.available
                        }
                    })
                    .collect();
                if usable.is_empty() {
                    return Err(self.group_failure(rule, group_id, "负载均衡策略组没有可用成员"));
                }
                let mut state = self
                    .group_state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                let counter = state.round_robin.entry(group_id.to_owned()).or_insert(0);
                let index = *counter % usable.len();
                *counter = counter.wrapping_add(1);
                Ok(usable[index].clone())
            }
        }
    }

    #[allow(clippy::result_large_err)]
    fn resolve_member(
        &self,
        rule: &RuleRef,
        member: &str,
        depth: usize,
    ) -> Result<ResolvedExit, RouteFailure> {
        match member {
            "direct" => Ok(ResolvedExit::Direct),
            "reject" => Ok(ResolvedExit::Reject),
            other => {
                if self.policy.groups.contains_key(other) {
                    self.resolve_group(rule, other, depth)
                } else if self.compiled_outbounds.contains_key(other) {
                    Ok(ResolvedExit::Outbound(other.to_owned()))
                } else {
                    Err(self.group_failure(rule, other, "策略组成员不存在"))
                }
            }
        }
    }

    fn allow_fallback(&self, rule: &RuleRef) -> bool {
        matches!(
            rule.id.as_str(),
            DEFAULT_RULE_ID | crate::policy::MODE_RULE_ID
        ) && self.recovery.as_ref().is_some_and(|r| r.fallback())
    }

    fn group_failure(&self, rule: &RuleRef, label: &str, message: &str) -> RouteFailure {
        RouteFailure {
            kind: RouteFailureKind::OutboundUnavailable,
            rule: Some(rule.clone()),
            outbound: None,
            error: MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("{message}（{label}）"),
            ),
        }
    }

    #[allow(clippy::result_large_err)]
    fn route_to_target(
        &self,
        rule: RuleRef,
        target: &CompiledTarget,
        resolved_ips: Vec<IpAddr>,
    ) -> Result<RouteDecision, RouteFailure> {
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
        let resolved_target = if let Some(group_id) = target.group_id.as_deref() {
            let chosen = match self.resolve_group(&rule, group_id, 0) {
                Err(_) if self.allow_fallback(&rule) => ResolvedExit::Direct,
                other => other?,
            };
            match chosen {
                ResolvedExit::Direct => CompiledTarget::direct(),
                ResolvedExit::Reject => {
                    return Err(RouteFailure {
                        kind: RouteFailureKind::RuleRejected,
                        rule: Some(rule),
                        outbound: None,
                        error: MeshError::with_context(
                            ErrorCode::PermissionDenied,
                            "策略组选择了 REJECT，连接被拒绝",
                        ),
                    });
                }
                ResolvedExit::Outbound(id) => {
                    let compiled =
                        self.compiled_outbounds
                            .get(&id)
                            .ok_or_else(|| RouteFailure {
                                kind: RouteFailureKind::OutboundUnavailable,
                                rule: Some(rule.clone()),
                                outbound: None,
                                error: MeshError::with_context(
                                    ErrorCode::InvalidConfiguration,
                                    "策略组选中的节点当前不可用",
                                ),
                            })?;
                    CompiledTarget {
                        outbound_id: Some(compiled.id.clone()),
                        group_id: None,
                        label: compiled.label.clone(),
                        kind: compiled.kind.clone(),
                        enabled: compiled.enabled,
                    }
                }
            }
        } else {
            target.clone()
        };
        if resolved_target.is_direct() {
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
        let Some(id) = resolved_target.outbound_id.as_deref() else {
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
            label: resolved_target.label.clone(),
            kind: resolved_target.kind.clone(),
        };
        if !resolved_target.enabled {
            return Err(RouteFailure {
                kind: RouteFailureKind::OutboundUnavailable,
                rule: Some(rule),
                outbound: Some(outbound),
                error: MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("节点 {} 已在代理页禁用", resolved_target.label),
                ),
            });
        }
        if let Some(recovery) = &self.recovery {
            recovery.watch(id);
            if !recovery.health(id).available {
                if self.allow_fallback(&rule) {
                    return self.route_to_target(rule, &CompiledTarget::direct(), resolved_ips);
                }
                return Err(self.group_failure(&rule, id, "节点健康检查连续失败"));
            }
        }
        let Some(connector) = self.outbounds.get(id).cloned() else {
            return Err(RouteFailure {
                kind: RouteFailureKind::OutboundUnavailable,
                rule: Some(rule),
                outbound: Some(outbound),
                error: MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("节点 {} 当前不可用", resolved_target.label),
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

    async fn process_identity_for(&self, source: Option<SocketAddr>) -> (Vec<String>, Vec<String>) {
        let Some(source) = source else {
            return (Vec::new(), Vec::new());
        };
        let Some(process) = self.process_lookup.lookup(source).await else {
            return (Vec::new(), Vec::new());
        };
        let mut names = vec![process.name];
        if let Some(label) = process.app_label {
            if !names.contains(&label) {
                names.push(label);
            }
        }
        let paths = process.executable_path.into_iter().collect();
        (names, paths)
    }

    async fn route_for_context(
        &self,
        target: &ProxyTarget,
        source: Option<SocketAddr>,
    ) -> Result<RouteDecision, RouteFailure> {
        let (process_names, process_paths) = if self.policy.uses_process_identity() {
            self.process_identity_for(source).await
        } else {
            (Vec::new(), Vec::new())
        };
        self.route_for_process_names(target, &process_names, &process_paths)
            .await
    }

    /// Route with process identity supplied by a platform ingress (the
    /// transparent proxy knows the originating process identity directly).
    async fn route_for_process_names(
        &self,
        target: &ProxyTarget,
        process_names: &[String],
        process_paths: &[String],
    ) -> Result<RouteDecision, RouteFailure> {
        let (rule_id, rule_label, target, resolved_ips) = self
            .route_with_policy(&self.policy, target, process_names, process_paths)
            .await?;
        let rule = RuleRef {
            id: rule_id,
            label: rule_label,
        };
        self.route_to_target(rule, &target, resolved_ips)
    }

    async fn route_with_policy(
        &self,
        policy: &CompiledPolicy,
        target: &ProxyTarget,
        process_names: &[String],
        process_paths: &[String],
    ) -> Result<(String, String, CompiledTarget, Vec<IpAddr>), RouteFailure> {
        let mut resolved: Vec<IpAddr> = Vec::new();
        let mut attempts = 0;
        loop {
            attempts += 1;
            match policy.decide_with_identity(target, &resolved, process_names, process_paths) {
                PolicyDecision::Matched {
                    rule_id,
                    rule_label,
                    target,
                    resolved_ips,
                } => {
                    return Ok((rule_id, rule_label, target, resolved_ips));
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
                        tokio::time::timeout(self.dns_timeout, self.resolver.resolve(&target.host))
                            .await
                            .map_err(|_| RouteFailure {
                                kind: RouteFailureKind::DnsFailure,
                                rule: None,
                                outbound: None,
                                error: MeshError::with_context(
                                    ErrorCode::DnsResolutionFailed,
                                    format!(
                                        "resolving {} for CIDR matching timed out",
                                        target.host
                                    ),
                                ),
                            })?
                            .map_err(|error| RouteFailure {
                                kind: RouteFailureKind::DnsFailure,
                                rule: None,
                                outbound: None,
                                error,
                            })?;
                }
            }
        }
    }
}

impl GatewayRouting {
    async fn route_for_process_names_for_dns(
        &self,
        target: &ProxyTarget,
        process_names: &[String],
        process_paths: &[String],
    ) -> Result<RouteDecision, RouteFailure> {
        let (rule_id, rule_label, target, resolved_ips) = match self
            .policy
            .decide_with_identity_for_dns(target, &[], process_names, process_paths)
        {
            PolicyDecision::Matched {
                rule_id,
                rule_label,
                target,
                resolved_ips,
            } => (rule_id, rule_label, target, resolved_ips),
            PolicyDecision::NeedDns => {
                return Err(RouteFailure {
                    kind: RouteFailureKind::DnsFailure,
                    rule: None,
                    outbound: None,
                    error: MeshError::with_context(
                        ErrorCode::DnsResolutionFailed,
                        "DNS classification unexpectedly required resolution",
                    ),
                });
            }
        };
        let rule = RuleRef {
            id: rule_id,
            label: rule_label,
        };
        self.route_to_target(rule, &target, resolved_ips)
    }

    async fn route_with_policy_for_dns(
        &self,
        policy: &CompiledPolicy,
        target: &ProxyTarget,
        process_names: &[String],
        process_paths: &[String],
    ) -> Result<(String, String, CompiledTarget, Vec<IpAddr>), RouteFailure> {
        match policy.decide_with_identity_for_dns(target, &[], process_names, process_paths) {
            PolicyDecision::Matched {
                rule_id,
                rule_label,
                target,
                resolved_ips,
            } => Ok((rule_id, rule_label, target, resolved_ips)),
            PolicyDecision::NeedDns => Err(RouteFailure {
                kind: RouteFailureKind::DnsFailure,
                rule: None,
                outbound: None,
                error: MeshError::with_context(
                    ErrorCode::DnsResolutionFailed,
                    "DNS classification unexpectedly required resolution",
                ),
            }),
        }
    }
}

#[async_trait]
impl IngressRouter for GatewayRouting {
    fn recovery(&self) -> Option<Arc<Recovery>> {
        self.recovery.clone()
    }
    fn diagnostic_routes(&self) -> Option<crate::inbound::DiagnosticRoutes> {
        // A preview must not advance the real round-robin or sticky selection.
        let snapshot = || {
            let mut router = self.clone();
            router.group_state = Arc::new(StdMutex::new(
                self.group_state
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .clone(),
            ));
            router
        };
        let rule = RuleRef {
            id: self.policy.default.id.clone(),
            label: self.policy.default.label.clone(),
        };
        let direct = CompiledTarget::direct();
        Some(crate::inbound::DiagnosticRoutes {
            default: snapshot().route_to_target(
                rule,
                match self.policy.mode {
                    GatewayMode::Rule => &self.policy.default.target,
                    GatewayMode::Global => &self.policy.global,
                    GatewayMode::Direct => &direct,
                },
                Vec::new(),
            ),
            rules: Arc::new(snapshot()),
        })
    }

    async fn route(&self, target: &ProxyTarget) -> Result<RouteDecision, RouteFailure> {
        self.route_for_context(target, None).await
    }

    async fn route_for(
        &self,
        target: &ProxyTarget,
        source: SocketAddr,
    ) -> Result<RouteDecision, RouteFailure> {
        self.route_for_context(target, Some(source)).await
    }

    async fn route_with_identity(
        &self,
        target: &ProxyTarget,
        process_names: &[String],
    ) -> Result<RouteDecision, RouteFailure> {
        self.route_for_process_names(target, process_names, &[])
            .await
    }

    async fn route_with_process(
        &self,
        target: &ProxyTarget,
        process_names: &[String],
        process_paths: &[String],
    ) -> Result<RouteDecision, RouteFailure> {
        self.route_for_process_names(target, process_names, process_paths)
            .await
    }

    async fn route_for_dns(
        &self,
        target: &ProxyTarget,
        process_names: &[String],
        process_paths: &[String],
    ) -> Result<RouteDecision, RouteFailure> {
        self.route_for_process_names_for_dns(target, process_names, process_paths)
            .await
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

    fn private_direct_route(
        &self,
        target: &ProxyTarget,
        process_names: &[String],
        process_paths: &[String],
    ) -> Option<RouteDecision> {
        // LAN bypass applies to the default exit only. The caller supplies an
        // private destination. Classification must never trigger a DNS request.
        match self
            .policy
            .decide_with_identity_for_dns(target, &[], process_names, process_paths)
        {
            PolicyDecision::Matched {
                rule_id, target, ..
            } if !target.is_reject()
                && matches!(
                    rule_id.as_str(),
                    DEFAULT_RULE_ID | crate::policy::MODE_RULE_ID
                ) => {}
            _ => return None,
        }

        Some(RouteDecision {
            rule: RuleRef {
                id: "private_direct".to_owned(),
                label: "局域网/本机直连".to_owned(),
            },
            outbound: OutboundRef {
                id: "direct".to_owned(),
                label: "DIRECT".to_owned(),
                kind: "direct".to_owned(),
            },
            connector: self.direct.clone(),
            resolved_ips: Vec::new(),
        })
    }
}

#[allow(clippy::large_enum_variant)]
enum AppRoutingPolicy {
    Inherit,
    Fixed(CompiledTarget),
    Pinned {
        policy: CompiledPolicy,
        direct_rule_ids: Vec<String>,
    },
    Custom {
        policy: CompiledPolicy,
        has_fallback: bool,
    },
}

struct AppGatewayRouting {
    ingress_id: String,
    label: String,
    base: Arc<GatewayRouting>,
    policy: AppRoutingPolicy,
}

struct BuiltAppIngress {
    config: GatewayAppIngressConfig,
    router: Arc<AppGatewayRouting>,
    restart_key: String,
}

fn extra_restart_key(config: &GatewayAppIngressConfig) -> String {
    format!(
        "{}|{:?}|{:?}|{:?}|{:?}",
        config.id,
        config.listen_port,
        config.upload_limit_bps,
        config.download_limit_bps,
        config.max_connections
    )
}

fn compile_fixed_target(
    base: &GatewayRouting,
    target: &RuleTarget,
) -> Result<CompiledTarget, MeshError> {
    match target {
        RuleTarget::Direct => Ok(CompiledTarget::direct()),
        RuleTarget::Reject => Ok(CompiledTarget::reject()),
        RuleTarget::DefaultExit => Ok(base.policy.global.clone()),
        RuleTarget::Outbound { id } => {
            let compiled = base.compiled_outbounds.get(id).ok_or_else(|| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "应用策略引用的节点不存在")
            })?;
            Ok(CompiledTarget {
                outbound_id: Some(compiled.id.clone()),
                group_id: None,
                label: compiled.label.clone(),
                kind: compiled.kind.clone(),
                enabled: compiled.enabled,
            })
        }
        RuleTarget::Group { id } => {
            let group = base.policy.groups.get(id).ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "应用策略引用的策略组不存在",
                )
            })?;
            Ok(CompiledTarget {
                outbound_id: None,
                group_id: Some(group.id.clone()),
                label: group.name.clone(),
                kind: "group".to_owned(),
                enabled: true,
            })
        }
    }
}

fn compile_custom_policy(
    base: &GatewayRouting,
    rules: &[GatewayRuleConfig],
    fallback: Option<&RuleTarget>,
    rule_sets: &[GatewayRuleSetConfig],
    groups: &[GatewayGroupConfig],
) -> Result<CompiledPolicy, MeshError> {
    let outbounds: Vec<CompiledOutbound> = base.compiled_outbounds.values().cloned().collect();
    let default_target = fallback.cloned().unwrap_or(RuleTarget::Direct);
    CompiledPolicy::compile_with_extensions(
        GatewayMode::Rule,
        rules,
        &default_target,
        None,
        &outbounds,
        rule_sets,
        groups,
    )
}

impl AppGatewayRouting {
    fn build(
        config: &GatewayAppIngressConfig,
        base: Arc<GatewayRouting>,
        rule_sets: &[GatewayRuleSetConfig],
        groups: &[GatewayGroupConfig],
    ) -> Result<Arc<Self>, MeshError> {
        let policy = match &config.policy {
            AppIngressPolicy::Inherit => AppRoutingPolicy::Inherit,
            AppIngressPolicy::Direct => AppRoutingPolicy::Fixed(CompiledTarget::direct()),
            AppIngressPolicy::Reject => AppRoutingPolicy::Fixed(CompiledTarget::reject()),
            AppIngressPolicy::Target { target } => {
                AppRoutingPolicy::Fixed(compile_fixed_target(&base, target)?)
            }
            AppIngressPolicy::Pinned {
                target,
                bypass,
                direct_rule_ids,
            } => AppRoutingPolicy::Pinned {
                policy: compile_custom_policy(&base, bypass, Some(target), rule_sets, groups)?,
                direct_rule_ids: direct_rule_ids.clone(),
            },
            AppIngressPolicy::Custom { rules, fallback } => {
                let compiled =
                    compile_custom_policy(&base, rules, fallback.as_ref(), rule_sets, groups)?;
                AppRoutingPolicy::Custom {
                    policy: compiled,
                    has_fallback: fallback.is_some(),
                }
            }
        };
        Ok(Arc::new(Self {
            ingress_id: config.id.clone(),
            label: config.label.clone(),
            base,
            policy,
        }))
    }

    fn policy_rule(rule_id: String, label: String) -> RuleRef {
        RuleRef { id: rule_id, label }
    }
}

impl AppGatewayRouting {
    fn needs_process_identity(&self) -> bool {
        match &self.policy {
            AppRoutingPolicy::Inherit | AppRoutingPolicy::Pinned { .. } => {
                self.base.policy.uses_process_identity()
            }
            AppRoutingPolicy::Fixed(_) => false,
            AppRoutingPolicy::Custom {
                policy,
                has_fallback,
            } => {
                policy.uses_process_identity()
                    || (!*has_fallback && self.base.policy.uses_process_identity())
            }
        }
    }

    async fn route_context(
        &self,
        target: &ProxyTarget,
        source: Option<SocketAddr>,
    ) -> Result<RouteDecision, RouteFailure> {
        let (process_names, process_paths) = if self.needs_process_identity() {
            self.base.process_identity_for(source).await
        } else {
            (Vec::new(), Vec::new())
        };
        self.route_context_with_names(target, &process_names, &process_paths)
            .await
    }

    async fn route_pinned(
        &self,
        policy: &CompiledPolicy,
        direct_rule_ids: &[String],
        destination: &ProxyTarget,
        names: &[String],
        paths: &[String],
    ) -> Result<RouteDecision, RouteFailure> {
        // Bypass rules are literal loopback matches. Never resolve a hostname
        // just to decide whether it may leave the pinned route.
        let (rule_id, rule_label, target, resolved_ips) = self
            .base
            .route_with_policy_for_dns(policy, destination, names, paths)
            .await?;
        if rule_id != DEFAULT_RULE_ID {
            return self.base.route_to_target(
                Self::policy_rule(rule_id, rule_label),
                &target,
                resolved_ips,
            );
        }
        let rule = Self::policy_rule(
            format!("app:{}:fallback", self.ingress_id),
            format!("应用 {} → {}", self.label, target.label),
        );
        let failure = match self.base.route_to_target(rule, &target, resolved_ips) {
            Err(failure)
                if failure.kind == RouteFailureKind::OutboundUnavailable
                    && failure.outbound.is_none()
                    && self.base.recovery.is_some() =>
            {
                failure
            }
            other => return other,
        };
        if let PolicyDecision::Matched {
            rule_id,
            rule_label,
            target,
            resolved_ips,
        } = self
            .base
            .policy
            .decide_with_identity(destination, &[], names, paths)
        {
            if rule_id == DEFAULT_RULE_ID
                && !direct_rule_ids.is_empty()
                && destination.host.parse::<IpAddr>().is_err()
                && crate::dns_ingress::is_private_name(
                    &destination.host.trim_end_matches('.').to_ascii_lowercase(),
                )
            {
                if let Some(route) = self.base.private_direct_route(destination, names, paths) {
                    return Ok(route);
                }
            }
            if target.is_direct() && direct_rule_ids.contains(&rule_id) {
                return self.base.route_to_target(
                    Self::policy_rule(
                        rule_id,
                        format!("{} · 节点不可用，{}", self.label, rule_label),
                    ),
                    &target,
                    resolved_ips,
                );
            }
        }
        Err(failure)
    }

    async fn route_context_with_names(
        &self,
        target: &ProxyTarget,
        process_names: &[String],
        process_paths: &[String],
    ) -> Result<RouteDecision, RouteFailure> {
        match &self.policy {
            AppRoutingPolicy::Inherit => {
                self.base
                    .route_for_process_names(target, process_names, process_paths)
                    .await
            }
            AppRoutingPolicy::Pinned {
                policy,
                direct_rule_ids,
            } => {
                self.route_pinned(
                    policy,
                    direct_rule_ids,
                    target,
                    process_names,
                    process_paths,
                )
                .await
            }
            AppRoutingPolicy::Fixed(fixed) => {
                let rule = Self::policy_rule(
                    format!("app:{}:policy", self.ingress_id),
                    format!("应用 {} → {}", self.label, fixed.label),
                );
                self.base.route_to_target(rule, fixed, Vec::new())
            }
            AppRoutingPolicy::Custom {
                policy,
                has_fallback,
            } => {
                let (rule_id, rule_label, compiled_target, resolved_ips) = self
                    .base
                    .route_with_policy(policy, target, process_names, process_paths)
                    .await?;
                if rule_id == DEFAULT_RULE_ID && !*has_fallback {
                    return self
                        .base
                        .route_for_process_names(target, process_names, process_paths)
                        .await;
                }
                let rule = if rule_id == DEFAULT_RULE_ID {
                    Self::policy_rule(
                        format!("app:{}:fallback", self.ingress_id),
                        format!("应用 {} · 回退策略", self.label),
                    )
                } else {
                    Self::policy_rule(rule_id, format!("{} · {}", self.label, rule_label))
                };
                self.base
                    .route_to_target(rule, &compiled_target, resolved_ips)
            }
        }
    }

    async fn route_context_with_names_for_dns(
        &self,
        target: &ProxyTarget,
        process_names: &[String],
        process_paths: &[String],
    ) -> Result<RouteDecision, RouteFailure> {
        match &self.policy {
            AppRoutingPolicy::Inherit => {
                self.base
                    .route_for_process_names_for_dns(target, process_names, process_paths)
                    .await
            }
            AppRoutingPolicy::Pinned {
                policy,
                direct_rule_ids,
            } => {
                self.route_pinned(
                    policy,
                    direct_rule_ids,
                    target,
                    process_names,
                    process_paths,
                )
                .await
            }
            AppRoutingPolicy::Fixed(fixed) => {
                let rule = Self::policy_rule(
                    format!("app:{}:policy", self.ingress_id),
                    format!("应用 {} → {}", self.label, fixed.label),
                );
                self.base.route_to_target(rule, fixed, Vec::new())
            }
            AppRoutingPolicy::Custom {
                policy,
                has_fallback,
            } => {
                let (rule_id, rule_label, compiled_target, resolved_ips) = self
                    .base
                    .route_with_policy_for_dns(policy, target, process_names, process_paths)
                    .await?;
                if rule_id == DEFAULT_RULE_ID && !*has_fallback {
                    return self
                        .base
                        .route_for_process_names_for_dns(target, process_names, process_paths)
                        .await;
                }
                let rule = if rule_id == DEFAULT_RULE_ID {
                    Self::policy_rule(
                        format!("app:{}:fallback", self.ingress_id),
                        format!("应用 {} · 回退策略", self.label),
                    )
                } else {
                    Self::policy_rule(rule_id, format!("{} · {}", self.label, rule_label))
                };
                self.base
                    .route_to_target(rule, &compiled_target, resolved_ips)
            }
        }
    }
}

#[async_trait]
impl IngressRouter for AppGatewayRouting {
    async fn route(&self, target: &ProxyTarget) -> Result<RouteDecision, RouteFailure> {
        self.route_context(target, None).await
    }

    async fn route_for(
        &self,
        target: &ProxyTarget,
        source: SocketAddr,
    ) -> Result<RouteDecision, RouteFailure> {
        self.route_context(target, Some(source)).await
    }

    async fn route_with_identity(
        &self,
        target: &ProxyTarget,
        process_names: &[String],
    ) -> Result<RouteDecision, RouteFailure> {
        self.route_context_with_names(target, process_names, &[])
            .await
    }

    async fn route_with_process(
        &self,
        target: &ProxyTarget,
        process_names: &[String],
        process_paths: &[String],
    ) -> Result<RouteDecision, RouteFailure> {
        self.route_context_with_names(target, process_names, process_paths)
            .await
    }

    async fn route_for_dns(
        &self,
        target: &ProxyTarget,
        process_names: &[String],
        process_paths: &[String],
    ) -> Result<RouteDecision, RouteFailure> {
        self.route_context_with_names_for_dns(target, process_names, process_paths)
            .await
    }

    fn rejects_all(&self) -> bool {
        matches!(&self.policy, AppRoutingPolicy::Fixed(target) if target.is_reject())
    }

    fn udp_capable(&self) -> bool {
        match &self.policy {
            AppRoutingPolicy::Inherit => self.base.udp_capable(),
            AppRoutingPolicy::Pinned { .. } => true,
            AppRoutingPolicy::Fixed(fixed) => self.base.target_udp(fixed),
            AppRoutingPolicy::Custom {
                policy,
                has_fallback,
            } => {
                if *has_fallback && self.base.target_udp(&policy.default.target) {
                    return true;
                }
                if policy
                    .rules
                    .iter()
                    .any(|rule| self.base.target_udp(&rule.target))
                {
                    return true;
                }
                if !*has_fallback {
                    return self.base.udp_capable();
                }
                false
            }
        }
    }
}

fn build_app_ingresses(
    config: &GatewayConfig,
    routing: &Arc<GatewayRouting>,
) -> Result<Vec<BuiltAppIngress>, MeshError> {
    let mut built = Vec::with_capacity(config.app_ingresses.len());
    for ingress in &config.app_ingresses {
        let router =
            AppGatewayRouting::build(ingress, routing.clone(), &config.rule_sets, &config.groups)?;
        built.push(BuiltAppIngress {
            config: ingress.clone(),
            router,
            restart_key: extra_restart_key(ingress),
        });
    }
    Ok(built)
}

struct ActiveExtra {
    id: String,
    request: GatewayAppIngressConfig,
    restart_key: String,
    listen: SocketAddr,
    router: Arc<RouterSlot>,
    counters: Arc<InboundCounters>,
    cancel: CancellationToken,
    cancel_requested: Arc<AtomicBool>,
    task: Option<JoinHandle<()>>,
    /// Shared traffic shaper for the loopback listener and transparent flows
    /// owned by this application policy.
    rate: Option<Arc<RateController>>,
    /// Active transparent flows charged to this policy's connection limit.
    transparent_active: Arc<AtomicU64>,
    transparent_accepted: Arc<AtomicU64>,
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
    pub allow_port_fallback: bool,
    pub probe_target: ProxyTarget,
    pub probe_timeout: Duration,
    pub stop_timeout: Duration,
}

impl Default for GatewayOptions {
    fn default() -> Self {
        Self {
            allow_port_fallback: false,
            probe_target: ProxyTarget::new("example.com", 80).expect("valid default probe target"),
            probe_timeout: Duration::from_secs(5),
            stop_timeout: Duration::from_secs(5),
        }
    }
}

// Share the current lookup and cache successful connectors. A short client
// timeout must not cancel the lookup or queue another Keychain dialog.
type ConnectorResult = Result<Arc<dyn InboundOutbound>, MeshError>;
struct InteractiveOutbound {
    id: OutboundId,
    config: GatewayOutboundConfig,
    runtime: Weak<GatewayRuntime>,
    result: StdMutex<Option<tokio::sync::watch::Receiver<Option<ConnectorResult>>>>,
}

impl InteractiveOutbound {
    async fn connector(&self) -> ConnectorResult {
        let mut rx = {
            let mut slot = self.result.lock().unwrap_or_else(|e| e.into_inner());
            // The store remembers a denial until the user retries. Do not
            // retain a second, permanent denial after the store is unlocked.
            if slot.as_ref().is_some_and(|rx| {
                matches!(rx.borrow().as_ref(),
                Some(Err(error)) if error.code == ErrorCode::SecretStoreFailed)
            }) {
                *slot = None;
            }
            slot.get_or_insert_with(|| {
                let (tx, rx) = tokio::sync::watch::channel(None);
                let runtime = self.runtime.clone();
                let config = self.config.clone();
                tokio::spawn(async move {
                    if let Some(runtime) = runtime.upgrade() {
                        let endpoint = runtime.resolve_outbound_endpoint(&config).await;
                        tx.send_replace(Some(runtime.build_outbound(&config, &endpoint).await));
                    }
                });
                rx
            })
            .clone()
        };
        loop {
            if let Some(result) = rx.borrow_and_update().clone() {
                return result;
            }
            rx.changed().await.map_err(|_| {
                MeshError::with_context(ErrorCode::SecretStoreFailed, "节点凭据读取任务已停止")
            })?;
        }
    }
}

#[async_trait]
impl InboundOutbound for InteractiveOutbound {
    fn outbound_id(&self) -> &OutboundId {
        &self.id
    }
    fn ready_for_background_probe(&self) -> bool {
        self.result
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|rx| matches!(rx.borrow().as_ref(), Some(Ok(_))))
    }
    async fn connect(
        &self,
        target: &ProxyTarget,
    ) -> Result<crate::inbound::ProxyStream, MeshError> {
        self.connector().await?.connect(target).await
    }
    fn udp_supported(&self) -> bool {
        matches!(
            self.config.kind,
            GatewayOutboundKind::Shadowsocks | GatewayOutboundKind::Socks5
        )
    }
    async fn udp_associate(&self) -> Result<Arc<dyn crate::inbound::OutboundUdp>, MeshError> {
        self.connector().await?.udp_associate().await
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

type BundleResolver = Arc<dyn Fn(&str) -> Option<String> + Send + Sync>;

pub(crate) struct MixedRoute {
    pub router: Arc<RouterSlot>,
    pub tag: IngressTag,
    pub rate: Option<Arc<RateController>>,
    pub counters: Arc<InboundCounters>,
    pub limit: Option<u32>,
}

impl Inner {
    pub(crate) async fn mixed_route(&self, peer: SocketAddr) -> Option<MixedRoute> {
        let listener = self
            .active
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .filter(|a| a.extras.iter().any(|e| e.request.listen_port.is_none()))
            .map(|a| a.listen)?;
        let process = self
            .process_lookup
            .lookup_connection(peer, listener)
            .await?;
        let mut keys = Vec::new();
        if let Some(path) = process.executable_path {
            if path.contains(".app/") {
                let resolve = self.bundle_resolver.clone();
                let exe = path.clone();
                if let Some(id) = tokio::task::spawn_blocking(move || resolve(&exe))
                    .await
                    .ok()?
                {
                    keys.push(format!("bundle:{id}"));
                }
            }
            keys.push(format!("path:{path}"));
        }
        keys.push(format!("name:{}", process.name));
        let active = self.active.lock().unwrap_or_else(|e| e.into_inner());
        let extras = &active.as_ref()?.extras;
        let extra = keys.iter().find_map(|key| {
            extras
                .iter()
                .find(|e| e.request.listen_port.is_none() && e.request.app_key == *key)
        })?;
        Some(MixedRoute {
            router: extra.router.clone(),
            tag: IngressTag {
                ingress: "mixed".to_owned(),
                ..IngressTag::app(&extra.id, &extra.request.app_key, &extra.request.label)
            },
            rate: extra.rate.clone(),
            counters: extra.counters.clone(),
            limit: extra.request.max_connections,
        })
    }
}

pub(crate) struct Inner {
    bundle_resolver: BundleResolver,
    /// Serializes apply/stop and the monitor's failure transition.
    op: Mutex<()>,
    /// Both mutexes are only held across pure state reads/writes. Keeping them
    /// synchronous lets Drop cancel a listener that would otherwise outlive
    /// the desktop service in tests or on shutdown.
    active: StdMutex<Option<ActiveGateway>>,
    registry: Arc<StdMutex<OutboundRegistry>>,
    status: StdMutex<GatewayStatus>,
    next_generation: AtomicU64,
    tracker: Arc<ConnectionTracker>,
    process_lookup: Arc<dyn ProcessLookup>,
    group_state: Arc<StdMutex<GroupRuntimeState>>,
    resolver: StdMutex<Arc<dyn HostResolver>>,
    dns_state: Arc<DnsIngressState>,
    transparent_active_global: Arc<AtomicU64>,
}

struct ActiveGateway {
    requested_port: u16,
    generation: u64,
    cancel: CancellationToken,
    cancel_requested: bool,
    exit: Arc<ServerExit>,
    task: JoinHandle<()>,
    listen: SocketAddr,
    counters: Arc<InboundCounters>,
    router: Arc<RouterSlot>,
    extras: Vec<ActiveExtra>,
    extra_failure_tx: watch::Sender<Option<MeshError>>,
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
        Self::new_with_identity(
            secrets,
            options,
            default_process_lookup(),
            Arc::new(|_| None),
        )
    }

    pub fn new_with_identity(
        secrets: Arc<dyn SecretResolver>,
        options: GatewayOptions,
        process_lookup: Arc<dyn ProcessLookup>,
        bundle_resolver: BundleResolver,
    ) -> Arc<Self> {
        Arc::new(Self {
            secrets,
            options,
            https_debug: Arc::new(crate::https_intercept::HttpsDebugRuntime::default()),
            inner: Arc::new(Inner {
                bundle_resolver,
                op: Mutex::new(()),
                active: StdMutex::new(None),
                registry: Arc::new(StdMutex::new(OutboundRegistry::new())),
                status: StdMutex::new(GatewayStatus::initial()),
                next_generation: AtomicU64::new(0),
                tracker: ConnectionTracker::new(process_lookup.clone()),
                process_lookup,
                group_state: Arc::new(StdMutex::new(GroupRuntimeState::default())),
                resolver: StdMutex::new(Arc::new(SystemHostResolver)),
                dns_state: DnsIngressState::new(),
                transparent_active_global: Arc::new(AtomicU64::new(0)),
            }),
        })
    }

    pub fn https_debug(&self) -> Arc<crate::https_intercept::HttpsDebugRuntime> {
        self.https_debug.clone()
    }

    /// Install the host resolver used for CIDR rule matching and direct
    /// egress (the network service injects its DNS runtime here). Applies to
    /// the next `apply`; existing routes keep their resolved addresses.
    pub fn set_host_resolver(&self, resolver: Arc<dyn HostResolver>) {
        *self
            .inner
            .resolver
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = resolver;
    }

    /// Install the transparent DNS ingress configuration. The default remains
    /// disabled so legacy explicit-ingress tests keep pass-through DNS.
    pub fn set_dns_config(&self, config: GatewayDnsConfig) {
        self.inner.dns_state.set_config(config);
    }

    pub fn dns_config(&self) -> GatewayDnsConfig {
        self.inner.dns_state.config()
    }

    pub fn set_dns_state_path(&self, path: Option<std::path::PathBuf>) {
        self.inner.dns_state.set_persist_path(path);
    }

    pub fn dns_ingress_stats(&self) -> DnsIngressStatsView {
        self.inner.dns_state.stats()
    }

    pub fn dns_recent_decisions(&self) -> Vec<DnsDecisionView> {
        self.inner.dns_state.recent_decisions()
    }

    pub fn clear_dns_state(&self) {
        self.inner.dns_state.clear_on_network_change();
    }

    pub fn begin_dns_ingress_stop(&self) {
        self.inner.dns_state.begin_stop();
    }

    pub fn resume_dns_ingress(&self) {
        self.inner.dns_state.resume();
    }

    pub fn invalidate_dns_state_for_stop(&self) {
        self.inner.dns_state.invalidate_for_stop();
    }

    pub fn recovery(&self) -> Option<Arc<Recovery>> {
        self.inner
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()?
            .router
            .current()
            .recovery()
    }
    pub fn recovery_view(&self) -> Option<recovery::RecoveryView> {
        let router = self
            .inner
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()?
            .router
            .current();
        let recovery = router.recovery()?;
        let selected = router.diagnostic_routes()?.default;
        Some(
            recovery.view(
                selected
                    .as_ref()
                    .ok()
                    .map(|route| route.outbound.id.as_str()),
            ),
        )
    }

    pub fn diagnostic_routes(&self) -> Option<crate::inbound::DiagnosticRoutes> {
        let router = self
            .inner
            .active
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .as_ref()?
            .router
            .current();
        router.diagnostic_routes()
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
        self.apply_with_recovery(config, None).await
    }

    pub async fn apply_with_recovery(
        self: &Arc<Self>,
        config: GatewayConfig,
        options: Option<RecoveryOptions>,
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
                .map(|gateway| (gateway.listen, gateway.requested_port))
        };
        // Keep a temporary port stable across unrelated profile updates.
        let reusable = active_info.filter(|(listen, requested)| {
            config.listen_port == 0
                || config.listen_port == listen.port()
                || config.listen_port == *requested
        });
        if let Some((listen, _)) = reusable.filter(|_| config.enabled) {
            ensure_no_self_loop(&config, listen)?;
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
            // Resolving credentials may block on an OS prompt. Show startup
            // immediately, but keep an existing listener live during hot updates.
            if active_info.is_none() {
                self.set_status(GatewayStatus {
                    state: GatewayState::Starting,
                    detail: "gateway is preparing routes".to_owned(),
                    listen: None,
                    generation,
                    selected: selected_for(&config),
                    counters: None,
                    error: None,
                    updated_at_ms: now_ms(),
                });
            }
            match self.build_routing(&config, options).await {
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
        let built_apps = match build_app_ingresses(&config, &routing) {
            Ok(built) => built,
            Err(error) => {
                if active_info.is_none() {
                    self.set_failed(&error);
                }
                return Err(error);
            }
        };
        if reusable.is_some() {
            enum ReuseOutcome {
                Reused(Option<(Vec<ActiveExtra>, watch::Sender<Option<MeshError>>)>),
                Stop,
            }
            let outcome = {
                let mut active = self
                    .inner
                    .active
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                match active.as_mut() {
                    None => ReuseOutcome::Stop,
                    Some(active) => {
                        active.requested_port = config.listen_port;
                        let mut current_keys: Vec<String> = active
                            .extras
                            .iter()
                            .map(|extra| extra.restart_key.clone())
                            .collect();
                        current_keys.sort();
                        let mut desired_keys: Vec<String> = built_apps
                            .iter()
                            .map(|item| item.restart_key.clone())
                            .collect();
                        desired_keys.sort();
                        // Hot update: existing tunnels keep the Arc they already
                        // routed to; only new connections read the new table.
                        active.router.replace(routing.clone());
                        if current_keys == desired_keys {
                            for extra in active.extras.iter_mut() {
                                if let Some(built) =
                                    built_apps.iter().find(|item| item.config.id == extra.id)
                                {
                                    extra.router.replace(built.router.clone());
                                    extra.request = built.config.clone();
                                    extra.restart_key = built.restart_key.clone();
                                }
                            }
                            ReuseOutcome::Reused(None)
                        } else {
                            let old = std::mem::take(&mut active.extras);
                            ReuseOutcome::Reused(Some((old, active.extra_failure_tx.clone())))
                        }
                    }
                }
            };
            let reused_listen = {
                let active = self
                    .inner
                    .active
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                active.as_ref().map(|active| active.listen)
            };
            match (outcome, reused_listen) {
                (ReuseOutcome::Reused(None), Some(listen)) => {
                    self.set_status(running_status(&config, listen, generation));
                    return Ok(self.status().await);
                }
                (ReuseOutcome::Reused(Some((old, tx))), Some(listen)) => {
                    if let Err(error) = self.stop_extras(old).await {
                        self.set_failed(&error);
                        return Err(error);
                    }
                    let mut new_extras = Vec::new();
                    let mut start_error = None;
                    for built in &built_apps {
                        match self.spawn_extra(built, listen, tx.clone()).await {
                            Ok(extra) => new_extras.push(extra),
                            Err(error) => {
                                start_error = Some(error);
                                break;
                            }
                        }
                    }
                    if start_error.is_none() {
                        for extra in &new_extras {
                            if let Err(error) = ensure_no_self_loop(&config, extra.listen) {
                                start_error = Some(error);
                                break;
                            }
                        }
                    }
                    if let Some(error) = start_error {
                        let _ = self.stop_extras(new_extras).await;
                        self.set_failed(&error);
                        return Err(error);
                    }
                    let leftover = {
                        let mut active = self
                            .inner
                            .active
                            .lock()
                            .unwrap_or_else(|poisoned| poisoned.into_inner());
                        match active.as_mut() {
                            Some(current) => {
                                current.extras = new_extras;
                                None
                            }
                            None => Some(new_extras),
                        }
                    };
                    if let Some(leftover) = leftover {
                        let _ = self.stop_extras(leftover).await;
                    }
                    self.set_status(running_status(&config, listen, generation));
                    return Ok(self.status().await);
                }
                _ => {}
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
        let mut server = match InboundServer::bind_routed_with_debug(
            bind,
            slot.clone(),
            InboundLimits {
                allow_port_fallback: self.options.allow_port_fallback,
                ..InboundLimits::default()
            },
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
        server.mixed_runtime = Some(Arc::downgrade(&self.inner));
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
        let mut task = tokio::spawn(async move {
            let result = server.run(server_cancel).await;
            let _ = sender.send(Some(result));
        });
        let (extra_failure_tx, _) = watch::channel::<Option<MeshError>>(None);
        let mut extras = Vec::new();
        let mut start_error = None;
        for built in &built_apps {
            match self
                .spawn_extra(built, listen, extra_failure_tx.clone())
                .await
            {
                Ok(extra) => extras.push(extra),
                Err(error) => {
                    start_error = Some(error);
                    break;
                }
            }
        }
        if start_error.is_none() {
            for extra in &extras {
                if let Err(error) = ensure_no_self_loop(&config, extra.listen) {
                    start_error = Some(error);
                    break;
                }
            }
        }
        if let Some(error) = start_error {
            let _ = self.stop_extras(extras).await;
            cancel.cancel();
            let _ = tokio::time::timeout(self.options.stop_timeout, &mut task).await;
            self.set_failed(&error);
            return Err(error);
        }
        {
            let weak = Arc::downgrade(self);
            let mut rx = extra_failure_tx.subscribe();
            tokio::spawn(async move {
                loop {
                    if rx.changed().await.is_err() {
                        return;
                    }
                    let error = rx.borrow_and_update().clone();
                    if let Some(error) = error {
                        if let Some(runtime) = weak.upgrade() {
                            runtime.on_extra_failure(generation, &error).await;
                        }
                        return;
                    }
                }
            });
        }
        self.spawn_monitor(generation, exit.tx.subscribe());
        *self
            .inner
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ActiveGateway {
            requested_port: config.listen_port,
            generation,
            cancel,
            cancel_requested: false,
            exit,
            task,
            listen,
            counters,
            router: slot,
            extras,
            extra_failure_tx,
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
            app_ingresses: self.app_ingress_status(),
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
        let endpoint = self.resolve_outbound_endpoint(outbound).await;
        match outbound.kind {
            GatewayOutboundKind::HttpConnect | GatewayOutboundKind::Socks5 => {
                let protocol = match outbound.kind {
                    GatewayOutboundKind::HttpConnect => ProxyProtocol::HttpConnect,
                    GatewayOutboundKind::Socks5 => ProxyProtocol::Socks5,
                    _ => unreachable!(),
                };
                let credentials = self.resolve_credentials(outbound).await?;
                let probe = proxy::probe_with_credentials(
                    protocol,
                    &endpoint,
                    credentials.as_ref(),
                    target,
                    self.options.probe_timeout,
                )
                .await;
                Ok(proxy_probe_to_gateway(Some(&outbound.id), &probe))
            }
            GatewayOutboundKind::HttpsProxy => {
                let credentials = self.resolve_credentials(outbound).await?;
                let probe = proxy::probe_https_proxy(
                    &endpoint,
                    outbound.server_name.as_deref(),
                    outbound.tls_insecure,
                    credentials.as_ref(),
                    target,
                    self.options.probe_timeout,
                )
                .await;
                Ok(proxy_probe_to_gateway(Some(&outbound.id), &probe))
            }
            GatewayOutboundKind::Trojan => {
                let reference = outbound.secret_reference.as_deref().ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "a Trojan outbound needs a password secret reference",
                    )
                })?;
                let secret = self.secrets.resolve(reference).await?;
                let probe = proxy::probe_trojan(
                    &endpoint,
                    outbound.server_name.as_deref(),
                    outbound.tls_insecure,
                    &secret,
                    target,
                    self.options.probe_timeout,
                )
                .await;
                Ok(proxy_probe_to_gateway(Some(&outbound.id), &probe))
            }
            GatewayOutboundKind::AnyTls => {
                let reference = outbound.secret_reference.as_deref().ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "an AnyTLS outbound needs a password secret reference",
                    )
                })?;
                let secret = self.secrets.resolve(reference).await?;
                let probe = crate::anytls::probe(
                    &endpoint,
                    outbound.server_name.as_deref(),
                    outbound.tls_insecure,
                    &secret,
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
                let client =
                    ShadowsocksClient::new(&endpoint, method, &secret, self.options.probe_timeout)?;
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
            GatewayOutboundKind::HttpConnect
                | GatewayOutboundKind::HttpsProxy
                | GatewayOutboundKind::Socks5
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
        self: &Arc<Self>,
        config: &GatewayConfig,
        options: Option<RecoveryOptions>,
    ) -> Result<Arc<GatewayRouting>, MeshError> {
        let resolver = self
            .inner
            .resolver
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let direct: Arc<dyn InboundOutbound> = Arc::new(DirectOutbound::with_resolver(
            OutboundId::parse("ob_direct")?,
            resolver.clone(),
        ));
        let mut outbounds: BTreeMap<String, Arc<dyn InboundOutbound>> = BTreeMap::new();
        for outbound in config.outbounds.iter().filter(|outbound| outbound.enabled) {
            if outbound.secret_reference.is_some() && self.secrets.may_prompt() {
                outbounds.insert(
                    outbound.id.clone(),
                    Arc::new(InteractiveOutbound {
                        id: OutboundId::parse(&outbound.id)?,
                        config: outbound.clone(),
                        runtime: Arc::downgrade(self),
                        result: Default::default(),
                    }),
                );
                continue;
            }
            let endpoint = self.resolve_outbound_endpoint(outbound).await;
            outbounds.insert(
                outbound.id.clone(),
                self.build_outbound(outbound, &endpoint).await?,
            );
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
        let mut policy = CompiledPolicy::compile_with_extensions(
            config.mode,
            &config.rules,
            &config.default_target,
            config.default_outbound.as_deref(),
            &compiled_outbounds,
            &config.rule_sets,
            &config.groups,
        )?;
        let compiled_outbounds = compiled_outbounds
            .into_iter()
            .map(|outbound| (outbound.id.clone(), outbound))
            .collect();
        if let Some(options) = options {
            if policy.mode == GatewayMode::Global {
                policy.global = policy.default.target.clone();
            }
            // DIRECT selected explicitly remains a direct rule. A standby
            // DIRECT member must not silently bypass a strict proxy group.
            if !options.fallback_direct {
                for group in policy.groups.values_mut() {
                    if group.kind != GatewayGroupKind::Select
                        && group.members.iter().any(|m| m != "direct")
                    {
                        group.members.retain(|m| m != "direct");
                    }
                }
            }
            if !options.auto_select {
                for group in policy.groups.values_mut() {
                    if group.kind != GatewayGroupKind::Select {
                        group.kind = GatewayGroupKind::Select;
                        group.selected = group.members.first().cloned();
                    }
                }
            }
        }
        let mut router = GatewayRouting {
            recovery: None,
            policy,
            outbounds,
            compiled_outbounds,
            direct,
            dns_timeout: Duration::from_secs(5),
            registry: self.inner.registry.clone(),
            group_state: if options.is_some() {
                Arc::default()
            } else {
                self.inner.group_state.clone()
            },
            resolver,
            process_lookup: self.inner.process_lookup.clone(),
        };
        router.recovery = options.map(|opt| Arc::new(Recovery::new(&router, opt)));
        Ok(Arc::new(router))
    }

    async fn resolve_outbound_endpoint(&self, outbound: &GatewayOutboundConfig) -> ProxyEndpoint {
        if outbound.endpoint.host.parse::<IpAddr>().is_ok() {
            return outbound.endpoint.clone();
        }
        let resolver = self
            .inner
            .resolver
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        match resolver.resolve(&outbound.endpoint.host).await {
            Ok(addresses) => match addresses.into_iter().next() {
                Some(address) => ProxyEndpoint {
                    host: address.to_string(),
                    port: outbound.endpoint.port,
                },
                None => outbound.endpoint.clone(),
            },
            Err(error) => {
                eprintln!(
                    "[gateway] could not pre-resolve proxy endpoint {} via loop-safe resolver: {}; keeping hostname",
                    outbound.endpoint.host,
                    error.context.as_deref().unwrap_or("resolution failed")
                );
                outbound.endpoint.clone()
            }
        }
    }

    /// Build only the requested connector. Manual probes also work while stopped.
    pub async fn probe_connector(
        &self,
        outbound: &GatewayOutboundConfig,
    ) -> Result<Arc<dyn InboundOutbound>, MeshError> {
        let endpoint = self.resolve_outbound_endpoint(outbound).await;
        self.build_outbound(outbound, &endpoint).await
    }

    async fn build_outbound(
        &self,
        outbound: &GatewayOutboundConfig,
        endpoint: &ProxyEndpoint,
    ) -> Result<Arc<dyn InboundOutbound>, MeshError> {
        let id = OutboundId::parse(&outbound.id)?;
        match outbound.kind {
            GatewayOutboundKind::HttpConnect
            | GatewayOutboundKind::HttpsProxy
            | GatewayOutboundKind::Socks5 => {
                let protocol = match outbound.kind {
                    GatewayOutboundKind::HttpConnect => ProxyProtocol::HttpConnect,
                    GatewayOutboundKind::HttpsProxy => ProxyProtocol::HttpsProxy,
                    GatewayOutboundKind::Socks5 => ProxyProtocol::Socks5,
                    _ => unreachable!(),
                };
                let config = NativeProxyConfig {
                    protocol,
                    endpoint: endpoint.clone(),
                    secret_reference: outbound.secret_reference.clone(),
                    server_name: outbound.server_name.clone(),
                    tls_insecure: outbound.tls_insecure,
                };
                let credentials = self.resolve_credentials(outbound).await?;
                Ok(Arc::new(NativeProxyOutbound::new_with_credentials(
                    id,
                    config,
                    credentials,
                    self.options.probe_timeout,
                )?))
            }
            GatewayOutboundKind::Trojan => {
                let reference = outbound.secret_reference.as_deref().ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "a Trojan outbound needs a password secret reference",
                    )
                })?;
                let secret = self.secrets.resolve(reference).await?;
                let config = NativeProxyConfig {
                    protocol: ProxyProtocol::Trojan,
                    endpoint: endpoint.clone(),
                    secret_reference: outbound.secret_reference.clone(),
                    server_name: outbound.server_name.clone(),
                    tls_insecure: outbound.tls_insecure,
                };
                Ok(Arc::new(TrojanOutbound::new(
                    id,
                    config,
                    secret.as_str(),
                    self.options.probe_timeout,
                )?))
            }
            GatewayOutboundKind::AnyTls => {
                let reference = outbound.secret_reference.as_deref().ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "an AnyTLS outbound needs a password secret reference",
                    )
                })?;
                let secret = self.secrets.resolve(reference).await?;
                let config = NativeProxyConfig {
                    protocol: ProxyProtocol::AnyTls,
                    endpoint: endpoint.clone(),
                    secret_reference: outbound.secret_reference.clone(),
                    server_name: outbound.server_name.clone(),
                    tls_insecure: outbound.tls_insecure,
                };
                Ok(Arc::new(AnyTlsOutbound::new(
                    id,
                    config,
                    secret.as_str(),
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
                    endpoint,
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

    async fn spawn_extra(
        &self,
        built: &BuiltAppIngress,
        mixed: SocketAddr,
        failure_tx: watch::Sender<Option<MeshError>>,
    ) -> Result<ActiveExtra, MeshError> {
        let config = &built.config;
        let max_connections = config.max_connections.unwrap_or(512).clamp(1, 1024) as usize;
        let limits = InboundLimits {
            max_connections,
            ..InboundLimits::default()
        };
        let rate = if config.upload_limit_bps.is_some() || config.download_limit_bps.is_some() {
            Some(RateController::new(
                config.upload_limit_bps,
                config.download_limit_bps,
            ))
        } else {
            None
        };
        let tag = IngressTag::app(&config.id, &config.app_key, &config.label);
        let stored_rate = rate.clone();
        let router: Arc<dyn IngressRouter> = built.router.clone();
        let slot = RouterSlot::new(router);
        let cancel = CancellationToken::new();
        let cancel_requested = Arc::new(AtomicBool::new(false));
        let (listen, counters, task) = if let Some(port) = config.listen_port {
            let bind = SocketAddr::from(([127, 0, 0, 1], port));
            let server = InboundServer::bind_routed_with_ingress(
                bind,
                slot.clone(),
                limits,
                self.inner.tracker.clone(),
                Some(self.https_debug.clone()),
                tag,
                rate,
            )
            .await?;
            let listen = server.local_addr()?;
            let counters = server.counters();
            let server_cancel = cancel.clone();
            let flag = cancel_requested.clone();
            let tx = failure_tx;
            let task = tokio::spawn(async move {
                let result = server.run(server_cancel).await;
                if !flag.load(Ordering::SeqCst) {
                    let error = match result {
                        Err(error) => error,
                        Ok(()) => MeshError::with_context(
                            ErrorCode::InternalError,
                            "an application ingress stopped unexpectedly",
                        ),
                    };
                    let _ = tx.send(Some(error));
                }
            });
            (listen, counters, Some(task))
        } else {
            (mixed, Arc::new(InboundCounters::default()), None)
        };
        Ok(ActiveExtra {
            id: config.id.clone(),
            request: config.clone(),
            restart_key: built.restart_key.clone(),
            listen,
            router: slot,
            counters,
            cancel,
            cancel_requested,
            task,
            rate: stored_rate,
            transparent_active: Arc::new(AtomicU64::new(0)),
            transparent_accepted: Arc::new(AtomicU64::new(0)),
        })
    }

    async fn stop_extras(&self, mut extras: Vec<ActiveExtra>) -> Result<(), MeshError> {
        for extra in &extras {
            extra.cancel_requested.store(true, Ordering::SeqCst);
            extra.cancel.cancel();
        }
        for extra in &mut extras {
            let Some(task) = extra.task.as_mut() else {
                continue;
            };
            let finished = tokio::time::timeout(self.options.stop_timeout, &mut *task)
                .await
                .is_ok();
            if !finished {
                task.abort();
                return Err(MeshError::with_context(
                    ErrorCode::StopTimeout,
                    "an application ingress did not stop within the shutdown bound",
                ));
            }
        }
        Ok(())
    }

    async fn on_extra_failure(self: &Arc<Self>, generation: u64, error: &MeshError) {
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
        drop(active);
        self.set_failed(error);
    }

    /// Snapshot of application-scoped ingress listeners bound by the current
    /// running generation.
    pub fn app_ingress_status(&self) -> Vec<AppIngressRuntimeView> {
        let active = self
            .inner
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(active) = active.as_ref() else {
            return Vec::new();
        };
        active
            .extras
            .iter()
            .map(|extra| {
                let snapshot = extra.counters.snapshot(extra.listen);
                AppIngressRuntimeView {
                    id: extra.id.clone(),
                    app_key: extra.request.app_key.clone(),
                    label: extra.request.label.clone(),
                    listen: Some(extra.listen),
                    accepted: snapshot.accepted,
                    rejected: snapshot.rejected,
                    active: snapshot.active,
                    transparent_accepted: extra.transparent_accepted.load(Ordering::SeqCst),
                    transparent_active: extra.transparent_active.load(Ordering::SeqCst),
                    max_connections: extra.request.max_connections.unwrap_or(512) as usize,
                    upload_limit_bps: extra.request.upload_limit_bps,
                    download_limit_bps: extra.request.download_limit_bps,
                }
            })
            .collect()
    }

    /// Selection snapshot for one transparent flow. An explicit application
    /// policy wins according to identity key order; otherwise the global
    /// routing table is used and the flow is unmanaged.
    pub(crate) fn transparent_selection(
        &self,
        identity: &TransparentIdentity,
    ) -> Option<TransparentSelection> {
        let active = self
            .inner
            .active
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let active = active.as_ref()?;
        let resolver = self
            .inner
            .resolver
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let dns = Some(DnsIngressContext::new(
            self.inner.dns_state.clone(),
            resolver,
        ));
        for key in &identity.app_keys {
            if let Some(extra) = active
                .extras
                .iter()
                .find(|extra| extra.request.app_key == *key)
            {
                return Some(TransparentSelection {
                    router: extra.router.current(),
                    managed: true,
                    app_policy_id: Some(extra.id.clone()),
                    app_key: Some(extra.request.app_key.clone()),
                    label: Some(extra.request.label.clone()),
                    rate: extra.rate.clone(),
                    max_connections: extra.request.max_connections,
                    active_counter: extra.transparent_active.clone(),
                    accepted_counter: Some(extra.transparent_accepted.clone()),
                    global_active_counter: self.inner.transparent_active_global.clone(),
                    global_max_connections: crate::transparent::MAX_TRANSPARENT_FLOWS as u32,
                    dns,
                });
            }
        }
        Some(TransparentSelection {
            router: active.router.current(),
            managed: false,
            app_policy_id: None,
            app_key: None,
            label: None,
            rate: None,
            max_connections: None,
            active_counter: Arc::new(AtomicU64::new(0)),
            accepted_counter: None,
            global_active_counter: self.inner.transparent_active_global.clone(),
            global_max_connections: crate::transparent::MAX_TRANSPARENT_FLOWS as u32,
            dns,
        })
    }

    pub(crate) fn connection_tracker(&self) -> Arc<ConnectionTracker> {
        self.inner.tracker.clone()
    }

    /// Evaluate a transparent flow against the running gateway. The decision
    /// is advisory for the platform extension: `pass_through` may only be
    /// used when the flow is unmanaged and would go direct anyway.
    pub async fn evaluate_transparent_flow(
        &self,
        target: &ProxyTarget,
        identity: &TransparentIdentity,
    ) -> TransparentDecision {
        let identity = identity.clone().sanitized();
        let selection = self.transparent_selection(&identity);
        crate::transparent::evaluate(selection, target, &identity).await
    }

    /// Carry one transparent TCP flow. The stream carries the JSON control
    /// reply followed by raw payload bytes when the flow is tunnelled.
    pub async fn serve_transparent_tcp<S>(
        self: &Arc<Self>,
        stream: S,
        target: ProxyTarget,
        identity: TransparentIdentity,
    ) -> Result<(), MeshError>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let identity = identity.sanitized();
        let selection = self.transparent_selection(&identity);
        crate::transparent::serve_tcp(
            stream,
            target,
            identity,
            selection,
            self.connection_tracker(),
        )
        .await
    }

    /// Carry one transparent UDP flow. The stream carries the JSON control
    /// reply followed by length-prefixed datagram frames in both directions.
    pub async fn serve_transparent_udp<S>(
        self: &Arc<Self>,
        stream: S,
        target: ProxyTarget,
        identity: TransparentIdentity,
    ) -> Result<(), MeshError>
    where
        S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin + Send + 'static,
    {
        let identity = identity.sanitized();
        let selection = self.transparent_selection(&identity);
        crate::transparent::serve_udp(
            stream,
            target,
            identity,
            selection,
            self.connection_tracker(),
        )
        .await
    }

    async fn stop_active(&self) -> Result<(), MeshError> {
        self.inner.dns_state.save_state();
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
        for extra in &active.extras {
            extra.cancel_requested.store(true, Ordering::SeqCst);
            extra.cancel.cancel();
        }
        let main_stopped = active.exit.wait(self.options.stop_timeout).await;
        if main_stopped {
            let _ = tokio::time::timeout(self.options.stop_timeout, &mut active.task).await;
        } else {
            active.task.abort();
        }
        let extras_stopped = self.stop_extras(active.extras).await;
        if !main_stopped {
            return Err(MeshError::with_context(
                ErrorCode::StopTimeout,
                "the loopback ingress did not stop within the shutdown bound",
            ));
        }
        extras_stopped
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
        self.inner.dns_state.save_state();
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
        RuleTarget::Group { id } => config
            .groups
            .iter()
            .find(|item| item.id == *id)
            .map(|item| item.name.clone())
            .unwrap_or_else(|| "策略组已移除".to_owned()),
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

fn valid_ingress_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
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
        meshvia_connect::platform::connect_tcp(&target.host, target.port),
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

    #[tokio::test]
    async fn interactive_credentials_are_only_requested_once_on_first_use() {
        struct Interactive(std::sync::atomic::AtomicUsize);
        #[async_trait]
        impl SecretResolver for Interactive {
            fn may_prompt(&self) -> bool {
                true
            }
            async fn resolve(&self, _: &str) -> Result<Zeroizing<String>, MeshError> {
                self.0.fetch_add(1, Ordering::SeqCst);
                tokio::task::yield_now().await;
                Ok(Zeroizing::new(PASSWORD.into()))
            }
        }
        let echo = spawn_tcp_echo().await;
        let (server, cancel) = spawn_shadowsocks_tcp_server(METHOD, PASSWORD).await;
        let (mut config, id) = shadowsocks_config(server, PASSWORD);
        config.mode = GatewayMode::Rule;
        config.default_target = RuleTarget::Outbound { id };
        add_shadowsocks_node(
            &mut config,
            "idle",
            SocketAddr::from(([127, 0, 0, 1], 5011)),
        );
        let secrets = Arc::new(Interactive(Default::default()));
        let runtime = GatewayRuntime::new(secrets.clone(), options_for(echo));
        let status = runtime
            .apply_with_recovery(
                config,
                Some(RecoveryOptions {
                    auto_select: true,
                    fallback_direct: false,
                    interval_seconds: 5,
                }),
            )
            .await
            .unwrap();
        let listen = status.listen.unwrap();
        let recovery = runtime.recovery().unwrap();
        assert_eq!(
            secrets.0.load(Ordering::SeqCst),
            0,
            "opening the listener must not prompt"
        );
        assert!(
            recovery.batch(1).1.is_empty(),
            "background probes must not prompt"
        );
        let (a, b) = tokio::join!(
            socks5_round_trip(listen, echo),
            socks5_round_trip(listen, echo)
        );
        assert_eq!(a, b"ping");
        assert_eq!(b, b"ping");
        assert_eq!(secrets.0.load(Ordering::SeqCst), 1);
        assert_eq!(recovery.batch(2).1.len(), 1);
        runtime.stop().await.unwrap();
        cancel.cancel();
    }

    #[tokio::test]
    async fn interactive_credential_denial_recovers_without_reapplying_routes() {
        struct Locked(AtomicBool);
        #[async_trait]
        impl SecretResolver for Locked {
            fn may_prompt(&self) -> bool {
                true
            }
            async fn resolve(&self, _: &str) -> Result<Zeroizing<String>, MeshError> {
                if self.0.load(Ordering::SeqCst) {
                    return Err(MeshError::with_context(
                        ErrorCode::SecretStoreFailed,
                        "authorization denied",
                    ));
                }
                Ok(Zeroizing::new(PASSWORD.into()))
            }
        }
        let echo = spawn_tcp_echo().await;
        let (server, cancel) = spawn_shadowsocks_tcp_server(METHOD, PASSWORD).await;
        let (config, id) = shadowsocks_config(server, PASSWORD);
        let secrets = Arc::new(Locked(AtomicBool::new(true)));
        let runtime = GatewayRuntime::new(secrets.clone(), options_for(echo));
        let router = runtime.build_routing(&config, None).await.unwrap();
        let connector = &router.outbounds[&id];
        let target = ProxyTarget::new(echo.ip().to_string(), echo.port()).unwrap();
        assert!(
            matches!(connector.connect(&target).await,Err(e) if e.code==ErrorCode::SecretStoreFailed)
        );
        // A user-initiated probe has now unlocked the same credential store.
        secrets.0.store(false, Ordering::SeqCst);
        let mut stream = connector.connect(&target).await.unwrap();
        stream.write_all(b"ping").await.unwrap();
        let mut buf = [0; 4];
        stream.read_exact(&mut buf).await.unwrap();
        assert_eq!(&buf, b"ping");
        cancel.cancel();
    }

    #[tokio::test]
    async fn pending_node_secret_reports_starting_without_claiming_a_listener() {
        struct PendingSecret(tokio::sync::Notify);
        #[async_trait]
        impl SecretResolver for PendingSecret {
            async fn resolve(&self, _: &str) -> Result<Zeroizing<String>, MeshError> {
                self.0.notify_one();
                std::future::pending().await
            }
        }
        let secrets = Arc::new(PendingSecret(tokio::sync::Notify::new()));
        let endpoint = SocketAddr::from(([127, 0, 0, 1], 5011));
        let runtime = GatewayRuntime::new(secrets.clone(), options_for(endpoint));
        let (config, _) = shadowsocks_config(endpoint, PASSWORD);
        tokio::select! {
            _ = secrets.0.notified() => {},
            _ = runtime.apply(config) => panic!("unexpected credential result"),
            _ = tokio::time::sleep(Duration::from_secs(3)) => panic!("lookup not reached"),
        }
        let status = runtime.status().await;
        assert_eq!(status.state, GatewayState::Starting);
        assert!(status.listen.is_none());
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
            ..GatewayOptions::default()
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
        let (mut control, relay) = open_udp_association(listen).await;
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut request = vec![0u8, 0, 0, 1];
        request.extend_from_slice(&[127, 0, 0, 1]);
        request.extend_from_slice(&udp_echo.port().to_be_bytes());
        request.extend_from_slice(b"ss-udp");
        let mut buffer = [0u8; 4096];
        let mut totals = Vec::new();
        for _ in 0..2 {
            client.send_to(&request, relay).await.unwrap();
            let (read, _) =
                tokio::time::timeout(Duration::from_secs(3), client.recv_from(&mut buffer))
                    .await
                    .expect("UDP through native Shadowsocks must reach the target")
                    .unwrap();
            assert_eq!(&buffer[10..read], b"ss-udp");
            let before = runtime.connections();
            let flow = before
                .connections
                .iter()
                .find(|c| {
                    c.protocol == crate::connections::ConnectionProtocol::Socks5Udp
                        && c.target_port == udp_echo.port()
                })
                .expect("tracked Shadowsocks UDP echo");
            assert_eq!(flow.status, crate::connections::ConnectionStatus::Active);
            totals.push((flow.upload_bytes, flow.download_bytes));
        }
        assert_eq!(totals, [(6, 6), (12, 12)]);
        runtime.stop().await.unwrap();
        assert_eq!(runtime.connections().stats.active, 0);
        let eof = tokio::time::timeout(Duration::from_secs(2), control.read(&mut buffer))
            .await
            .unwrap();
        assert_eq!(eof.unwrap(), 0);
        cancel.cancel();
    }

    /// Re-binding an ephemeral UDP port also races with unrelated tests in
    /// this binary that may be handed the same port by the OS immediately
    /// after it is released. Retry briefly so only a socket that is still
    /// owned (never released) fails the assertion after the deadline.
    async fn rebound_udp_socket(
        address: std::net::SocketAddr,
    ) -> std::io::Result<std::net::UdpSocket> {
        let deadline = tokio::time::Instant::now() + Duration::from_secs(2);
        loop {
            match std::net::UdpSocket::bind(address) {
                Ok(socket) => return Ok(socket),
                Err(error)
                    if error.kind() == std::io::ErrorKind::AddrInUse
                        && tokio::time::Instant::now() < deadline =>
                {
                    tokio::time::sleep(Duration::from_millis(5)).await;
                }
                Err(error) => return Err(error),
            }
        }
    }

    #[tokio::test]
    async fn udp_ingress_stop_releases_relay_even_when_control_and_target_are_open() {
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::default()),
            GatewayOptions::default(),
        );
        let running = runtime
            .apply(GatewayConfig {
                enabled: true,
                listen_port: 0,
                ..GatewayConfig::default()
            })
            .await
            .unwrap();
        let (mut control, relay) = open_udp_association(running.listen.unwrap()).await;
        let client = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let target = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let mut request = vec![0, 0, 0, 1, 127, 0, 0, 1];
        request.extend_from_slice(&target.local_addr().unwrap().port().to_be_bytes());
        request.extend_from_slice(b"one-way");
        client.send_to(&request, relay).await.unwrap();
        let mut buffer = [0; 32];
        let (n, outbound_source) =
            tokio::time::timeout(Duration::from_secs(2), target.recv_from(&mut buffer))
                .await
                .expect("target should receive the datagram")
                .unwrap();
        assert_eq!(&buffer[..n], b"one-way");
        let pending = runtime.connections();
        assert_eq!(pending.stats.active, 1);
        assert_eq!(
            pending.connections[0].status,
            crate::connections::ConnectionStatus::Connecting
        );
        assert_eq!(pending.connections[0].download_bytes, 0);

        runtime.stop().await.unwrap();
        let stopped = runtime.connections();
        let relay_socket = rebound_udp_socket(relay).await;
        let outbound_socket = rebound_udp_socket(outbound_source).await;
        assert_eq!(
            (
                stopped.stats.active,
                relay_socket.is_ok(),
                outbound_socket.is_ok()
            ),
            (0, true, true),
            "stop must close the flow and release both UDP sockets before returning"
        );
        assert_eq!(
            stopped.connections[0].status,
            crate::connections::ConnectionStatus::Closed
        );
        let eof = tokio::time::timeout(Duration::from_secs(2), control.read(&mut buffer))
            .await
            .unwrap();
        assert_eq!(eof.unwrap(), 0);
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
            server_name: None,
            tls_insecure: false,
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
            server_name: None,
            tls_insecure: false,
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
    async fn diagnostic_route_uses_the_rule_fallback_when_global_is_empty() {
        let echo = spawn_tcp_echo().await;
        let (server, cancel) = spawn_shadowsocks_tcp_server(METHOD, PASSWORD).await;
        let (mut config, id) = shadowsocks_config(server, PASSWORD);
        config.mode = GatewayMode::Rule;
        config.default_outbound = None;
        config.default_target = RuleTarget::Outbound { id: id.clone() };
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::new("test/shadowsocks", PASSWORD)),
            options_for(echo),
        );
        runtime.apply(config).await.unwrap();
        let route = runtime.diagnostic_routes().unwrap().default.unwrap();
        assert_eq!(route.outbound.id, id);
        cancel.cancel();
        runtime.stop().await.unwrap();
    }

    #[tokio::test]
    async fn diagnostic_route_reaches_only_the_configured_outbound() {
        let echo = spawn_tcp_echo().await;
        let (server, cancel) = spawn_shadowsocks_tcp_server(METHOD, PASSWORD).await;
        let (mut config, id) = shadowsocks_config(server, PASSWORD);
        config.mode = GatewayMode::Global;
        config.default_outbound = Some(id.clone());
        let runtime = GatewayRuntime::new(
            Arc::new(StaticSecrets::new("test/shadowsocks", PASSWORD)),
            options_for(echo),
        );
        assert!(runtime.diagnostic_routes().is_none());
        runtime.apply(config).await.unwrap();
        let route = runtime
            .diagnostic_routes()
            .expect("running router")
            .default
            .unwrap();
        assert_eq!(route.outbound.id, id);
        let target = ProxyTarget::new(echo.ip().to_string(), echo.port()).unwrap();
        let mut stream = route.connector.connect(&target).await.unwrap();
        stream.write_all(b"check").await.unwrap();
        let mut reply = [0; 5];
        stream.read_exact(&mut reply).await.unwrap();
        assert_eq!(&reply, b"check");
        cancel.cancel();
        runtime.stop().await.unwrap();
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

    struct CountingLookup {
        calls: std::sync::atomic::AtomicUsize,
    }

    #[async_trait]
    impl ProcessLookup for CountingLookup {
        async fn lookup(&self, _source: SocketAddr) -> Option<crate::connections::LocalProcess> {
            self.calls.fetch_add(1, Ordering::SeqCst);
            None
        }
    }

    fn routing_with_lookup(
        policy: CompiledPolicy,
        lookup: Arc<dyn ProcessLookup>,
    ) -> GatewayRouting {
        GatewayRouting {
            recovery: None,
            policy,
            outbounds: BTreeMap::new(),
            compiled_outbounds: BTreeMap::new(),
            direct: Arc::new(DirectOutbound::new(OutboundId::parse("direct").unwrap())),
            dns_timeout: Duration::from_secs(1),
            registry: Arc::new(StdMutex::new(OutboundRegistry::new())),
            group_state: Arc::new(StdMutex::new(GroupRuntimeState::default())),
            resolver: Arc::new(SystemHostResolver),
            process_lookup: lookup,
        }
    }

    #[tokio::test]
    async fn routing_skips_process_lookup_when_no_process_rule_needs_it() {
        let lookup = Arc::new(CountingLookup {
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let policy =
            CompiledPolicy::compile(GatewayMode::Rule, &[], &RuleTarget::Direct, None, &[])
                .unwrap();
        let routing = routing_with_lookup(policy, lookup.clone());
        let target = ProxyTarget::new("127.0.0.1", 80).unwrap();
        routing
            .route_for_context(&target, Some("127.0.0.1:43123".parse().unwrap()))
            .await
            .unwrap();
        assert_eq!(lookup.calls.load(Ordering::SeqCst), 0);
    }

    #[tokio::test]
    async fn routing_keeps_process_lookup_when_a_process_rule_exists() {
        let lookup = Arc::new(CountingLookup {
            calls: std::sync::atomic::AtomicUsize::new(0),
        });
        let policy = CompiledPolicy::compile(
            GatewayMode::Rule,
            &[GatewayRuleConfig {
                id: "r-proc".to_owned(),
                kind: crate::policy::GatewayRuleKind::ProcessName,
                value: "curl".to_owned(),
                target: RuleTarget::Direct,
                no_resolve: false,
            }],
            &RuleTarget::Direct,
            None,
            &[],
        )
        .unwrap();
        let routing = routing_with_lookup(policy, lookup.clone());
        let target = ProxyTarget::new("127.0.0.1", 80).unwrap();
        routing
            .route_for_context(&target, Some("127.0.0.1:43123".parse().unwrap()))
            .await
            .unwrap();
        assert_eq!(lookup.calls.load(Ordering::SeqCst), 1);
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn process_name_rule_matches_real_client_process_and_keeps_order() {
        let echo = spawn_tcp_echo().await;
        let http = spawn_http_target().await;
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
                rules: vec![GatewayRuleConfig {
                    id: "r-curl".to_owned(),
                    kind: crate::policy::GatewayRuleKind::ProcessName,
                    value: "curl".to_owned(),
                    target: RuleTarget::Reject,
                    no_resolve: false,
                }],
                ..GatewayConfig::default()
            })
            .await
            .unwrap();
        assert_eq!(status.state, GatewayState::Running);
        let listen = status.listen.unwrap();

        // A real curl client is attributed through lsof + ps and rejected.
        let output = tokio::process::Command::new("/usr/bin/curl")
            .args([
                "-sS",
                "--max-time",
                "10",
                "--noproxy",
                "",
                "-x",
                &format!("http://{listen}"),
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                &format!("http://{http}/"),
            ])
            .output()
            .await
            .expect("spawn curl");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "403");
        let rejected = wait_for_connection(&runtime, |connection| {
            connection.rule_id.as_deref() == Some("r-curl")
        })
        .await;
        assert_eq!(
            rejected.status,
            crate::connections::ConnectionStatus::Rejected
        );
        assert_eq!(rejected.rule_label.as_deref(), Some("PROCESS-NAME curl"));

        // This test process itself is not curl: the rule is skipped and the
        // connection reaches the echo target through the default exit.
        assert_eq!(socks5_round_trip(listen, echo).await, b"ping");
        let direct = wait_for_connection(&runtime, |connection| {
            connection.rule_id.as_deref() == Some(crate::policy::DEFAULT_RULE_ID)
                && connection.target_port == echo.port()
        })
        .await;
        assert_eq!(direct.outbound_label.as_deref(), Some("DIRECT"));
        runtime.stop().await.unwrap();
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
                no_resolve: false,
            },
            GatewayRuleConfig {
                id: "r-reject".to_owned(),
                kind: crate::policy::GatewayRuleKind::IpCidr,
                value: "203.0.113.0/24".to_owned(),
                target: RuleTarget::Reject,
                no_resolve: false,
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
            server_name: None,
            tls_insecure: false,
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
            server_name: None,
            tls_insecure: false,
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
            server_name: None,
            tls_insecure: false,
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

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn process_path_rule_matches_real_client_executable_path() {
        let http = spawn_http_target().await;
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
                rules: vec![GatewayRuleConfig {
                    id: "r-curl-path".to_owned(),
                    kind: crate::policy::GatewayRuleKind::ProcessPath,
                    value: "/usr/bin/curl".to_owned(),
                    target: RuleTarget::Reject,
                    no_resolve: false,
                }],
                ..GatewayConfig::default()
            })
            .await
            .unwrap();
        assert_eq!(status.state, GatewayState::Running);
        let listen = status.listen.unwrap();
        let output = tokio::process::Command::new("/usr/bin/curl")
            .args([
                "-sS",
                "--max-time",
                "10",
                "--noproxy",
                "",
                "-x",
                &format!("http://{listen}"),
                "-o",
                "/dev/null",
                "-w",
                "%{http_code}",
                &format!("http://{http}/"),
            ])
            .output()
            .await
            .expect("spawn curl");
        assert_eq!(String::from_utf8_lossy(&output.stdout), "403");
        let rejected = wait_for_connection(&runtime, |connection| {
            connection.rule_id.as_deref() == Some("r-curl-path")
        })
        .await;
        assert_eq!(
            rejected.rule_label.as_deref(),
            Some("PROCESS-PATH /usr/bin/curl")
        );
        runtime.stop().await.unwrap();
    }
}
