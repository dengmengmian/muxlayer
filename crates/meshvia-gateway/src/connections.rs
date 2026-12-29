//! Live connection records and traffic accounting.
//!
//! The tracker is the single source for the connections page, the total
//! traffic counters and rule hit counts. Every byte here came from an ingress
//! connection that MeshVia actually carried; no figure is estimated from a
//! configuration or a declared capability.

use std::collections::{BTreeMap, VecDeque};
use std::net::SocketAddr;
use std::sync::atomic::{AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::Instant;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};
use tokio_util::sync::CancellationToken;

use crate::proxy::ProxyTarget;

/// Bounded retained connection history (active + closed). Large enough for
/// meaningful history inspection in the UI while still capped so long-running
/// gateways cannot grow connection state without bound.
pub const MAX_RETAINED_CONNECTIONS: usize = 2048;
pub const MAX_RECENT_FAILURES: usize = 100;
pub const DEFAULT_RULE_ID: &str = "__default__";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionProtocol {
    HttpConnect,
    Http,
    Socks5,
    Socks5Udp,
    /// A TCP flow delivered by the platform transparent proxy ingress.
    TransparentTcp,
    /// A UDP flow delivered by the platform transparent proxy ingress.
    TransparentUdp,
    /// A TCP flow delivered by the native TUN packet data plane.
    TunTcp,
    /// A UDP flow delivered by the native TUN packet data plane.
    TunUdp,
}

impl ConnectionProtocol {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::HttpConnect => "http_connect",
            Self::Http => "http",
            Self::Socks5 => "socks5",
            Self::Socks5Udp => "socks5_udp",
            Self::TransparentTcp => "transparent_tcp",
            Self::TransparentUdp => "transparent_udp",
            Self::TunTcp => "tun_tcp",
            Self::TunUdp => "tun_udp",
        }
    }

    pub const fn network(self) -> &'static str {
        match self {
            Self::Socks5Udp | Self::TransparentUdp | Self::TunUdp => "udp",
            _ => "tcp",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionStatus {
    Connecting,
    Active,
    Closed,
    Failed,
    Rejected,
}

impl ConnectionStatus {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Connecting => "connecting",
            Self::Active => "active",
            Self::Closed => "closed",
            Self::Failed => "failed",
            Self::Rejected => "rejected",
        }
    }

    const fn is_active(self) -> bool {
        matches!(self, Self::Connecting | Self::Active)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum FailureCategory {
    /// A rule chose REJECT before any upstream connection was attempted.
    RuleRejected,
    /// Local DNS resolution needed for CIDR matching (or direct dial) failed.
    DnsFailure,
    /// The upstream proxy demanded credentials we do not have, or rejected ours.
    ProxyAuthentication,
    /// The upstream proxy refused the request for another reason.
    ProxyRejected,
    /// The proxy endpoint could not be reached or timed out during handshake.
    ProxyUnreachable,
    /// A direct connection to the target could not be established.
    TargetUnreachable,
    /// Connecting or reading from the upstream exceeded a bound.
    UpstreamTimeout,
    /// The selected node is disabled or no longer configured.
    OutboundUnavailable,
    /// The selected outbound cannot carry this protocol (for example UDP over
    /// HTTP CONNECT).
    Unsupported,
    /// A protocol handshake failed (for example Shadowsocks).
    HandshakeFailed,
    IoError,
    Internal,
}

impl FailureCategory {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::RuleRejected => "rule_rejected",
            Self::DnsFailure => "dns_failure",
            Self::ProxyAuthentication => "proxy_authentication",
            Self::ProxyRejected => "proxy_rejected",
            Self::ProxyUnreachable => "proxy_unreachable",
            Self::TargetUnreachable => "target_unreachable",
            Self::UpstreamTimeout => "upstream_timeout",
            Self::OutboundUnavailable => "outbound_unavailable",
            Self::Unsupported => "unsupported",
            Self::HandshakeFailed => "handshake_failed",
            Self::IoError => "io_error",
            Self::Internal => "internal",
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectionFailure {
    pub category: FailureCategory,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl ConnectionFailure {
    pub fn new(category: FailureCategory, code: Option<String>, message: Option<String>) -> Self {
        Self {
            category,
            code,
            message,
        }
    }

    pub fn from_message(category: FailureCategory, message: impl Into<String>) -> Self {
        Self {
            category,
            code: None,
            message: Some(message.into()),
        }
    }
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct RuleRef {
    pub id: String,
    pub label: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct OutboundRef {
    pub id: String,
    pub label: String,
    pub kind: String,
}

/// Which ingress carried a connection and, for application-scoped listeners,
/// which application policy owns it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct IngressTag {
    pub ingress: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_policy_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_key: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app_label: Option<String>,
}

impl Default for IngressTag {
    fn default() -> Self {
        Self::mixed()
    }
}

impl IngressTag {
    pub fn mixed() -> Self {
        Self {
            ingress: "mixed".to_owned(),
            app_policy_id: None,
            app_key: None,
            app_label: None,
        }
    }

    pub fn app(policy_id: &str, app_key: &str, label: &str) -> Self {
        Self {
            ingress: "app".to_owned(),
            app_policy_id: Some(policy_id.to_owned()),
            app_key: Some(app_key.to_owned()),
            app_label: Some(label.to_owned()),
        }
    }

    /// Transparent proxy ingress. The policy fields are present only when the
    /// flow matched an explicit application policy.
    pub fn transparent(
        policy_id: Option<&str>,
        app_key: Option<&str>,
        label: Option<&str>,
    ) -> Self {
        Self {
            ingress: "transparent".to_owned(),
            app_policy_id: policy_id.map(str::to_owned),
            app_key: app_key.map(str::to_owned),
            app_label: label.map(str::to_owned),
        }
    }

    /// Native TUN ingress. Packet Tunnel cannot provide a reliable per-flow
    /// application identity, so no application policy fields are claimed.
    pub fn tun() -> Self {
        Self {
            ingress: "tun".to_owned(),
            app_policy_id: None,
            app_key: None,
            app_label: None,
        }
    }
}

#[derive(Debug, Clone)]
pub struct ConnectionMeta {
    pub protocol: ConnectionProtocol,
    pub target: ProxyTarget,
    pub source: SocketAddr,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectionView {
    pub id: u64,
    pub status: ConnectionStatus,
    pub protocol: ConnectionProtocol,
    pub network: &'static str,
    pub target_host: String,
    pub target_port: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub domain_evidence: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dns_path: Option<String>,
    pub resolved_ips: Vec<String>,
    pub source_ip: String,
    pub source_port: u16,
    pub app_name: Option<String>,
    pub process_name: Option<String>,
    pub process_pid: Option<u32>,
    pub executable_path: Option<String>,
    pub ingress: String,
    pub app_policy_id: Option<String>,
    pub app_policy_label: Option<String>,
    pub app_key: Option<String>,
    pub rule_id: Option<String>,
    pub rule_label: Option<String>,
    pub outbound_id: Option<String>,
    pub outbound_label: Option<String>,
    pub outbound_kind: Option<String>,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub started_at_ms: u64,
    pub updated_at_ms: u64,
    pub ended_at_ms: Option<u64>,
    pub duration_ms: u64,
    pub detail: Option<String>,
    pub failure: Option<ConnectionFailure>,
    pub disconnectable: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectionFailureView {
    pub id: u64,
    pub at_ms: u64,
    pub protocol: ConnectionProtocol,
    pub target_host: String,
    pub target_port: u16,
    pub app_name: Option<String>,
    pub ingress: String,
    pub rule_label: Option<String>,
    pub outbound_label: Option<String>,
    pub category: FailureCategory,
    pub code: Option<String>,
    pub message: Option<String>,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct ConnectionStats {
    pub active: u64,
    pub total_connections: u64,
    pub failed_connections: u64,
    pub upload_bytes: u64,
    pub download_bytes: u64,
    pub upload_bytes_per_sec: u64,
    pub download_bytes_per_sec: u64,
}

#[derive(Debug, Clone, Serialize, Default)]
pub struct RuleHitView {
    pub hits: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ConnectionSnapshot {
    pub stats: ConnectionStats,
    pub connections: Vec<ConnectionView>,
    pub failures: Vec<ConnectionFailureView>,
    pub sampled_at_ms: u64,
    pub limitations: Vec<String>,
}

/// Best-effort attribution of the local socket peer that opened a proxied
/// connection. `name` is the kernel/process name used by PROCESS-NAME rules;
/// `app_label` is the owning top-level application label for display.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocalProcess {
    pub pid: u32,
    pub name: String,
    pub app_label: Option<String>,
    /// Full executable path (`ps -o comm=`), used by PROCESS-PATH rules.
    pub executable_path: Option<String>,
}

#[async_trait]
pub trait ProcessLookup: Send + Sync {
    /// Best-effort process attribution for the local side of an ingress
    /// connection. `None` is a normal result, not an error.
    async fn lookup(&self, source: SocketAddr) -> Option<LocalProcess>;

    /// Resolve a new inbound socket before routing, without reusing a previous owner's metadata.
    async fn lookup_connection(
        &self,
        source: SocketAddr,
        _listener: SocketAddr,
    ) -> Option<LocalProcess> {
        self.lookup(source).await
    }
}

pub struct NoProcessLookup;

#[async_trait]
impl ProcessLookup for NoProcessLookup {
    async fn lookup(&self, _source: SocketAddr) -> Option<LocalProcess> {
        None
    }
}

#[derive(Debug, Clone, Serialize, Default)]
struct RuleAggregate {
    label: String,
    hits: u64,
}

struct Entry {
    id: u64,
    protocol: ConnectionProtocol,
    target: ProxyTarget,
    source: SocketAddr,
    cancel: CancellationToken,
    cancel_reason: AtomicU8,
    upload: AtomicU64,
    download: AtomicU64,
    state: StdMutex<EntryState>,
}

struct EntryState {
    status: ConnectionStatus,
    ingress: IngressTag,
    rule: Option<RuleRef>,
    outbound: Option<OutboundRef>,
    resolved_ips: Vec<String>,
    domain: Option<String>,
    domain_evidence: Option<String>,
    dns_path: Option<String>,
    app_name: Option<String>,
    process_name: Option<String>,
    process_pid: Option<u32>,
    executable_path: Option<String>,
    started_at_ms: u64,
    updated_at_ms: u64,
    ended_at_ms: Option<u64>,
    detail: Option<String>,
    failure: Option<ConnectionFailure>,
    rule_counted: bool,
    finished: bool,
}

struct RateSample {
    at: Instant,
    upload: u64,
    download: u64,
    upload_rate: u64,
    download_rate: u64,
}

pub struct ConnectionTracker {
    next_id: AtomicU64,
    entries: StdMutex<BTreeMap<u64, Arc<Entry>>>,
    failures: StdMutex<VecDeque<ConnectionFailureView>>,
    rule_stats: StdMutex<BTreeMap<String, RuleAggregate>>,
    total_upload: AtomicU64,
    total_download: AtomicU64,
    total_connections: AtomicU64,
    failed_connections: AtomicU64,
    rate: StdMutex<RateSample>,
    process_lookup: Arc<dyn ProcessLookup>,
}

impl ConnectionTracker {
    pub fn new(process_lookup: Arc<dyn ProcessLookup>) -> Arc<Self> {
        Arc::new(Self {
            next_id: AtomicU64::new(1),
            entries: StdMutex::new(BTreeMap::new()),
            failures: StdMutex::new(VecDeque::new()),
            rule_stats: StdMutex::new(BTreeMap::new()),
            total_upload: AtomicU64::new(0),
            total_download: AtomicU64::new(0),
            total_connections: AtomicU64::new(0),
            failed_connections: AtomicU64::new(0),
            rate: StdMutex::new(RateSample {
                at: Instant::now(),
                upload: 0,
                download: 0,
                upload_rate: 0,
                download_rate: 0,
            }),
            process_lookup,
        })
    }

    pub fn begin(self: &Arc<Self>, meta: ConnectionMeta) -> ConnectionHandle {
        self.begin_with_ingress(meta, IngressTag::mixed())
    }

    pub fn begin_with_ingress(
        self: &Arc<Self>,
        meta: ConnectionMeta,
        ingress: IngressTag,
    ) -> ConnectionHandle {
        let id = self.next_id.fetch_add(1, Ordering::SeqCst);
        let now = now_ms();
        let entry = Arc::new(Entry {
            id,
            protocol: meta.protocol,
            target: meta.target,
            source: meta.source,
            cancel: CancellationToken::new(),
            cancel_reason: AtomicU8::new(0),
            upload: AtomicU64::new(0),
            download: AtomicU64::new(0),
            state: StdMutex::new(EntryState {
                status: ConnectionStatus::Connecting,
                ingress,
                rule: None,
                outbound: None,
                resolved_ips: Vec::new(),
                app_name: None,
                process_name: None,
                process_pid: None,
                executable_path: None,
                started_at_ms: now,
                updated_at_ms: now,
                ended_at_ms: None,
                detail: None,
                failure: None,
                rule_counted: false,
                finished: false,
                domain: None,
                domain_evidence: None,
                dns_path: None,
            }),
        });
        self.entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(id, entry.clone());
        self.total_connections.fetch_add(1, Ordering::Relaxed);
        let handle = ConnectionHandle {
            entry,
            tracker: self.clone(),
        };
        let lookup = self.process_lookup.clone();
        let async_handle = handle.clone();
        tokio::spawn(async move {
            if let Some(process) = lookup.lookup(meta.source).await {
                async_handle.set_app_name(process.app_label.as_deref().unwrap_or(&process.name));
                async_handle.set_process_identity(
                    Some(&process.name),
                    Some(process.pid),
                    process.executable_path.as_deref(),
                );
            }
        });
        handle
    }

    pub fn disconnect(&self, id: u64) -> bool {
        let entry = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get(&id)
            .cloned();
        let Some(entry) = entry else {
            return false;
        };
        let state = entry
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if !state.status.is_active() || state.finished || entry.cancel.is_cancelled() {
            return false;
        }
        drop(state);
        entry
            .cancel_reason
            .store(CANCEL_REASON_USER, Ordering::SeqCst);
        entry.cancel.cancel();
        true
    }

    pub fn snapshot(&self) -> ConnectionSnapshot {
        let now = now_ms();
        let entries = {
            let entries = self
                .entries
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            entries.values().cloned().collect::<Vec<_>>()
        };
        let mut connections: Vec<ConnectionView> = entries
            .iter()
            .map(|entry| connection_view(entry, now))
            .collect();
        connections.sort_by(|left, right| {
            right
                .status
                .is_active()
                .cmp(&left.status.is_active())
                .then_with(|| right.started_at_ms.cmp(&left.started_at_ms))
                .then_with(|| right.id.cmp(&left.id))
        });
        let failures = self
            .failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .rev()
            .cloned()
            .collect();
        ConnectionSnapshot {
            stats: self.stats(&connections),
            connections,
            failures,
            sampled_at_ms: now,
            limitations: vec![
                "连接与流量只统计经 MeshVia 本地代理入口实际转发的数据；未接管的应用直连不计入。"
                    .to_owned(),
                "应用名由 macOS lsof/ps 尽力识别；无法识别时显示为空。".to_owned(),
                "HTTPS 无法看到 HTTP 请求内容，按目标、连接和字节展示，不虚构请求明细。".to_owned(),
            ],
        }
    }

    pub fn rule_hits(&self) -> BTreeMap<String, RuleHitView> {
        self.rule_stats
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .iter()
            .map(|(id, aggregate)| {
                (
                    id.clone(),
                    RuleHitView {
                        hits: aggregate.hits,
                    },
                )
            })
            .collect()
    }

    fn stats(&self, connections: &[ConnectionView]) -> ConnectionStats {
        let upload = self.total_upload.load(Ordering::Relaxed);
        let download = self.total_download.load(Ordering::Relaxed);
        let mut rate = self
            .rate
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let elapsed = rate.at.elapsed();
        if elapsed >= std::time::Duration::from_millis(250) {
            let divisor = elapsed.as_millis().max(1) as u64;
            rate.upload_rate = upload.saturating_sub(rate.upload).saturating_mul(1000) / divisor;
            rate.download_rate =
                download.saturating_sub(rate.download).saturating_mul(1000) / divisor;
            rate.at = Instant::now();
            rate.upload = upload;
            rate.download = download;
        }
        ConnectionStats {
            active: connections
                .iter()
                .filter(|connection| connection.status.is_active())
                .count() as u64,
            total_connections: self.total_connections.load(Ordering::Relaxed),
            failed_connections: self.failed_connections.load(Ordering::Relaxed),
            upload_bytes: upload,
            download_bytes: download,
            upload_bytes_per_sec: rate.upload_rate,
            download_bytes_per_sec: rate.download_rate,
        }
    }

    fn push_failure(&self, view: ConnectionFailureView) {
        let mut failures = self
            .failures
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        failures.push_back(view);
        while failures.len() > MAX_RECENT_FAILURES {
            failures.pop_front();
        }
    }

    fn enforce_retention(&self) {
        let mut entries = self
            .entries
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if entries.len() <= MAX_RETAINED_CONNECTIONS {
            return;
        }
        let mut finished: Vec<(u64, u64)> = entries
            .iter()
            .filter_map(|(id, entry)| {
                let state = entry
                    .state
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                (!state.status.is_active() && state.finished)
                    .then_some((*id, state.ended_at_ms.unwrap_or(state.started_at_ms)))
            })
            .collect();
        finished.sort_by_key(|(_, ended)| *ended);
        let remove = entries.len().saturating_sub(MAX_RETAINED_CONNECTIONS);
        for (id, _) in finished.into_iter().take(remove) {
            entries.remove(&id);
        }
    }
}

const CANCEL_REASON_USER: u8 = 1;

#[derive(Clone)]
pub struct ConnectionHandle {
    entry: Arc<Entry>,
    tracker: Arc<ConnectionTracker>,
}

impl ConnectionHandle {
    pub fn id(&self) -> u64 {
        self.entry.id
    }

    pub fn cancel_token(&self) -> CancellationToken {
        self.entry.cancel.clone()
    }

    /// True only when the user asked the connections page to close this
    /// connection. A server shutdown or dropped handler is not user intent.
    pub fn cancelled_by_user(&self) -> bool {
        self.entry.cancel_reason.load(Ordering::SeqCst) == CANCEL_REASON_USER
    }

    pub fn add_upload(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        self.entry.upload.fetch_add(bytes, Ordering::Relaxed);
        self.tracker
            .total_upload
            .fetch_add(bytes, Ordering::Relaxed);
        self.touch();
    }

    pub fn add_download(&self, bytes: u64) {
        if bytes == 0 {
            return;
        }
        self.entry.download.fetch_add(bytes, Ordering::Relaxed);
        self.tracker
            .total_download
            .fetch_add(bytes, Ordering::Relaxed);
        self.touch();
    }

    pub fn set_route(&self, rule: RuleRef, outbound: OutboundRef) {
        let mut state = self
            .entry
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.finished {
            return;
        }
        if !state.rule_counted {
            let mut stats = self
                .tracker
                .rule_stats
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let aggregate = stats.entry(rule.id.clone()).or_default();
            aggregate.label = rule.label.clone();
            aggregate.hits = aggregate.hits.saturating_add(1);
            state.rule_counted = true;
        }
        state.rule = Some(rule);
        state.outbound = Some(outbound);
        state.updated_at_ms = now_ms();
    }

    /// Attach display-safe domain attribution and DNS handling evidence.
    pub fn set_domain_evidence(
        &self,
        domain: Option<&str>,
        evidence: Option<&str>,
        dns_path: Option<&str>,
    ) {
        let sanitize = |value: &str, max: usize| {
            let trimmed = value.trim();
            (!trimmed.is_empty() && trimmed.len() <= max && !trimmed.chars().any(char::is_control))
                .then(|| trimmed.to_owned())
        };
        let mut state = self
            .entry
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.finished {
            return;
        }
        if let Some(domain) = domain.and_then(|value| sanitize(value, 253)) {
            state.domain = Some(domain);
        }
        if let Some(evidence) = evidence.and_then(|value| sanitize(value, 64)) {
            state.domain_evidence = Some(evidence);
        }
        if let Some(path) = dns_path.and_then(|value| sanitize(value, 64)) {
            state.dns_path = Some(path);
        }
        state.updated_at_ms = now_ms();
    }

    pub fn set_detail(&self, detail: &str) {
        let trimmed = detail.trim();
        if trimmed.is_empty() || trimmed.len() > 512 || trimmed.chars().any(char::is_control) {
            return;
        }
        let mut state = self
            .entry
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.finished || state.detail.is_some() {
            return;
        }
        state.detail = Some(trimmed.to_owned());
        state.updated_at_ms = now_ms();
    }

    pub fn set_resolved(&self, ips: &[std::net::IpAddr]) {
        let mut state = self
            .entry
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.finished {
            return;
        }
        state.resolved_ips = ips.iter().map(ToString::to_string).collect();
        state.updated_at_ms = now_ms();
    }

    pub fn set_app_name(&self, name: &str) {
        let name = name.trim();
        if name.is_empty() || name.chars().count() > 128 || name.chars().any(char::is_control) {
            return;
        }
        let mut state = self
            .entry
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.finished || state.app_name.is_some() {
            return;
        }
        state.app_name = Some(name.to_owned());
        state.updated_at_ms = now_ms();
    }

    /// Attach display-only process attribution learned from the kernel
    /// (transparent flows) or the local process lookup (explicit inbounds).
    /// It never participates in policy decisions.
    pub fn set_process_identity(
        &self,
        process_name: Option<&str>,
        process_pid: Option<u32>,
        executable_path: Option<&str>,
    ) {
        let sanitize_text = |value: &str, max: usize| {
            let trimmed = value.trim();
            (!trimmed.is_empty() && trimmed.len() <= max && !trimmed.chars().any(char::is_control))
                .then(|| trimmed.to_owned())
        };
        let mut state = self
            .entry
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.finished {
            return;
        }
        if let Some(name) = process_name.and_then(|value| sanitize_text(value, 128)) {
            state.process_name = Some(name);
        }
        if let Some(pid) = process_pid.filter(|pid| *pid != 0) {
            state.process_pid = Some(pid);
        }
        if let Some(path) = executable_path
            .and_then(|value| sanitize_text(value, 512))
            .filter(|path| path.starts_with('/') && !path.contains(".."))
        {
            state.executable_path = Some(path);
        }
    }

    pub fn mark_active(&self) {
        let mut state = self
            .entry
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if state.finished || state.status != ConnectionStatus::Connecting {
            return;
        }
        state.status = ConnectionStatus::Active;
        state.updated_at_ms = now_ms();
    }

    /// Record a failed or rejected connection and finish it. Calling this more
    /// than once is harmless; the first outcome is authoritative.
    pub fn finish_failed(&self, status: ConnectionStatus, failure: ConnectionFailure) {
        debug_assert!(matches!(
            status,
            ConnectionStatus::Failed | ConnectionStatus::Rejected
        ));
        self.finish(status, Some(failure), None);
    }

    pub fn finish_closed(&self, detail: Option<String>) {
        self.finish(ConnectionStatus::Closed, None, detail);
    }

    fn finish(
        &self,
        status: ConnectionStatus,
        failure: Option<ConnectionFailure>,
        detail: Option<String>,
    ) {
        let now = now_ms();
        let failure_view = {
            let mut state = self
                .entry
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if state.finished {
                return;
            }
            state.finished = true;
            state.status = status;
            state.ended_at_ms = Some(now);
            state.updated_at_ms = now;
            state.failure = failure.clone();
            state.detail = detail
                .clone()
                .or_else(|| failure.as_ref().and_then(|value| value.message.clone()));
            if matches!(
                status,
                ConnectionStatus::Failed | ConnectionStatus::Rejected
            ) {
                self.tracker
                    .failed_connections
                    .fetch_add(1, Ordering::Relaxed);
                Some(ConnectionFailureView {
                    id: self.entry.id,
                    at_ms: now,
                    protocol: self.entry.protocol,
                    target_host: self.entry.target.host.clone(),
                    target_port: self.entry.target.port,
                    app_name: state.app_name.clone(),
                    ingress: state.ingress.ingress.clone(),
                    rule_label: state.rule.as_ref().map(|rule| rule.label.clone()),
                    outbound_label: state
                        .outbound
                        .as_ref()
                        .map(|outbound| outbound.label.clone()),
                    category: failure
                        .as_ref()
                        .map(|value| value.category)
                        .unwrap_or(FailureCategory::Internal),
                    code: failure.as_ref().and_then(|value| value.code.clone()),
                    message: failure
                        .as_ref()
                        .and_then(|value| value.message.clone())
                        .or(detail),
                })
            } else {
                None
            }
        };
        if let Some(view) = failure_view {
            self.tracker.push_failure(view);
        }
        self.tracker.enforce_retention();
    }

    fn touch(&self) {
        if let Ok(mut state) = self.entry.state.lock() {
            if !state.finished {
                state.updated_at_ms = now_ms();
            }
        }
    }
}

fn connection_view(entry: &Entry, now: u64) -> ConnectionView {
    let state = entry
        .state
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner());
    let ended_at_ms = state.ended_at_ms;
    ConnectionView {
        id: entry.id,
        status: state.status,
        protocol: entry.protocol,
        network: entry.protocol.network(),
        target_host: entry.target.host.clone(),
        target_port: entry.target.port,
        domain: state.domain.clone(),
        domain_evidence: state.domain_evidence.clone(),
        dns_path: state.dns_path.clone(),
        resolved_ips: state.resolved_ips.clone(),
        source_ip: entry.source.ip().to_string(),
        source_port: entry.source.port(),
        app_name: state.app_name.clone(),
        process_name: state.process_name.clone(),
        process_pid: state.process_pid,
        executable_path: state.executable_path.clone(),
        ingress: state.ingress.ingress.clone(),
        app_policy_id: state.ingress.app_policy_id.clone(),
        app_policy_label: state.ingress.app_label.clone(),
        app_key: state.ingress.app_key.clone(),
        rule_id: state.rule.as_ref().map(|rule| rule.id.clone()),
        rule_label: state.rule.as_ref().map(|rule| rule.label.clone()),
        outbound_id: state.outbound.as_ref().map(|outbound| outbound.id.clone()),
        outbound_label: state
            .outbound
            .as_ref()
            .map(|outbound| outbound.label.clone()),
        outbound_kind: state
            .outbound
            .as_ref()
            .map(|outbound| outbound.kind.clone()),
        upload_bytes: entry.upload.load(Ordering::Relaxed),
        download_bytes: entry.download.load(Ordering::Relaxed),
        started_at_ms: state.started_at_ms,
        updated_at_ms: state.updated_at_ms,
        ended_at_ms,
        duration_ms: ended_at_ms
            .unwrap_or(now)
            .saturating_sub(state.started_at_ms),
        detail: state.detail.clone(),
        failure: state.failure.clone(),
        disconnectable: state.status.is_active() && !state.finished && !entry.cancel.is_cancelled(),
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
    use std::time::Duration;

    fn meta(port: u16) -> ConnectionMeta {
        ConnectionMeta {
            protocol: ConnectionProtocol::HttpConnect,
            target: ProxyTarget::new("example.com", port).unwrap(),
            source: "127.0.0.1:54321".parse().unwrap(),
        }
    }

    fn rule(id: &str) -> RuleRef {
        RuleRef {
            id: id.to_owned(),
            label: "DOMAIN-SUFFIX example.com".to_owned(),
        }
    }

    fn outbound() -> OutboundRef {
        OutboundRef {
            id: "ob_test".to_owned(),
            label: "节点 A".to_owned(),
            kind: "http_connect".to_owned(),
        }
    }

    #[tokio::test]
    async fn bytes_are_counted_live_and_after_close() {
        let tracker = ConnectionTracker::new(Arc::new(NoProcessLookup));
        let handle = tracker.begin(meta(443));
        handle.set_route(rule("r1"), outbound());
        handle.mark_active();
        handle.add_upload(1024);
        handle.add_download(2048);

        let snapshot = tracker.snapshot();
        assert_eq!(snapshot.stats.active, 1);
        assert_eq!(snapshot.stats.upload_bytes, 1024);
        assert_eq!(snapshot.stats.download_bytes, 2048);
        let connection = &snapshot.connections[0];
        assert_eq!(connection.status, ConnectionStatus::Active);
        assert_eq!(connection.rule_id.as_deref(), Some("r1"));
        assert_eq!(connection.outbound_label.as_deref(), Some("节点 A"));
        assert_eq!(connection.upload_bytes, 1024);
        assert_eq!(connection.download_bytes, 2048);
        assert!(connection.disconnectable);

        handle.finish_closed(None);
        let snapshot = tracker.snapshot();
        assert_eq!(snapshot.stats.active, 0);
        assert_eq!(snapshot.connections[0].status, ConnectionStatus::Closed);
        assert!(!snapshot.connections[0].disconnectable);
        assert_eq!(snapshot.connections[0].upload_bytes, 1024);
        assert_eq!(tracker.rule_hits()["r1"].hits, 1);
    }

    #[tokio::test]
    async fn failures_are_typed_and_bounded() {
        let tracker = ConnectionTracker::new(Arc::new(NoProcessLookup));
        for index in 0..(MAX_RECENT_FAILURES + 7) {
            let handle = tracker.begin(meta(1000 + index as u16));
            handle.set_route(rule("r1"), outbound());
            handle.finish_failed(
                ConnectionStatus::Failed,
                ConnectionFailure::from_message(
                    FailureCategory::ProxyAuthentication,
                    "bad password",
                ),
            );
        }
        let snapshot = tracker.snapshot();
        assert_eq!(snapshot.failures.len(), MAX_RECENT_FAILURES);
        assert_eq!(
            snapshot.failures[0].category,
            FailureCategory::ProxyAuthentication
        );
        assert_eq!(
            snapshot.stats.failed_connections,
            (MAX_RECENT_FAILURES + 7) as u64
        );
        assert_eq!(
            snapshot.stats.total_connections,
            (MAX_RECENT_FAILURES + 7) as u64
        );
    }

    #[tokio::test]
    async fn rule_hits_count_once_even_if_route_is_updated() {
        let tracker = ConnectionTracker::new(Arc::new(NoProcessLookup));
        let handle = tracker.begin(meta(443));
        handle.set_route(rule("r1"), outbound());
        handle.set_route(rule("r1"), outbound());
        assert_eq!(tracker.rule_hits()["r1"].hits, 1);
    }

    #[tokio::test]
    async fn disconnect_only_cancels_a_live_connection_and_marks_user_reason() {
        let tracker = ConnectionTracker::new(Arc::new(NoProcessLookup));
        let handle = tracker.begin(meta(443));
        assert!(tracker.disconnect(handle.id()));
        assert!(handle.cancel_token().is_cancelled());
        assert!(handle.cancelled_by_user());
        assert!(!tracker.disconnect(handle.id()));

        let finished = tracker.begin(meta(444));
        finished.finish_closed(None);
        assert!(!tracker.disconnect(finished.id()));
    }

    #[tokio::test]
    async fn app_name_is_filled_by_the_best_effort_lookup() {
        struct StaticLookup;
        #[async_trait]
        impl ProcessLookup for StaticLookup {
            async fn lookup(&self, _source: SocketAddr) -> Option<LocalProcess> {
                Some(LocalProcess {
                    pid: 501,
                    name: "Safari".to_owned(),
                    app_label: Some("Safari".to_owned()),
                    executable_path: Some(
                        "/Applications/Safari.app/Contents/MacOS/Safari".to_owned(),
                    ),
                })
            }
        }
        let tracker = ConnectionTracker::new(Arc::new(StaticLookup));
        let handle = tracker.begin(meta(443));
        for _ in 0..20 {
            if tracker.snapshot().connections[0].app_name.is_some() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        let snapshot = tracker.snapshot();
        assert_eq!(snapshot.connections[0].app_name.as_deref(), Some("Safari"));
        assert_eq!(
            snapshot.connections[0].process_name.as_deref(),
            Some("Safari")
        );
        assert_eq!(snapshot.connections[0].process_pid, Some(501));
        handle.finish_closed(None);
    }

    #[tokio::test]
    async fn closed_entries_are_evicted_but_active_ones_are_kept() {
        let tracker = ConnectionTracker::new(Arc::new(NoProcessLookup));
        let keeper = tracker.begin(meta(443));
        keeper.mark_active();
        for index in 0..(MAX_RETAINED_CONNECTIONS + 20) {
            let handle = tracker.begin(meta(2000 + index as u16));
            handle.finish_closed(None);
        }
        let snapshot = tracker.snapshot();
        assert!(snapshot.connections.len() <= MAX_RETAINED_CONNECTIONS);
        assert!(snapshot
            .connections
            .iter()
            .any(|connection| connection.id == keeper.id() && connection.status.is_active()));
    }
}
