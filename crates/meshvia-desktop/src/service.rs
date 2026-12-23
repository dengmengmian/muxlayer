//! Desktop service: the single owner of identity, configuration, controller
//! membership and the active session.
//!
//! Every fallible action returns a typed `MeshError`; states are explicit. No
//! method turns "no error" into "connected", and no operation depends on
//! reading natural-language output.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex as StdMutex, Weak};
use std::time::Duration;

use meshvia_connect::control::{
    ControllerClient, InviteCode, MemberInfo, PendingJoinInfo, SharePurpose, ShareService,
};
use meshvia_connect::control_plane::ControlPlaneNetworkPolicy;
use meshvia_connect::identity::DeviceId;
use meshvia_connect::wire::now_ms;
use meshvia_gateway::connections::ConnectionSnapshot;
use meshvia_gateway::policy::{GatewayMode, GatewayRuleConfig, GatewayRuleKind, RuleTarget};
use meshvia_gateway::proxy::{ProxyCredentials, ProxyTarget};
use meshvia_gateway::runtime::{
    GatewayConfig, GatewayOptions, GatewayOutboundConfig, GatewayOutboundKind, GatewayProbe,
    GatewayRuntime, GatewaySubscriptionConfig, GatewayView, SecretResolver,
};
use meshvia_gateway::shadowsocks::ShadowsocksClient;
use meshvia_gateway::snapshot::ProxyEndpoint;
use meshvia_gateway::subscription::{
    self, ParsedNode, ParsedSubscription, SubscriptionNodeKind, UnsupportedSubscriptionNode,
};
use meshvia_types::{ErrorCode, MeshError, NetworkId};
use serde::Serialize;
use sha2::{Digest, Sha256};
use tokio::sync::Mutex;
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use crate::access::AccessPolicy;
use crate::config::{
    config_path, default_state_dir, DesktopConfig, InboundRemotePolicy, JoinedNetwork,
    PersonalPairing, RemoteService, TrustChange,
};
use crate::discovery::{Discovery, DiscoveryView};
use crate::exit_node::ExitSessionRuntime;
use crate::exit_platform::ExitPlatformClient;
use crate::gateway::{default_probe_target, GatewaySecrets};
use crate::identity::{IdentityHandle, IdentitySummary};
use crate::overlay::assign_overlay;
use crate::processes::{ProcessKillResult, ProcessSnapshot};
use crate::proxy_watch::{GatewayDiscoveryView, ProxyWatcher};
use crate::remote::{RemoteAccess, DEFAULT_GRANT_TTL};
use crate::sftp::{RemoteListing, SftpManager, Transfer};
use crate::ssh::{RemoteTerminalSession, SshError, SshErrorKind, SshManager, TerminalSession};
use crate::ssh_alias::{SshAliasConfig, SshAliasEntry};
use crate::supervisor::{
    accept_inbound, establish_initiator, establish_responder, select_inbound_offer, select_offer,
    spawn_initiator, EstablishedSession, InboundOutcome, SessionContext, SessionState, SessionView,
    SharedStatus,
};
use crate::system_proxy::{SystemProxyManager, SystemProxyRestoreOutcome, SystemProxyStatus};
use crate::tun_broker::{HelperClient, HelperStatus};

async fn tcp_probe(address: std::net::IpAddr, port: u16) -> bool {
    tcp_probe_timeout(address, port, Duration::from_secs(5)).await
}

async fn tcp_probe_timeout(address: std::net::IpAddr, port: u16, timeout: Duration) -> bool {
    matches!(
        tokio::time::timeout(timeout, tokio::net::TcpStream::connect((address, port)),).await,
        Ok(Ok(_))
    )
}

/// A typeable fixed share code: 12 characters from an unambiguous 32-symbol
/// alphabet, displayed as three groups. It is a bearer identifier, so the
/// controller stores only its SHA-256.
fn generate_share_code() -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";
    let mut bytes = [0u8; 12];
    getrandom::fill(&mut bytes).expect("OS randomness");
    let code: String = bytes
        .iter()
        .map(|byte| ALPHABET[*byte as usize % ALPHABET.len()] as char)
        .collect();
    format!("{}-{}-{}", &code[..4], &code[4..8], &code[8..])
}

fn normalize_share_code_input(code: &str) -> Result<String, MeshError> {
    let normalized: String = code
        .chars()
        .filter(|character| !character.is_whitespace() && *character != '-')
        .flat_map(char::to_uppercase)
        .collect();
    if normalized.len() < 8
        || normalized.len() > 32
        || !normalized
            .chars()
            .all(|character| character.is_ascii_alphanumeric())
    {
        return Err(MeshError::with_context(
            ErrorCode::PairingInviteInvalid,
            "share code must be 8..=32 letters or digits",
        ));
    }
    Ok(normalized)
}

fn share_code_hash(normalized: &str) -> String {
    hex::encode(Sha256::digest(normalized.as_bytes()))
}

/// Pick the pending personal request that the currently displayed code may
/// auto-approve. Requests older than the current code are left pending: they
/// were created with a rotated code and must go through explicit approval.
fn latest_personal_request_after(
    pending: &[PendingShareView],
    code_created_at_ms: u64,
) -> Option<&PendingShareView> {
    pending
        .iter()
        .filter(|request| request.purpose == SharePurpose::Personal)
        .filter(|request| code_created_at_ms == 0 || request.requested_at_ms >= code_created_at_ms)
        .max_by_key(|request| request.requested_at_ms)
}

fn parse_probe_target(value: &str) -> Result<ProxyTarget, MeshError> {
    let value = value.trim();
    if let Some(rest) = value.strip_prefix('[') {
        let (host, tail) = rest.split_once(']').ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "probe target IPv6 is invalid",
            )
        })?;
        let port = tail
            .strip_prefix(':')
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "probe target port is missing",
                )
            })?
            .parse::<u16>()
            .map_err(|_| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "probe target port is invalid",
                )
            })?;
        return ProxyTarget::new(host, port);
    }
    let (host, port) = value.rsplit_once(':').ok_or_else(|| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "probe target must be HOST:PORT",
        )
    })?;
    let port = port.parse::<u16>().map_err(|_| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "probe target port is invalid",
        )
    })?;
    ProxyTarget::new(host, port)
}

const DIRECTORY_TTL: Duration = Duration::from_secs(5);
const BACKGROUND_TICK: Duration = Duration::from_secs(2);
/// Proxy observation is deliberately slower than session state. A stable
/// fingerprint on two consecutive ticks is required before probing.
const PROXY_WATCH_TICK: Duration = Duration::from_secs(3);
/// Exit-time budgets. Handing the system proxy back must finish before the
/// listener disappears, so it gets the larger share of the eight seconds the
/// application grants the whole pass.
const EXIT_PROXY_BUDGET: Duration = Duration::from_secs(6);
const EXIT_GATEWAY_BUDGET: Duration = Duration::from_secs(2);

/// What one process-exit cleanup pass actually did.
///
/// The pass runs exactly once per process no matter how many quit paths fire
/// (`Cmd+Q`, Dock "Quit", AppleScript `quit`, `app.exit()`), and later callers
/// receive this same report. It is also written next to the journal so the next
/// launch can explain a failure from real evidence.
#[derive(Debug, Clone, Serialize)]
pub struct ExitReport {
    pub proxy: Option<SystemProxyRestoreOutcome>,
    pub gateway_stopped: bool,
    pub timed_out: bool,
    pub detail: String,
}

impl ExitReport {
    fn timed_out() -> Self {
        Self {
            proxy: None,
            gateway_stopped: false,
            timed_out: true,
            detail: "退出清理未完成；系统代理恢复记录已保留。".to_owned(),
        }
    }
}

fn append_detail(detail: &mut String, extra: &str) {
    if detail.is_empty() {
        detail.push_str(extra);
    } else {
        detail.push(' ');
        detail.push_str(extra);
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct OutboundConflict {
    pub id: String,
    pub label: String,
    pub kind: String,
    pub endpoint: String,
    pub has_credentials: bool,
    /// A subscription owns this node, so updating it would be undone by the
    /// next refresh. The UI must warn instead of pretending it is a manual node.
    pub from_subscription: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct ControllerProbe {
    pub url: String,
    pub version: String,
    pub protocol: String,
    pub public_hex: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ControllerStatus {
    pub url: String,
    pub pinned_public_hex: String,
    pub fingerprint: String,
    pub error: Option<MeshError>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DeviceView {
    pub network_id: NetworkId,
    pub network_name: String,
    pub device_id: String,
    pub display_name: String,
    pub role: String,
    pub is_local: bool,
    /// True only while an authorized session with this device is connected.
    pub connected: bool,
    /// A persisted one-time trust decision for this network + identity key.
    pub trusted: bool,
    pub address_v4: Option<String>,
    pub address_v6: Option<String>,
    pub services: Vec<RemoteService>,
    /// True when this membership belongs to the local personal group.
    pub personal: bool,
    /// Fixed-code share direction/services, when this device is a shared
    /// contact. Empty for normal personal-group members.
    pub shared_direction: Option<crate::config::SharedDirection>,
    pub shared_services: Vec<ShareService>,
    /// One-click terminal readiness. The SSH profile is independent from the
    /// mesh trust record, but both are required before a terminal can open.
    pub ssh: SshProfileView,
}

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SshProfileState {
    NotConfigured,
    KeyMissing,
    HostKeyMissing,
    Ready,
}

#[derive(Debug, Clone, Serialize)]
pub struct SshProfileView {
    pub state: SshProfileState,
    pub configured: bool,
    pub username: Option<String>,
    pub alias: Option<String>,
    pub alias_include: bool,
    pub alias_installed: bool,
    pub alias_error: Option<String>,
    pub host_key_fingerprint: Option<String>,
    pub key_present: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SshRevokeOutcome {
    pub remote_key_removed: bool,
    pub warning: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct NetworkView {
    pub network_id: NetworkId,
    pub name: String,
    pub role: String,
    pub joined_at_ms: u64,
    pub members: Vec<DeviceView>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteGrantView {
    pub device_id: String,
    pub display_name: String,
    pub service: RemoteService,
    pub granted_at_ms: u64,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct DesktopSnapshot {
    pub identity: IdentitySummary,
    pub device_name: String,
    pub state_dir: String,
    pub config_path: String,
    pub controller: Option<ControllerStatus>,
    pub networks: Vec<NetworkView>,
    pub devices: Vec<DeviceView>,
    pub session: SessionView,
    pub discovery: DiscoveryView,
    pub onboarding_complete: bool,
    pub inbound_remote: InboundRemotePolicy,
    pub helper: HelperStatus,
    pub auto_connect: bool,
    pub stun_server: Option<String>,
    pub control_plane_proxy: ControlPlaneNetworkPolicy,
    pub remote_grants: Vec<RemoteGrantView>,
    pub personal_network_id: Option<String>,
    pub personal_pairing: Option<PersonalPairingView>,
    pub exit_provider_enabled: bool,
    pub exit_provider_full_tunnel: bool,
    pub refreshed_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct InviteView {
    pub network_id: NetworkId,
    pub code: String,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PersonalPairingView {
    pub network_id: NetworkId,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PersonalPairingCodeView {
    pub network_id: NetworkId,
    pub code: String,
    pub expires_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShareCodeView {
    pub configured: bool,
    pub code: Option<String>,
    pub created_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingShareView {
    pub request_id: String,
    pub requester_device_id: String,
    pub display_name: String,
    pub purpose: SharePurpose,
    pub requested_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShareView {
    pub configured: bool,
    pub code: Option<String>,
    pub created_at_ms: u64,
    pub pending: Vec<PendingShareView>,
    pub error: Option<MeshError>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShareProgressView {
    pub request_id: String,
    pub owner_device_id: String,
    pub owner_name: String,
    pub purpose: SharePurpose,
    pub status: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct ShareStatusView {
    pub request_id: String,
    pub status: String,
    pub purpose: SharePurpose,
    pub owner_name: String,
    pub network_id: Option<String>,
    pub services: Vec<ShareService>,
    pub reason: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct SharedDeviceView {
    pub network_id: String,
    pub device_id: String,
    pub display_name: String,
    pub direction: crate::config::SharedDirection,
    pub services: Vec<ShareService>,
    pub granted_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct JoinProgress {
    pub network_id: NetworkId,
    pub pending_id: String,
    pub status: String,
    pub network_name: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteServiceStatus {
    pub address: String,
    pub ssh_listening: bool,
    pub screen_sharing_listening: bool,
    pub checked_at_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct MembersView {
    pub network_id: NetworkId,
    pub name: String,
    pub role: String,
    pub epoch: u64,
    pub lease_ttl_ms: u64,
    pub members: Vec<DeviceView>,
    pub revoked: Vec<String>,
    pub server_time_ms: u64,
}

#[derive(Debug, Clone, Serialize)]
pub struct PendingJoinView {
    pub pending_id: String,
    pub device_id: String,
    pub display_name: String,
    pub requested_at_ms: u64,
}

struct SupervisorHandle {
    cancel: CancellationToken,
    task: tokio::task::JoinHandle<()>,
}

/// A finished task must not count as an active session owner. Both the idle
/// auto-connect path and the responder-accept path use this predicate; using
/// `Option::is_some` here used to keep a completed task "active" forever.
fn supervisor_busy(slot: &Option<SupervisorHandle>) -> bool {
    slot.as_ref()
        .is_some_and(|handle| !handle.task.is_finished())
}

#[derive(Default)]
struct Directory {
    members: BTreeMap<String, Vec<MemberInfo>>,
    refreshed_at_ms: u64,
    error: Option<MeshError>,
}

/// Structured, content-free session diagnostics. It records state/path/relay
/// transitions and counters so a long-session failure can be placed on a
/// timeline without logging terminal content, commands or packet payloads.
pub(crate) struct SessionDiag {
    file: StdMutex<Option<std::fs::File>>,
    started: std::time::Instant,
}

impl SessionDiag {
    fn open(state_dir: &Path) -> Self {
        let path = state_dir.join("session-diag.log");
        let file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .open(&path)
            .ok();
        #[cfg(unix)]
        if file.is_some() {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
        }
        Self {
            file: StdMutex::new(file),
            started: std::time::Instant::now(),
        }
    }

    pub(crate) fn note(&self, event: &str, fields: serde_json::Value) {
        use std::io::Write as _;
        let mut guard = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(file) = guard.as_mut() else {
            return;
        };
        let mut line = serde_json::json!({
            "t_ms": self.started.elapsed().as_millis() as u64,
            "event": event,
        });
        if let (Some(object), Some(extra)) = (line.as_object_mut(), fields.as_object()) {
            for (key, value) in extra {
                object.insert(key.clone(), value.clone());
            }
        }
        let _ = writeln!(file, "{line}");
    }
}

struct PendingSubscription {
    created_at_ms: u64,
    source_display: String,
    url: Option<Zeroizing<String>>,
    parsed: ParsedSubscription,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubscriptionNodePreview {
    pub label: String,
    pub kind: String,
    pub endpoint: ProxyEndpoint,
    pub method: Option<String>,
    pub has_credentials: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubscriptionPreview {
    pub preview_id: String,
    pub source: String,
    pub format: String,
    pub nodes: Vec<SubscriptionNodePreview>,
    pub unsupported: Vec<UnsupportedSubscriptionNode>,
    pub bytes: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct SubscriptionApplyResult {
    pub view: GatewayView,
    pub valid: usize,
    pub unsupported: usize,
}

struct PreparedGatewayNode {
    config: GatewayOutboundConfig,
    secret: Option<(String, Zeroizing<String>)>,
}

fn prepare_parsed_node(
    node: &ParsedNode,
    label_override: Option<&str>,
    subscription_id: Option<String>,
    enabled: bool,
) -> Result<PreparedGatewayNode, MeshError> {
    let label = label_override
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .unwrap_or(&node.label)
        .to_owned();
    if label.chars().count() > 64 || label.chars().any(char::is_control) {
        return Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "节点名称必须为 1..=64 个字符",
        ));
    }
    let kind = match node.kind {
        SubscriptionNodeKind::HttpConnect => GatewayOutboundKind::HttpConnect,
        SubscriptionNodeKind::Socks5 => GatewayOutboundKind::Socks5,
        SubscriptionNodeKind::Shadowsocks => GatewayOutboundKind::Shadowsocks,
    };
    ProxyTarget::new(node.endpoint.host.as_str(), node.endpoint.port)?;
    let base = GatewayOutboundConfig {
        id: String::new(),
        label,
        kind,
        endpoint: node.endpoint.clone(),
        method: node.method.clone(),
        secret_reference: None,
        enabled,
        subscription_id,
        server_name: None,
        tls_insecure: false,
    };
    let id = base.derived_id()?.to_string();
    let secret = match kind {
        GatewayOutboundKind::Shadowsocks => {
            let method = node.method.as_deref().ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "Shadowsocks 节点缺少加密方式",
                )
            })?;
            if method.trim().is_empty() {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "Shadowsocks 节点缺少加密方式",
                ));
            }
            let password = node.password().ok_or_else(|| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "Shadowsocks 节点缺少密码")
            })?;
            Some((format!("gateway/{id}"), Zeroizing::new(password.to_owned())))
        }
        GatewayOutboundKind::HttpsProxy
        | GatewayOutboundKind::HttpConnect
        | GatewayOutboundKind::Socks5 => {
            if let Some(username) = node.username.as_deref() {
                let credentials = ProxyCredentials::new(
                    username.to_owned(),
                    node.password().unwrap_or_default().to_owned(),
                )?;
                Some((format!("gateway/{id}"), credentials.to_secret()))
            } else {
                if node.password().is_some_and(|password| !password.is_empty()) {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "代理密码缺少对应用户名",
                    ));
                }
                None
            }
        }
        GatewayOutboundKind::Trojan => {
            let password = node.password().ok_or_else(|| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "Trojan 节点缺少密码")
            })?;
            Some((format!("gateway/{id}"), Zeroizing::new(password.to_owned())))
        }
        GatewayOutboundKind::AnyTls => {
            let password = node.password().ok_or_else(|| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "AnyTLS 节点缺少密码")
            })?;
            Some((format!("gateway/{id}"), Zeroizing::new(password.to_owned())))
        }
    };
    Ok(PreparedGatewayNode {
        config: GatewayOutboundConfig {
            id,
            secret_reference: secret.as_ref().map(|(reference, _)| reference.clone()),
            ..base
        },
        secret,
    })
}

fn redact_subscription_url(url: &str) -> String {
    let Some((scheme, rest)) = url.split_once("://") else {
        return "订阅地址（已脱敏）".to_owned();
    };
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    let host = authority
        .rsplit_once('@')
        .map(|(_, host)| host)
        .unwrap_or(authority);
    format!("{scheme}://{host}/…")
}

/// Secret-store reference for the local HTTPS debugging CA private key. The
/// key never enters the configuration file; only this reference and the public
/// certificate do.
const HTTPS_DEBUG_CA_SECRET: &str = "gateway/https-debug-ca";

#[derive(Debug, Clone, Serialize)]
pub struct ModuleEntryView {
    pub id: String,
    pub name: String,
    pub enabled: bool,
    pub active: bool,
    pub hosts: Vec<String>,
    pub rules: usize,
    pub scripts: usize,
    pub unsupported: usize,
    pub external_resources: Vec<String>,
    pub effective: Vec<String>,
    pub preview_only: Vec<String>,
    pub rule_status: String,
    pub header_status: String,
    pub error: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModuleSetView {
    pub modules: Vec<ModuleEntryView>,
    pub active: usize,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModuleScriptPreviewView {
    pub name: String,
    pub stage: String,
    pub supported: bool,
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
pub struct ModuleUnsupportedView {
    pub line: usize,
    pub text: String,
    pub reason: String,
}

/// Preview of what a `.sgmodule` *would* do. Nothing here is executed.
#[derive(Debug, Clone, Serialize)]
pub struct ModulePreviewView {
    pub name: String,
    pub description: Option<String>,
    pub rule_lines: Vec<String>,
    pub requested_hosts: Vec<String>,
    pub unauthorized_hosts: Vec<String>,
    pub script_previews: Vec<ModuleScriptPreviewView>,
    pub external_resources: Vec<String>,
    pub unsupported: Vec<ModuleUnsupportedView>,
    pub effective: Vec<String>,
    pub preview_only: Vec<String>,
    pub rule_status: String,
    pub header_status: String,
    pub can_enable: bool,
    pub blockers: Vec<String>,
    pub warnings: Vec<String>,
}

pub struct DesktopService {
    pub(crate) state_dir: PathBuf,
    pub(crate) config_path: PathBuf,
    pub(crate) config: Mutex<DesktopConfig>,
    /// Synchronous ingress policy snapshot used by the session bridge.
    pub(crate) access: Arc<AccessPolicy>,
    pub(crate) identity: Arc<IdentityHandle>,
    pub(crate) helper: HelperClient,
    pub(crate) exit_platform: ExitPlatformClient,
    pub(crate) endpoint_resolver: Arc<meshvia_connect::endpoint_resolver::EndpointResolver>,
    pub(crate) exit_session: Mutex<Option<ExitSessionRuntime>>,
    /// Forwarding scope shared with the live session bridge. A full-tunnel
    /// Exit widens it without renegotiating the Mesh session.
    pub(crate) exit_forwarding: Arc<std::sync::RwLock<meshvia_core::ForwardingScope>>,
    /// Serializes user start/stop with automatic recovery. A late rebuild or
    /// a late renewal callback must not race a deliberate stop.
    pub(crate) exit_operation: tokio::sync::Mutex<()>,
    /// Invalidates network work that began before a user stop/revocation.
    pub(crate) exit_intent_epoch: std::sync::atomic::AtomicU64,
    pub(crate) exit_stopped_grants: std::sync::Mutex<std::collections::BTreeSet<String>>,
    pub(crate) status: SharedStatus,
    supervisor: Mutex<Option<SupervisorHandle>>,
    /// One replacement negotiation at a time; the token belongs to the
    /// candidate task, not to the active bridge.
    replacement: Mutex<Option<CancellationToken>>,
    /// Serializes offer→handshake negotiation across the retry supervisor,
    /// inbound accept and replacement candidates. One device must never have
    /// two offers in flight: the responder would accept one and treat the
    /// other as a replacement trigger while the new session is healthy.
    negotiation: Arc<tokio::sync::Mutex<()>>,
    /// Earliest time for the next replacement negotiation (bounded probing).
    replacement_next_ms: AtomicU64,
    /// Last replacement decision reason, so a long block is recorded once
    /// instead of on every two-second tick.
    last_replacement_gate: StdMutex<Option<String>>,
    directory: StdMutex<Directory>,
    pub(crate) controller_error: StdMutex<Option<MeshError>>,
    pub(crate) shutdown: CancellationToken,
    pub(crate) active_cancel_slot: Mutex<Option<CancellationToken>>,
    /// Offers at or below this signed expiry have already failed a responder
    /// attempt. The service skips them and accepts the next fresh offer
    /// instead of retrying a handshake the initiator has already abandoned.
    min_offer_expiry_ms: AtomicU64,
    /// Throttles the dual-initiation election poll. The controller rate-limits
    /// each device, so this must not run on every 2 s background tick.
    last_yield_check_ms: AtomicU64,
    discovery: StdMutex<Option<Arc<Discovery>>>,
    pub(crate) ssh: Arc<SshManager>,
    pub(crate) ssh_alias: Option<SshAliasConfig>,
    ssh_alias_error: StdMutex<Option<String>>,
    pub(crate) sftp: Arc<SftpManager>,
    pub(crate) gateway: Arc<GatewayRuntime>,
    pub(crate) gateway_secrets: Arc<GatewaySecrets>,
    pub(crate) proxy_watch: Arc<ProxyWatcher>,
    pub(crate) system_proxy: Arc<SystemProxyManager>,
    /// Holds the single exit-cleanup report. A second quit path awaits this
    /// instead of restoring the system proxy twice.
    exit_gate: tokio::sync::Mutex<Option<ExitReport>>,
    next_gateway_rule_seq: AtomicU64,
    next_gateway_subscription_seq: AtomicU64,
    /// Previews deliberately live only in memory: they contain parsed
    /// passwords, and a stale preview must not resurrect removed credentials.
    pending_subscriptions: StdMutex<BTreeMap<String, PendingSubscription>>,
    session_diag: Arc<SessionDiag>,
    last_session_diag: StdMutex<Option<String>>,
    /// Wall-clock gate for the periodic data-plane counter sample. The state
    /// snapshot is event-driven; a one-way outage changes no state field, so
    /// it needs its own time series.
    last_dataplane_diag_ms: AtomicU64,
    /// Throttles the standing Exit provider reconciliation. Advertisement
    /// refresh and provider activation touch the controller and helper, so
    /// they must not run on every two-second session tick.
    last_exit_provider_ms: AtomicU64,
    /// Throttles the owner-side personal pairing approval loop.
    last_personal_pairing_ms: AtomicU64,
}

impl DesktopService {
    pub async fn open(state_dir: impl Into<PathBuf>) -> Result<Arc<Self>, MeshError> {
        let allow_file_store = std::env::var("MESHVIA_DESKTOP_STORE").as_deref() == Ok("file");
        Self::open_with_options(state_dir, allow_file_store).await
    }

    pub async fn open_with_options(
        state_dir: impl Into<PathBuf>,
        allow_file_store: bool,
    ) -> Result<Arc<Self>, MeshError> {
        Self::open_with_exit_platform(state_dir, allow_file_store, ExitPlatformClient::from_env())
            .await
    }

    pub(crate) async fn open_with_exit_platform(
        state_dir: impl Into<PathBuf>,
        allow_file_store: bool,
        exit_platform: ExitPlatformClient,
    ) -> Result<Arc<Self>, MeshError> {
        let state_dir = state_dir.into();
        std::fs::create_dir_all(&state_dir).map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("creating {} failed: {error}", state_dir.display()),
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&state_dir, std::fs::Permissions::from_mode(0o700));
        }
        let identity = Arc::new(IdentityHandle::open(&state_dir, allow_file_store).await?);
        let path = config_path(&state_dir);
        let fresh_config = !path.exists();
        let mut config = DesktopConfig::load(&path)?;
        if fresh_config {
            // A first install should show the Mac's own computer name, not a
            // generic placeholder. Existing configurations are never renamed
            // implicitly: an upgrade must preserve the user's chosen name.
            config.device_name = crate::config::computer_name();
            config.save(&path)?;
        }
        let access = Arc::new(AccessPolicy::from_config(&config));
        let shutdown = CancellationToken::new();
        let ssh = Arc::new(SshManager::new(&state_dir)?);
        let ssh_alias = SshAliasConfig::from_env(ssh.known_hosts_path());
        let sftp = Arc::new(SftpManager::new(ssh.clone()));
        let gateway_secrets = GatewaySecrets::open(&state_dir, allow_file_store)?;
        let gateway_secrets_for_runtime: Arc<dyn SecretResolver> = gateway_secrets.clone();
        let gateway = GatewayRuntime::new(gateway_secrets_for_runtime, GatewayOptions::default());
        let system_proxy = SystemProxyManager::new(state_dir.clone());
        let initial_gateway_config = config.gateway.clone();
        let initial_stopped_grants = config.exit_stopped_grants.clone();
        let service = Arc::new(Self {
            state_dir: state_dir.clone(),
            config_path: path,
            config: Mutex::new(config),
            access,
            identity,
            helper: HelperClient::from_env(),
            exit_platform,
            endpoint_resolver: Arc::new(
                meshvia_connect::endpoint_resolver::EndpointResolver::default(),
            ),
            exit_session: Mutex::new(None),
            exit_forwarding: Arc::new(std::sync::RwLock::new(
                meshvia_core::ForwardingScope::default(),
            )),
            exit_operation: tokio::sync::Mutex::new(()),
            exit_intent_epoch: std::sync::atomic::AtomicU64::new(0),
            exit_stopped_grants: std::sync::Mutex::new(initial_stopped_grants),
            status: SharedStatus::new(),
            supervisor: Mutex::new(None),
            replacement: Mutex::new(None),
            negotiation: Arc::new(tokio::sync::Mutex::new(())),
            replacement_next_ms: AtomicU64::new(0),
            last_replacement_gate: StdMutex::new(None),
            directory: StdMutex::new(Directory::default()),
            controller_error: StdMutex::new(None),
            shutdown,
            active_cancel_slot: Mutex::new(None),
            min_offer_expiry_ms: AtomicU64::new(0),
            last_yield_check_ms: AtomicU64::new(0),
            discovery: StdMutex::new(None),
            ssh,
            ssh_alias,
            ssh_alias_error: StdMutex::new(None),
            sftp,
            gateway,
            gateway_secrets,
            proxy_watch: ProxyWatcher::new(),
            system_proxy,
            exit_gate: tokio::sync::Mutex::new(None),
            next_gateway_rule_seq: AtomicU64::new(0),
            next_gateway_subscription_seq: AtomicU64::new(0),
            pending_subscriptions: StdMutex::new(BTreeMap::new()),
            session_diag: Arc::new(SessionDiag::open(&state_dir)),
            last_session_diag: StdMutex::new(None),
            last_dataplane_diag_ms: AtomicU64::new(0),
            last_exit_provider_ms: AtomicU64::new(0),
            last_personal_pairing_ms: AtomicU64::new(0),
        });
        service.spawn_background();
        // Restore user intent before returning the service. Doing this
        // synchronously prevents a late startup task from overwriting a user
        // action (for example, disabling the gateway immediately after launch).
        // A failure is visible through the runtime status and never marks the
        // gateway as running.
        let _ = service.gateway.apply(initial_gateway_config).await;
        // Restore the opt-in HTTPS debugging identity and imported modules.
        // Both are best-effort: a missing key or a module that no longer
        // activates disables itself instead of half-installing.
        service.restore_https_debug().await;
        service.restore_modules().await;
        // Restore a system proxy left behind by a crash before exposing the
        // service. This is best effort; a drift is reported in status and is
        // never overwritten automatically.
        service.system_proxy.recover();
        let initial = service.clone();
        tokio::spawn(async move {
            let _ = initial.refresh_directory().await;
        });
        Ok(service)
    }

    pub fn status_handle(&self) -> SharedStatus {
        self.status.clone()
    }

    pub fn default_dir() -> PathBuf {
        default_state_dir()
    }

    fn spawn_background(self: &Arc<Self>) {
        let weak: Weak<Self> = Arc::downgrade(self);
        let cancel = self.shutdown.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(BACKGROUND_TICK);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = ticker.tick() => {}
                }
                let Some(service) = weak.upgrade() else {
                    break;
                };
                service.background_tick().await;
            }
        });

        // Proxy discovery is a separate bounded loop. It may spend up to a few
        // seconds on real handshakes, so it must never delay session state or
        // controller work. The ticker skips missed ticks after sleep/wake.
        let weak: Weak<Self> = Arc::downgrade(self);
        let cancel = self.shutdown.clone();
        tokio::spawn(async move {
            let mut ticker = tokio::time::interval(PROXY_WATCH_TICK);
            ticker.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
            loop {
                tokio::select! {
                    _ = cancel.cancelled() => break,
                    _ = ticker.tick() => {}
                }
                let Some(service) = weak.upgrade() else {
                    break;
                };
                let config = service.config.lock().await.gateway.clone();
                let status = service.gateway.status().await;
                service
                    .proxy_watch
                    .tick(service.gateway.clone(), config, status.listen)
                    .await;
            }
        });
    }

    fn note_session_state(&self) {
        let view = self.status.get();
        let relay = view
            .relay_ticket
            .as_ref()
            .map(|ticket| format!("{:?}:{}", ticket.state, ticket.generation));
        // Authorization is a separate lifetime from the relay ticket and the
        // Noise session; record its own counters so a lease renewal or failure
        // can be placed on the dual-end timeline independently.
        let lease_updates = view.authorization.as_ref().map(|auth| auth.updates);
        let lease_failures = view
            .authorization
            .as_ref()
            .map(|auth| auth.renewal_failures);
        let lease_last_attempt = view
            .authorization
            .as_ref()
            .and_then(|auth| auth.last_attempt_kind.as_deref());
        let lease_error = view
            .authorization
            .as_ref()
            .and_then(|auth| auth.last_error.as_ref())
            .map(|error| error.code.name());
        let key = format!(
            "{:?}|{:?}|{:?}|{:?}|{:?}|{}|{}|{}|{:?}|{}|{:?}|{:?}|{:?}|{:?}|{}|{}|{}|{}|{}|{}|{}|{}",
            view.state,
            view.session_id,
            view.path,
            view.underlay,
            view.health,
            view.epoch,
            view.keepalive_timeouts,
            view.rekeys_completed,
            view.last_error.as_ref().map(|error| error.code.name()),
            relay.as_deref().unwrap_or("-"),
            lease_updates,
            lease_failures,
            lease_last_attempt,
            lease_error,
            view.direct_probe_sent,
            view.direct_probe_acked,
            view.direct_probe_unanswered,
            view.direct_probe_rejected_acks,
            view.direct_probe_send_failures,
            view.path_checks_received,
            view.path_checks_acked,
            view.peer_reflexive_learned,
        );
        {
            let mut last = self
                .last_session_diag
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if last.as_deref() == Some(key.as_str()) {
                return;
            }
            *last = Some(key);
        }
        let authorization = view.authorization.as_ref();
        let mut fields = serde_json::json!({
                "state": view.state,
                "role": view.role,
                "session_id": view.session_id,
                "path": view.path,
                "underlay": view.underlay,
                "health": view.health,
                "epoch": view.epoch,
                "generation": view.generation,
                "path_switches": view.path_switches,
                "direct_probes": view.direct_probes,
                "direct_probe_sent": view.direct_probe_sent,
                "direct_probe_acked": view.direct_probe_acked,
                "direct_probe_unanswered": view.direct_probe_unanswered,
                "direct_probe_send_failures": view.direct_probe_send_failures,
                "direct_probe_rejected_acks": view.direct_probe_rejected_acks,
                "last_direct_probe_targets": view.last_direct_probe_targets,
                "last_direct_probe_at_ms": view.last_direct_probe_at_ms,
                "direct_probe_ack_endpoint": view.direct_probe_ack_endpoint,
                "direct_candidates": view.direct_candidates,
                "path_checks_received": view.path_checks_received,
                "path_checks_acked": view.path_checks_acked,
                "path_checks_rejected": view.path_checks_rejected,
                "peer_reflexive_learned": view.peer_reflexive_learned,
                "keepalive_timeouts": view.keepalive_timeouts,
                "rekeys_completed": view.rekeys_completed,
                "rekey_failures": view.rekey_failures,
                "send_failures": view.send_failures,
                "relay": relay,
                "error": view.last_error.as_ref().map(|error| error.code.name()),
                "lease_epoch": authorization.map(|auth| auth.epoch),
                "lease_remaining_ms": authorization.map(|auth| auth.lease_remaining_ms),
                "lease_ttl_ms": authorization.map(|auth| auth.lease_ttl_ms),
                "lease_long_poll_budget_ms": authorization.map(|auth| auth.long_poll_budget_ms),
                "lease_updates": lease_updates,
                "lease_failures": lease_failures,
                "lease_last_attempt": lease_last_attempt,
                "lease_last_attempt_ms": authorization.map(|auth| auth.last_attempt_ms),
                "lease_next_renew_at_ms": authorization.map(|auth| auth.next_renew_at_ms),
                "clock_skew_ms": authorization.map(|auth| auth.clock_skew_ms),
                "lease_error": lease_error,
        });
        if let Some(object) = fields.as_object_mut() {
            let dataplane: [(&str, serde_json::Value); 30] = [
                ("keepalives_sent", view.keepalives_sent.into()),
                ("decrypt_failures", view.decrypt_failures.into()),
                ("replay_rejections", view.replay_rejections.into()),
                ("nonce_gap_packets", view.nonce_gap_packets.into()),
                ("last_rekey_duration_ms", view.last_rekey_duration_ms.into()),
                (
                    "last_rekey_completed_at_ms",
                    view.last_rekey_completed_at_ms.into(),
                ),
                ("invalid_frames", view.invalid_frames.into()),
                ("last_epoch_rejections", view.last_epoch_rejections.into()),
                ("inbound_blocked", view.inbound_blocked.into()),
                ("packet_sequence", view.packet_sequence.into()),
                ("bridge_tx_packets", view.bridge_tx_packets.into()),
                ("bridge_tx_bytes", view.bridge_tx_bytes.into()),
                ("bridge_rx_packets", view.bridge_rx_packets.into()),
                ("bridge_rx_bytes", view.bridge_rx_bytes.into()),
                ("packets_in", view.packets_in.into()),
                ("packets_out", view.packets_out.into()),
                ("bytes_in", view.bytes_in.into()),
                ("bytes_out", view.bytes_out.into()),
                ("packet_drops", view.packet_drops.into()),
                ("outbound_backpressure", view.outbound_backpressure.into()),
                ("session_tx_bytes", view.tx_bytes.into()),
                ("session_rx_bytes", view.rx_bytes.into()),
                ("path_generation", view.path_generation.into()),
                (
                    "last_path_switch_reason",
                    serde_json::to_value(view.last_path_switch_reason).unwrap_or_default(),
                ),
                (
                    "rtt_ms",
                    serde_json::to_value(view.rtt_ms).unwrap_or_default(),
                ),
                (
                    "endpoint",
                    serde_json::to_value(view.endpoint.clone()).unwrap_or_default(),
                ),
                (
                    "tun",
                    serde_json::to_value(view.tun.clone()).unwrap_or_default(),
                ),
                (
                    "peer_ipv4",
                    serde_json::to_value(view.peer_ipv4.clone()).unwrap_or_default(),
                ),
                (
                    "local_ipv4",
                    serde_json::to_value(view.local_ipv4.clone()).unwrap_or_default(),
                ),
                (
                    "mtu",
                    serde_json::Value::from(crate::supervisor::MTU as u64),
                ),
            ];
            for (key, value) in dataplane {
                object.insert(key.to_owned(), value);
            }
        }
        self.session_diag.note("session_state", fields);
    }

    /// Periodic, content-free data-plane sample. `session_state` only changes
    /// when a control field changes, so a one-way loss (packets leave this
    /// host but never arrive at the peer) would otherwise leave no trace in
    /// the diagnostic log until a counter happened to move a state field.
    fn note_dataplane_state(&self) {
        let now = now_ms();
        let last = self.last_dataplane_diag_ms.load(Ordering::Relaxed);
        if now.saturating_sub(last) < 5_000 {
            return;
        }
        let view = self.status.get();
        if !matches!(
            view.state,
            crate::supervisor::SessionState::Connected | crate::supervisor::SessionState::Degraded
        ) {
            return;
        }
        self.last_dataplane_diag_ms.store(now, Ordering::Relaxed);
        self.session_diag.note(
            "dataplane_state",
            serde_json::json!({
                "state": view.state,
                "health": view.health,
                "role": view.role,
                "session_id": view.session_id,
                "path": view.path,
                "underlay": view.underlay,
                "endpoint": view.endpoint,
                "tun": view.tun,
                "epoch": view.epoch,
                "path_generation": view.path_generation,
                "last_path_switch_reason": view.last_path_switch_reason,
                "rtt_ms": view.rtt_ms,
                "keepalive_timeouts": view.keepalive_timeouts,
                "keepalives_sent": view.keepalives_sent,
                "decrypt_failures": view.decrypt_failures,
                "replay_rejections": view.replay_rejections,
                "nonce_gap_packets": view.nonce_gap_packets,
                "invalid_frames": view.invalid_frames,
                "last_epoch_rejections": view.last_epoch_rejections,
                "send_failures": view.send_failures,
                "inbound_blocked": view.inbound_blocked,
                "packet_sequence": view.packet_sequence,
                "session_tx_bytes": view.tx_bytes,
                "session_rx_bytes": view.rx_bytes,
                "bridge_tx_packets": view.bridge_tx_packets,
                "bridge_tx_bytes": view.bridge_tx_bytes,
                "bridge_rx_packets": view.bridge_rx_packets,
                "bridge_rx_bytes": view.bridge_rx_bytes,
                "runtime_packets_in": view.packets_in,
                "runtime_packets_out": view.packets_out,
                "runtime_bytes_in": view.bytes_in,
                "runtime_bytes_out": view.bytes_out,
                "packet_drops": view.packet_drops,
                "outbound_backpressure": view.outbound_backpressure,
                "lease_remaining_ms": view.authorization.as_ref().map(|auth| auth.lease_remaining_ms),
                "lease_epoch": view.authorization.as_ref().map(|auth| auth.epoch),
                "lease_failures": view.authorization.as_ref().map(|auth| auth.renewal_failures),
            }),
        );
    }

    async fn background_tick(self: &Arc<Self>) {
        self.note_session_state();
        self.note_dataplane_state();
        // mDNS is started after the first snapshot rather than inside `open`:
        // the first multicast triggers the macOS Local Network prompt, and a
        // pending system prompt must not block identity or configuration
        // loading. Starting here keeps the UI responsive while the prompt is
        // shown.
        let discovery = {
            let mut slot = self
                .discovery
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if slot.is_none() {
                *slot = Some(Discovery::start(self.shutdown.clone()));
            }
            slot.clone()
        };
        if let Some(discovery) = discovery {
            let config = self.config.lock().await.clone();
            discovery.advertise(&config, &self.identity.identity());
        }
        if self.config.lock().await.controller.is_none() {
            return;
        }
        let stale = {
            let directory = self
                .directory
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            now_ms().saturating_sub(directory.refreshed_at_ms) >= DIRECTORY_TTL.as_millis() as u64
        };
        if stale {
            let _ = self.refresh_directory().await;
        }
        // Two peers can both be "desired initiators" at the same time (the
        // smaller device auto-connects while the larger device's user pressed
        // Connect). Neither side used to accept the other's offer, so both
        // retried forever. The smaller DeviceId owns initiation; a larger
        // device that sees a fresh offer from its smaller peer yields first.
        let _ = self.yield_to_smaller_peer().await;
        let status = self.status.get();
        if matches!(
            status.state,
            SessionState::Connected | SessionState::Degraded | SessionState::Reconnecting
        ) {
            // A recovering session must not block negotiation of its
            // replacement; the old bridge keeps running until the new
            // session's authenticated handshake succeeds. A responder also
            // checks while connected: a restarted peer's fresh offer is the
            // signal, and the old session is only retired after validation.
            match status.role.as_deref() {
                Some("initiator")
                    if matches!(
                        status.state,
                        SessionState::Degraded | SessionState::Reconnecting
                    ) =>
                {
                    self.maybe_replace_initiator().await
                }
                Some("initiator") => self.note_replacement_gate(
                    "initiator_connected",
                    serde_json::json!({"role": status.role, "state": status.state}),
                ),
                _ => self.maybe_replace_responder().await,
            }
        }
        // A committed replacement bridge can fail after the view is already
        // `failed`. The tick is the retry owner for a desired initiator: the
        // normal initiator supervisor no longer exists once the replacement
        // task took its slot, and the failed task awaits its own handle.
        if status.desired
            && matches!(status.state, SessionState::Failed)
            && status.role.as_deref() == Some("initiator")
        {
            if let (Some(network), Some(peer)) = (status.network, status.peer) {
                if !supervisor_busy(&*self.supervisor.lock().await) {
                    let peer_name = status.peer_name.clone().unwrap_or_default();
                    let _ = self.start_supervisor(network, peer, peer_name).await;
                }
            }
        }
        if !status.desired && matches!(status.state, SessionState::Idle | SessionState::Failed) {
            if let Err(error) = self.accept_once().await {
                *self
                    .controller_error
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error);
            }
        }
        self.auto_connect_if_idle().await;

        // The owner's app is the approver for its own one-time personal
        // pairing code. This keeps the second Mac's flow to one confirmation
        // without turning network membership into implicit trust.
        if self.config.lock().await.personal_pairing.is_some() {
            let now = now_ms();
            if now.saturating_sub(self.last_personal_pairing_ms.load(Ordering::Relaxed)) >= 3_000 {
                self.last_personal_pairing_ms.store(now, Ordering::Relaxed);
                self.process_personal_pairing().await;
            }
        }

        // Rebuild a stale Exit activation before the standing-provider sync
        // starts another one. Both paths are serialized by exit_operation.
        self.exit_reconcile().await;

        // Standing Exit provider intent. This is the single owner of
        // advertisement refresh and provider-side activation: the user opts in
        // once, and every later grant is served without another publish step.
        if self.config.lock().await.exit_provider_enabled {
            let now = now_ms();
            if now.saturating_sub(self.last_exit_provider_ms.load(Ordering::Relaxed)) >= 15_000 {
                self.last_exit_provider_ms.store(now, Ordering::Relaxed);
                let status = self.status.get();
                let networks = {
                    let config = self.config.lock().await;
                    config
                        .networks
                        .iter()
                        .filter(|network| {
                            network.personal
                                || status.network == Some(network.network_id)
                                || config.shared_access.iter().any(|access| {
                                    access.network_id == network.network_id
                                        && access.direction
                                            == crate::config::SharedDirection::GrantedByMe
                                        && access.services.contains(&ShareService::Exit)
                                })
                        })
                        .map(|network| network.network_id)
                        .collect::<Vec<_>>()
                };
                for network in networks {
                    let _ = self.exit_provider_sync(network).await;
                }
            }
        }
    }

    /// Deterministic initiation election for a pair of peers.
    ///
    /// When this device is the larger DeviceId and is still trying to
    /// initiate a session to a smaller peer, and that peer is offering us a
    /// fresh session, abandon our attempt and let the smaller peer be the
    /// initiator. This is the only case in which an in-flight initiator is
    /// stopped without a user action.
    async fn yield_to_smaller_peer(&self) -> bool {
        let status = self.status.get();
        if !status.desired
            || !matches!(
                status.state,
                SessionState::Connecting | SessionState::Reconnecting
            )
            || status.role.as_deref() != Some("initiator")
        {
            return false;
        }
        let (Some(network), Some(peer)) = (status.network, status.peer) else {
            return false;
        };
        let local = self.identity.identity().device_id();
        if peer > local {
            return false;
        }
        let now = now_ms();
        let last_check = self.last_yield_check_ms.load(Ordering::Relaxed);
        if now.saturating_sub(last_check) < 5_000 {
            return false;
        }
        self.last_yield_check_ms.store(now, Ordering::Relaxed);
        let identity_public = {
            let directory = self
                .directory
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let Some(member) = directory
                .members
                .get(&network.to_hex())
                .and_then(|members| {
                    members
                        .iter()
                        .find(|member| member.device.device_id == peer)
                })
            else {
                return false;
            };
            member.device.identity_public.clone()
        };
        if !self.access.is_trusted(network, peer, &identity_public) {
            return false;
        }
        let Ok(client) = self.controller_client().await else {
            return false;
        };
        let Ok(offers) = client.pending_offers(network).await else {
            return false;
        };
        let min_expiry = self.min_offer_expiry_ms.load(Ordering::Relaxed);
        let fresh = offers.offers.iter().any(|offer| {
            offer.initiator == peer
                && offer.expires_at_ms > now.saturating_add(2_000)
                && offer.expires_at_ms > min_expiry
        });
        if !fresh {
            return false;
        }
        self.stop_supervisor().await;
        self.status.clear_after_disconnect();
        true
    }

    fn replacement_cooldown_active(&self) -> bool {
        now_ms() < self.replacement_next_ms.load(Ordering::Relaxed)
    }

    fn arm_replacement_cooldown(&self) {
        self.replacement_next_ms
            .store(now_ms().saturating_add(10_000), Ordering::Relaxed);
    }

    /// Record why a replacement negotiation did or did not start. Only a
    /// changed decision is written, so a two-second tick does not flood the
    /// diagnostic file with the same blocked reason.
    fn note_replacement_gate(&self, gate: &str, fields: serde_json::Value) {
        let key = format!("{gate}|{fields}");
        {
            let mut last = self
                .last_replacement_gate
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if last.as_deref() == Some(key.as_str()) {
                return;
            }
            *last = Some(key);
        }
        let mut object = fields.as_object().cloned().unwrap_or_default();
        object.insert(
            "gate".to_owned(),
            serde_json::Value::String(gate.to_owned()),
        );
        self.session_diag
            .note("replacement_gate", serde_json::Value::Object(object));
    }

    /// Retire the recovering bridge only after the new session completed an
    /// authenticated handshake, then run the replacement bridge in a task.
    async fn commit_replacement(
        service: Arc<Self>,
        context: SessionContext,
        established: EstablishedSession,
    ) {
        // The retiring accept task clears the visible session identity on its
        // way out. Restore the identity of the session that is actually being
        // committed before the new bridge publishes its first status.
        let role = established.role().to_owned();
        let peer = established.peer();
        let peer_name = established.peer_name().to_owned();
        let network = established.network();
        service.stop_supervisor().await;
        let bridge_cancel = CancellationToken::new();
        *service.active_cancel().lock().await = Some(bridge_cancel.clone());
        service.status.update(|view| {
            view.state = SessionState::Connecting;
            view.desired = false;
            view.last_error = None;
            view.role = Some(role.clone());
            view.peer = Some(peer);
            view.peer_name = Some(peer_name.clone());
            view.network = Some(network);
        });
        let bridge_token = bridge_cancel.clone();
        let bridge_service = Arc::clone(&service);
        // The bridge must not run before its handle owns the supervisor slot:
        // a failure handler that runs first could race with the handle being
        // stored and lose the retry ownership it hands back.
        let (started_tx, started_rx) = tokio::sync::oneshot::channel::<()>();
        let task = tokio::spawn(async move {
            if started_rx.await.is_err() {
                return;
            }
            let result = established.run(&context, &bridge_token).await;
            *bridge_service.active_cancel().lock().await = None;
            let Err(error) = result else {
                return;
            };
            if bridge_token.is_cancelled() {
                return;
            }
            // A replacement is not committed until its bridge is actually
            // serving. If startup (TUN open, route install) or a later bridge
            // failure ends the session, this task is the last owner: leaving
            // the view in `connecting` stranded the session with no retry
            // after the 2026-12-03 local-restart replacement.
            *bridge_service
                .controller_error
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error.clone());
            let retry_initiator = role == "initiator" && !crate::supervisor::terminal_error(&error);
            bridge_service.status.update(|view| {
                view.state = SessionState::Failed;
                view.last_error = Some(error.clone());
                if retry_initiator {
                    // The background tick owns the retry: this task cannot
                    // call `start_supervisor`, which awaits its own slot.
                    view.desired = true;
                }
            });
            // A responder replacement has no initiator loop of its own; the
            // background tick accepts the peer's next fresh offer once the
            // view is `failed` and not desired.
        });
        *service.supervisor.lock().await = Some(SupervisorHandle {
            cancel: bridge_cancel,
            task,
        });
        let _ = started_tx.send(());
    }

    /// While a session is recovering, negotiate a replacement in parallel.
    /// The old bridge keeps running until the new session has completed its
    /// authenticated handshake; only then is it retired and the new bridge
    /// started. A fresh offer from the same peer is the trigger.
    async fn maybe_replace_responder(self: &Arc<Self>) {
        let status = self.status.get();
        let (Some(peer), Some(network)) = (status.peer, status.network) else {
            self.note_replacement_gate(
                "no_session_identity",
                serde_json::json!({"role": status.role, "state": status.state}),
            );
            return;
        };
        if !matches!(
            status.state,
            SessionState::Connected | SessionState::Degraded | SessionState::Reconnecting
        ) {
            self.note_replacement_gate(
                "state_not_recoverable",
                serde_json::json!({"role": status.role, "state": status.state}),
            );
            return;
        }
        if self.replacement_cooldown_active() {
            self.note_replacement_gate(
                "cooldown",
                serde_json::json!({"role": status.role, "state": status.state}),
            );
            return;
        }
        if self.replacement.lock().await.is_some() {
            self.note_replacement_gate(
                "candidate_in_flight",
                serde_json::json!({"role": status.role, "state": status.state}),
            );
            return;
        }
        if !supervisor_busy(&*self.supervisor.lock().await) {
            self.note_replacement_gate(
                "supervisor_not_busy",
                serde_json::json!({"role": status.role, "state": status.state}),
            );
            return;
        }
        let Ok((_, Some(context))) = self.session_context().await else {
            self.note_replacement_gate(
                "session_context_unavailable",
                serde_json::json!({"role": status.role, "state": status.state}),
            );
            return;
        };
        let min_expiry = self.min_offer_expiry_ms.load(Ordering::Relaxed);
        let (offer, directory) = match select_inbound_offer(&context, network, min_expiry).await {
            Ok(Some(found)) => found,
            Ok(None) => {
                self.note_replacement_gate(
                    "no_fresh_offer",
                    serde_json::json!({"role": status.role, "state": status.state}),
                );
                return;
            }
            Err(error) => {
                self.note_replacement_gate(
                    "offer_query_failed",
                    serde_json::json!({
                        "role": status.role,
                        "state": status.state,
                        "error": error.code.name(),
                    }),
                );
                return;
            }
        };
        // Only a fresh offer from the recovering peer may replace its session.
        // Trust and offer validity were checked by select_inbound_offer; the
        // Noise handshake authenticates the peer again.
        if offer.initiator != peer {
            self.note_replacement_gate(
                "offer_peer_mismatch",
                serde_json::json!({"role": status.role, "state": status.state}),
            );
            return;
        }
        let cancel = CancellationToken::new();
        {
            let mut slot = self.replacement.lock().await;
            if slot.is_some() {
                self.note_replacement_gate(
                    "candidate_in_flight",
                    serde_json::json!({"role": status.role, "state": status.state}),
                );
                return;
            }
            *slot = Some(cancel.clone());
        }
        self.arm_replacement_cooldown();
        self.note_replacement_gate(
            "candidate_started",
            serde_json::json!({
                "role": status.role,
                "state": status.state,
                "session": offer.session_id.to_hex(),
            }),
        );
        let service = Arc::clone(self);
        let started = std::time::Instant::now();
        tokio::spawn(async move {
            match establish_responder(&context, directory, &offer, &cancel, false).await {
                Ok(Some(established)) => {
                    DesktopService::commit_replacement(
                        Arc::clone(&service),
                        context.clone(),
                        established,
                    )
                    .await;
                    service.session_diag.note(
                        "replacement_committed",
                        serde_json::json!({
                            "role": "responder",
                            "session": offer.session_id.to_hex(),
                            "total_ms": started.elapsed().as_millis() as u64,
                        }),
                    );
                }
                Ok(None) => {
                    service.session_diag.note(
                        "replacement_cancelled",
                        serde_json::json!({
                            "role": "responder",
                            "session": offer.session_id.to_hex(),
                            "total_ms": started.elapsed().as_millis() as u64,
                        }),
                    );
                }
                Err(error) => {
                    // Skip this offer on the next pass; a newer offer gets a
                    // fresh chance. The old session is untouched.
                    service
                        .min_offer_expiry_ms
                        .store(offer.expires_at_ms, Ordering::Relaxed);
                    service.session_diag.note(
                        "replacement_failed",
                        serde_json::json!({
                            "role": "responder",
                            "session": offer.session_id.to_hex(),
                            "total_ms": started.elapsed().as_millis() as u64,
                            "error": error.code.name(),
                        }),
                    );
                    if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
                        eprintln!(
                            "desktop-session: replacement offer failed session={} error={:?}",
                            offer.session_id.to_hex(),
                            error
                        );
                    }
                }
            }
            *service.replacement.lock().await = None;
        });
    }

    /// A replacement candidate for an initiator is only safe while its bridge
    /// is still running but unhealthy. Once the bridge has failed, the retry
    /// supervisor owns the next offer. Starting a candidate in the
    /// `Reconnecting` state produced two concurrent offers from this device
    /// (incident 2026-12-02 21:14), so the responder accepted one while the
    /// other stayed fresh and triggered a replacement of the healthy session.
    fn initiator_replacement_allowed(status: &SessionView) -> bool {
        status.state == SessionState::Degraded
            && matches!(
                status.health.as_deref(),
                Some("keepalive_recovering" | "relay_authorization_expired")
            )
    }

    /// Keep a path awaiting a Pong on the current bridge. Once keepalive
    /// recovery starts or the active relay loses authorization, a parallel
    /// offer can reconnect to the peer before the bridge's grace period ends.
    async fn maybe_replace_initiator(self: &Arc<Self>) {
        let status = self.status.get();
        let (Some(peer), Some(network)) = (status.peer, status.network) else {
            self.note_replacement_gate(
                "no_session_identity",
                serde_json::json!({"role": status.role, "state": status.state}),
            );
            return;
        };
        if status.role.as_deref() != Some("initiator") {
            self.note_replacement_gate(
                "not_initiator",
                serde_json::json!({"role": status.role, "state": status.state}),
            );
            return;
        }
        if !Self::initiator_replacement_allowed(&status) {
            self.note_replacement_gate(
                "state_not_recoverable",
                serde_json::json!({"role": status.role, "state": status.state}),
            );
            return;
        }
        if self.replacement_cooldown_active() {
            self.note_replacement_gate(
                "cooldown",
                serde_json::json!({"role": status.role, "state": status.state}),
            );
            return;
        }
        if self.replacement.lock().await.is_some() {
            self.note_replacement_gate(
                "candidate_in_flight",
                serde_json::json!({"role": status.role, "state": status.state}),
            );
            return;
        }
        if !supervisor_busy(&*self.supervisor.lock().await) {
            self.note_replacement_gate(
                "supervisor_not_busy",
                serde_json::json!({"role": status.role, "state": status.state}),
            );
            return;
        }
        let Ok((_, Some(context))) = self.session_context().await else {
            self.note_replacement_gate(
                "session_context_unavailable",
                serde_json::json!({"role": status.role, "state": status.state}),
            );
            return;
        };
        let cancel = CancellationToken::new();
        {
            let mut slot = self.replacement.lock().await;
            if slot.is_some() {
                self.note_replacement_gate(
                    "candidate_in_flight",
                    serde_json::json!({"role": status.role, "state": status.state}),
                );
                return;
            }
            *slot = Some(cancel.clone());
        }
        self.arm_replacement_cooldown();
        self.note_replacement_gate(
            "candidate_started",
            serde_json::json!({"role": status.role, "state": status.state, "peer": peer.to_hex()}),
        );
        let service = Arc::clone(self);
        let started = std::time::Instant::now();
        tokio::spawn(async move {
            match establish_initiator(&context, network, peer, &cancel, false).await {
                Ok(Some(established)) => {
                    DesktopService::commit_replacement(
                        Arc::clone(&service),
                        context.clone(),
                        established,
                    )
                    .await;
                    service.session_diag.note(
                        "replacement_committed",
                        serde_json::json!({
                            "role": "initiator",
                            "peer": peer.to_hex(),
                            "total_ms": started.elapsed().as_millis() as u64,
                        }),
                    );
                }
                Ok(None) => {
                    service.session_diag.note(
                        "replacement_cancelled",
                        serde_json::json!({
                            "role": "initiator",
                            "peer": peer.to_hex(),
                            "total_ms": started.elapsed().as_millis() as u64,
                        }),
                    );
                }
                Err(error) => {
                    service.session_diag.note(
                        "replacement_failed",
                        serde_json::json!({
                            "role": "initiator",
                            "peer": peer.to_hex(),
                            "total_ms": started.elapsed().as_millis() as u64,
                            "error": error.code.name(),
                        }),
                    );
                    if std::env::var("MESHVIA_CONNECT_DEBUG").as_deref() == Ok("1") {
                        eprintln!(
                            "desktop-session: initiator replacement failed peer={} error={:?}",
                            peer.to_hex(),
                            error
                        );
                    }
                }
            }
            *service.replacement.lock().await = None;
        });
    }

    /// Accept an inbound offer without blocking the periodic tick.
    ///
    /// A responder session lives for the whole connection. Awaiting it here
    /// used to block `background_tick` for the session lifetime, freezing
    /// diagnostics, directory refresh, yield election and auto-connect. The
    /// session now runs in its own task; the tick only decides and registers.
    async fn accept_once(self: &Arc<Self>) -> Result<(), MeshError> {
        let (networks, context) = self.session_context().await?;
        let Some(context) = context else {
            return Ok(());
        };
        let min_expiry = self.min_offer_expiry_ms.load(Ordering::Relaxed);
        // Spawning on every idle tick would keep replacing the supervisor slot
        // with a short controller round-trip and starve auto-connect. Start a
        // task only when the controller actually reports a fresh offer; the
        // task re-validates it (expiry, trust) before accepting.
        let mut has_offer = false;
        for network in &networks {
            let offers = context.client.pending_offers(*network).await?;
            if select_offer(&offers.offers, now_ms(), min_expiry).is_some() {
                has_offer = true;
                break;
            }
        }
        if !has_offer {
            return Ok(());
        }
        // A replacement candidate is already negotiating with this peer. Let
        // it finish (bounded by its own handshake timeout) instead of opening
        // a second, competing inbound negotiation against the same offer set.
        if self.replacement.lock().await.is_some() {
            return Ok(());
        }
        {
            let mut supervisor = self.supervisor.lock().await;
            if supervisor_busy(&supervisor) {
                return Ok(());
            }
            *supervisor = None;
        }
        let cancel = CancellationToken::new();
        *self.active_cancel().lock().await = Some(cancel.clone());
        let service = Arc::clone(self);
        let task_cancel = cancel.clone();
        let task = tokio::spawn(async move {
            let mut updated_expiry = None;
            let result = async {
                for network in networks {
                    match accept_inbound(&context, network, &task_cancel, min_expiry).await? {
                        InboundOutcome::NoOffer => continue,
                        InboundOutcome::Accepted => return Ok(()),
                        InboundOutcome::Failed { expires_at_ms } => {
                            updated_expiry = Some(expires_at_ms);
                            return Ok(());
                        }
                    }
                }
                Ok(())
            }
            .await;
            *service.active_cancel().lock().await = None;
            if let Some(expires_at_ms) = updated_expiry {
                service
                    .min_offer_expiry_ms
                    .store(expires_at_ms, Ordering::Relaxed);
            }
            if let Err(error) = result {
                *service
                    .controller_error
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error);
            }
        });
        *self.supervisor.lock().await = Some(SupervisorHandle { cancel, task });
        Ok(())
    }

    fn active_cancel(&self) -> &Mutex<Option<CancellationToken>> {
        &self.active_cancel_slot
    }

    fn collect_ssh_alias_entries(
        config: &DesktopConfig,
        directory: &BTreeMap<String, Vec<MemberInfo>>,
        local: DeviceId,
        ssh: &SshManager,
    ) -> (Vec<SshAliasEntry>, bool) {
        let mut entries = Vec::new();
        let mut profile_devices_present = false;
        for joined in &config.networks {
            let members = directory
                .get(&joined.network_id.to_hex())
                .cloned()
                .unwrap_or_default();
            let overlays = assign_overlay(&members).unwrap_or_default();
            for member in &members {
                let device_id = member.device.device_id;
                if device_id == local {
                    continue;
                }
                let Some(profile) = config.ssh_profile(device_id) else {
                    continue;
                };
                profile_devices_present = true;
                if !profile.alias_include
                    || !config.is_trusted(
                        joined.network_id,
                        device_id,
                        &member.device.identity_public,
                    )
                    || !std::path::Path::new(&profile.key_path).is_file()
                    || !ssh.host_key_trusted(device_id)
                {
                    continue;
                }
                let Some(address) = overlays.get(&device_id) else {
                    continue;
                };
                entries.push(SshAliasEntry {
                    alias: profile.alias.clone(),
                    address: address.ipv4.to_string(),
                    username: profile.username.clone(),
                    key_path: PathBuf::from(&profile.key_path),
                    host_key_label: format!("meshvia-{}", device_id.to_hex()),
                    algorithms: ssh.host_key_algorithms(device_id),
                });
            }
        }
        (entries, profile_devices_present)
    }

    /// Refresh `~/.ssh/meshvia/config` from the current directory. Returns the
    /// last alias error for the UI. Offline snapshots do not clobber the last
    /// working address; only an explicit directory answer does.
    fn refresh_ssh_alias_config(&self, config: &DesktopConfig) -> Option<String> {
        let Some(alias_config) = self.ssh_alias.as_ref() else {
            let error = "SSH aliases are unavailable because HOME is not set".to_owned();
            *self
                .ssh_alias_error
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error.clone());
            return Some(error);
        };
        let has_alias_profiles = config
            .ssh_profiles
            .iter()
            .any(|profile| profile.alias_include);
        if !has_alias_profiles {
            // Do not remove the user's Include line from a snapshot. Setup
            // installs it explicitly; revoke/uninstall removes it explicitly.
            // Removing it here raced the first setup's directory refresh.
            return self
                .ssh_alias_error
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
        }
        if !alias_config.include_installed() {
            if let Err(error) = alias_config.install_include() {
                *self
                    .ssh_alias_error
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error.clone());
                return Some(error);
            }
        }
        let directory = self
            .directory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .members
            .clone();
        let (entries, present) = Self::collect_ssh_alias_entries(
            config,
            &directory,
            self.identity.identity().device_id(),
            &self.ssh,
        );
        if !present {
            // The directory has not answered yet (for example at app start).
            // Keep the last working config instead of replacing it with an
            // empty one.
            return self
                .ssh_alias_error
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
        }
        match alias_config.sync(&entries, true) {
            Ok(_) => {
                *self
                    .ssh_alias_error
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
                None
            }
            Err(error) => {
                *self
                    .ssh_alias_error
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error.clone());
                Some(error)
            }
        }
    }

    fn cleanup_ssh_alias_if_unused(&self, config: &DesktopConfig) {
        if config
            .ssh_profiles
            .iter()
            .any(|profile| profile.alias_include)
        {
            return;
        }
        if let Some(alias_config) = self.ssh_alias.as_ref() {
            let _ = alias_config.sync(&[], false);
        }
    }

    fn ssh_profile_view(
        &self,
        config: &DesktopConfig,
        device: DeviceId,
        alias_installed: bool,
        alias_error: Option<String>,
    ) -> SshProfileView {
        let profile = config.ssh_profile(device);
        let key_present = profile
            .map(|profile| std::path::Path::new(&profile.key_path).is_file())
            .unwrap_or(false);
        let fingerprints = self.ssh.host_key_fingerprints(device);
        let state = if profile.is_none() {
            SshProfileState::NotConfigured
        } else if !key_present {
            SshProfileState::KeyMissing
        } else if fingerprints.is_empty() {
            SshProfileState::HostKeyMissing
        } else {
            SshProfileState::Ready
        };
        SshProfileView {
            state,
            configured: profile.is_some(),
            username: profile.map(|profile| profile.username.clone()),
            alias: profile.map(|profile| profile.alias.clone()),
            alias_include: profile
                .map(|profile| profile.alias_include)
                .unwrap_or(false),
            alias_installed: alias_installed
                && profile
                    .map(|profile| profile.alias_include)
                    .unwrap_or(false),
            alias_error,
            host_key_fingerprint: fingerprints.first().cloned(),
            key_present,
        }
    }

    pub async fn snapshot(&self) -> DesktopSnapshot {
        let config = self.config.lock().await.clone();
        // Keep the synchronous bridge policy aligned with every persisted
        // change, including paths that save through a helper.
        self.access.update(&config);
        let directory = self
            .directory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .members
            .clone();
        let session = self.status.get();
        let discovery = self
            .discovery
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|discovery| discovery.view(&config, &directory))
            .unwrap_or_else(|| DiscoveryView {
                available: false,
                detail: "discovery starts after the first snapshot".to_owned(),
                peers: Vec::new(),
            });
        let helper = self.helper.status().await;
        // Keep the managed OpenSSH alias file aligned with the current
        // directory. The Include line itself is only installed during an
        // explicit setup, never as a side effect of reading a snapshot.
        let alias_error = self.refresh_ssh_alias_config(&config);
        let alias_installed = self
            .ssh_alias
            .as_ref()
            .map(SshAliasConfig::include_installed)
            .unwrap_or(false);
        let mut networks = Vec::new();
        let mut devices = Vec::new();
        for joined in &config.networks {
            let members = directory
                .get(&joined.network_id.to_hex())
                .cloned()
                .unwrap_or_default();
            let overlays = assign_overlay(&members).unwrap_or_default();
            let mut views = Vec::new();
            for member in &members {
                let device_id = member.device.device_id;
                let is_local = device_id == self.identity.identity().device_id();
                let connected = !is_local
                    && session.peer == Some(device_id)
                    && matches!(
                        session.state,
                        SessionState::Connected | SessionState::Degraded
                    );
                let trusted =
                    config.is_trusted(joined.network_id, device_id, &member.device.identity_public);
                let services = RemoteAccess::allowed_services(&config, device_id, now_ms());
                let address = overlays.get(&device_id);
                let ssh =
                    self.ssh_profile_view(&config, device_id, alias_installed, alias_error.clone());
                let shared = config.shared_access(device_id);
                views.push(DeviceView {
                    network_id: joined.network_id,
                    network_name: joined.name.clone(),
                    device_id: device_id.to_hex(),
                    display_name: member.device.display_name.clone(),
                    role: member.role.clone(),
                    is_local,
                    connected,
                    trusted,
                    address_v4: address.map(|address| address.ipv4.to_string()),
                    address_v6: address.map(|address| address.ipv6.to_string()),
                    services,
                    personal: joined.personal,
                    shared_direction: shared.map(|access| access.direction),
                    shared_services: shared
                        .map(|access| access.services.clone())
                        .unwrap_or_default(),
                    ssh,
                });
            }
            networks.push(NetworkView {
                network_id: joined.network_id,
                name: joined.name.clone(),
                role: joined.role.clone(),
                joined_at_ms: joined.joined_at_ms,
                members: views.clone(),
            });
            devices.extend(views);
        }
        let controller = config.controller.as_ref().map(|controller| {
            let bytes = hex::decode(&controller.pinned_public_hex).unwrap_or_default();
            let fingerprint = bytes
                .try_into()
                .map(|public| DeviceId::from_public(&public).fingerprint())
                .unwrap_or_else(|_| "invalid pin".to_owned());
            ControllerStatus {
                url: controller.url.clone(),
                pinned_public_hex: controller.pinned_public_hex.clone(),
                fingerprint,
                error: self
                    .controller_error
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone(),
            }
        });
        let remote_grants = config
            .remote_grants
            .iter()
            .filter(|grant| grant.expires_at_ms > now_ms())
            .map(|grant| {
                let display_name = devices
                    .iter()
                    .find(|device| device.device_id == grant.device_id.to_hex())
                    .map(|device| device.display_name.clone())
                    .unwrap_or_else(|| "未知设备".to_owned());
                RemoteGrantView {
                    device_id: grant.device_id.to_hex(),
                    display_name,
                    service: grant.service,
                    granted_at_ms: grant.granted_at_ms,
                    expires_at_ms: grant.expires_at_ms,
                }
            })
            .collect();
        let personal_network_id = config
            .personal_network()
            .map(|network| network.network_id.to_hex());
        let personal_pairing =
            config
                .active_personal_pairing(now_ms())
                .map(|pairing| PersonalPairingView {
                    network_id: pairing.network_id,
                    expires_at_ms: pairing.expires_at_ms,
                });
        DesktopSnapshot {
            identity: self.identity.summary(&config.device_name),
            device_name: config.device_name.clone(),
            state_dir: self.state_dir.display().to_string(),
            config_path: self.config_path.display().to_string(),
            controller,
            networks,
            devices,
            session,
            discovery,
            onboarding_complete: config.onboarding_complete,
            inbound_remote: config.inbound_remote,
            helper,
            auto_connect: config.auto_connect,
            stun_server: config.stun_server.clone(),
            control_plane_proxy: config.control_plane_proxy.clone(),
            remote_grants,
            personal_network_id,
            personal_pairing,
            exit_provider_enabled: config.exit_provider_enabled,
            exit_provider_full_tunnel: config.exit_provider_full_tunnel,
            refreshed_at_ms: now_ms(),
        }
    }

    pub async fn set_device_name(&self, name: String) -> Result<(), MeshError> {
        let name = name.trim().to_owned();
        if name.is_empty() || name.chars().count() > 64 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "device name must be 1..=64 characters",
            ));
        }
        let (networks, has_controller) = {
            let mut config = self.config.lock().await;
            config.device_name = name.clone();
            config.save(&self.config_path)?;
            (config.networks.clone(), config.controller.is_some())
        };
        // The local name is authoritative for this Mac even if the Controller
        // is unreachable. Peer-visible names are a separate fact: update each
        // joined network with a re-signed certificate and report any failure
        // instead of claiming the rename reached the other devices.
        if networks.is_empty() || !has_controller {
            return Ok(());
        }
        let client = self.controller_client().await?;
        let identity = self.identity.identity();
        let mut failures = Vec::new();
        for joined in &networks {
            let issued_at = match client.members(joined.network_id).await {
                Ok(members) => members
                    .members
                    .iter()
                    .find(|member| member.device.device_id == identity.device_id())
                    .map(|member| member.device.certificate.issued_at_ms)
                    .unwrap_or(identity.created_at_ms()),
                Err(_) => now_ms(),
            }
            .max(identity.created_at_ms())
            .saturating_add(1);
            let record = identity.record_at(name.clone(), issued_at);
            if let Err(error) = client.update_device(joined.network_id, record).await {
                failures.push(format!(
                    "{}: {}",
                    joined.name,
                    error.context.as_deref().unwrap_or(error.code.name())
                ));
            }
        }
        let _ = self.refresh_directory().await;
        if failures.is_empty() {
            Ok(())
        } else {
            Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                format!(
                    "name saved locally; peer name sync failed: {}",
                    failures.join("; ")
                ),
            ))
        }
    }

    pub async fn probe_controller(&self, url: String) -> Result<ControllerProbe, MeshError> {
        let policy = self.config.lock().await.control_plane_proxy.clone();
        let client = ControllerClient::with_network_policy_and_resolver(
            url.clone(),
            self.identity.identity(),
            None,
            policy,
            Some(self.endpoint_resolver.clone()),
        )?;
        let info = client.controller_info().await?;
        let public: [u8; 32] = hex::decode(&info.controller_public)
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?
            .try_into()
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?;
        Ok(ControllerProbe {
            url,
            version: info.version,
            protocol: info.protocol,
            fingerprint: DeviceId::from_public(&public).fingerprint(),
            public_hex: hex::encode(public),
        })
    }

    pub async fn set_controller(
        &self,
        url: String,
        pinned_public_hex: String,
    ) -> Result<(), MeshError> {
        let probe = self.probe_controller(url.clone()).await?;
        if !probe.public_hex.eq_ignore_ascii_case(&pinned_public_hex) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidSignature,
                "the controller answered with a different public key than the confirmed pin",
            ));
        }
        let mut config = self.config.lock().await;
        config.controller = Some(crate::config::ControllerConfig {
            url,
            pinned_public_hex: probe.public_hex,
        });
        config.save(&self.config_path)?;
        *self
            .controller_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        drop(config);
        let _ = self.refresh_directory().await;
        Ok(())
    }

    pub async fn set_auto_connect(&self, enabled: bool) -> Result<(), MeshError> {
        let mut config = self.config.lock().await;
        config.auto_connect = enabled;
        config.save(&self.config_path)
    }

    /// Read-only network snapshot plus typed conflicts. The collector never
    /// changes system network state and every section reports its limitations.
    pub async fn inspect_network(&self) -> Result<crate::inspect::NetworkInspectorView, MeshError> {
        let config = self.config.lock().await.clone();
        crate::inspect::collect(&config).await
    }

    /// Trace a real connection without changing routes. The trace uses the
    /// platform route table, the configured proxy mode and a real TCP attempt.
    pub async fn trace_connection(
        &self,
        target: &str,
        proxy_mode: &str,
    ) -> Result<meshvia_gateway::trace::ConnectionTrace, MeshError> {
        let config = self.config.lock().await.clone();
        crate::inspect::trace_connection(&config, target, proxy_mode).await
    }

    /// User-triggered local proxy discovery. It does not authorize or enable
    /// any discovered outbound.
    pub async fn discover_local_proxies(
        &self,
        target: Option<String>,
    ) -> Result<crate::inspect::ProxyDiscoveryView, MeshError> {
        let config = self.config.lock().await.clone();
        crate::inspect::discover_local_proxies(&config, target.as_deref()).await
    }

    /// The persisted intent and the applied runtime are separate facts. The
    /// view always reads both, so a saved-but-failed configuration cannot look
    /// like a running proxy.
    pub async fn gateway_view(&self) -> GatewayView {
        let config = self.config.lock().await.gateway.clone();
        self.gateway.view(&config).await
    }

    pub async fn system_proxy_status(&self) -> Result<SystemProxyStatus, MeshError> {
        let listen = self.gateway.status().await.listen;
        let target = listen.map(|listen| ProxyEndpoint {
            host: listen.ip().to_string(),
            port: listen.port(),
        });
        let manager = self.system_proxy.clone();
        tokio::task::spawn_blocking(move || manager.status(target))
            .await
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::InternalError,
                    format!("system proxy status task failed: {error}"),
                )
            })
    }

    pub async fn set_system_proxy(
        &self,
        enabled: bool,
        force: bool,
    ) -> Result<SystemProxyStatus, MeshError> {
        let target = if enabled {
            let status = self.gateway.status().await;
            if status.state != meshvia_gateway::runtime::GatewayState::Running {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidStateTransition,
                    "请先启用本地代理，再接管系统代理",
                ));
            }
            let listen = status.listen.ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidStateTransition,
                    "本地代理没有监听地址，无法接管系统代理",
                )
            })?;
            Some(ProxyEndpoint {
                host: listen.ip().to_string(),
                port: listen.port(),
            })
        } else {
            None
        };
        let manager = self.system_proxy.clone();
        tokio::task::spawn_blocking(move || match target {
            Some(target) => manager.enable(&target, force),
            None => manager.disable(force),
        })
        .await
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::InternalError,
                format!("system proxy task failed: {error}"),
            )
        })?
    }

    /// Restore the system proxy before the gateway listener disappears, then
    /// stop the listener and background tasks. Used on application exit.
    ///
    /// Every normal quit path funnels through this one pass. It is idempotent:
    /// the first caller runs it, later callers await the same report, so
    /// `Cmd+Q`, the Dock "Quit" item, an AppleScript `quit` and an explicit
    /// `app.exit()` can never restore twice or race each other.
    pub async fn shutdown_cleanup(&self) -> ExitReport {
        let mut gate = self.exit_gate.lock().await;
        if let Some(report) = gate.as_ref() {
            return report.clone();
        }
        let mut report = ExitReport {
            proxy: None,
            gateway_stopped: false,
            timed_out: false,
            detail: String::new(),
        };
        // 1. Give the system proxy back. This must finish before the listener
        //    disappears, otherwise a stale loopback port would be left behind.
        let manager = self.system_proxy.clone();
        let restore = tokio::task::spawn_blocking(move || manager.shutdown());
        match tokio::time::timeout(EXIT_PROXY_BUDGET, restore).await {
            Ok(Ok(outcome)) => report.proxy = Some(outcome),
            Ok(Err(error)) => {
                report.timed_out = false;
                report.detail = format!("恢复系统代理的任务失败：{error}");
            }
            Err(_) => {
                report.timed_out = true;
                report.detail = "恢复系统代理超时；已保留恢复记录，下次启动会再次提示。".to_owned();
            }
        }
        // 2. Stop the local listener and the background loops.
        self.shutdown.cancel();
        match tokio::time::timeout(EXIT_GATEWAY_BUDGET, self.gateway.stop()).await {
            Ok(Ok(_)) => report.gateway_stopped = true,
            Ok(Err(error)) => {
                report.timed_out = false;
                append_detail(&mut report.detail, &format!("停止本地代理失败：{error}"));
            }
            Err(_) => {
                report.timed_out = true;
                append_detail(&mut report.detail, "停止本地代理超时。");
            }
        }
        if report.detail.is_empty() {
            report.detail = "系统代理已恢复，本地监听已停止。".to_owned();
        }
        self.write_exit_report(&report);
        *gate = Some(report.clone());
        report
    }

    /// Blocking wrapper for the synchronous `RunEvent::Exit` callback, where
    /// macOS terminates through `applicationWillTerminate` and nothing can be
    /// deferred to a later turn of the event loop. The pass itself is bounded;
    /// this only waits for it.
    pub fn shutdown_cleanup_blocking(&self) -> ExitReport {
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build();
        match runtime {
            Ok(runtime) => runtime.block_on(self.shutdown_cleanup()),
            Err(error) => ExitReport {
                detail: format!("无法启动退出清理运行时：{error}"),
                ..ExitReport::timed_out()
            },
        }
    }

    fn write_exit_report(&self, report: &ExitReport) {
        let path = self.state_dir.join("system-proxy-exit.json");
        if let Ok(bytes) = serde_json::to_vec_pretty(report) {
            let _ = std::fs::write(path, bytes);
        }
    }

    pub async fn set_gateway_config(
        &self,
        gateway: GatewayConfig,
    ) -> Result<GatewayView, MeshError> {
        self.persist_gateway_config(gateway.clone()).await?;
        let applied = self.gateway.apply(gateway).await;
        let view = self.gateway_view().await;
        applied.map(|_| view)
    }

    pub async fn set_gateway_enabled(&self, enabled: bool) -> Result<GatewayView, MeshError> {
        let mut gateway = self.config.lock().await.gateway.clone();
        gateway.enabled = enabled;
        self.set_gateway_config(gateway).await
    }

    pub fn gateway_connections(&self) -> ConnectionSnapshot {
        self.gateway.connections()
    }

    pub fn gateway_disconnect_connection(&self, id: u64) -> bool {
        self.gateway.disconnect_connection(id)
    }

    // ---- local process inventory / explicit termination ------------------

    pub async fn system_processes(&self) -> Result<ProcessSnapshot, MeshError> {
        tokio::task::spawn_blocking(crate::processes::list_processes)
            .await
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::InternalError,
                    format!("进程列表任务失败：{error}"),
                )
            })?
    }

    pub async fn system_kill_process(
        &self,
        pid: u32,
        force: bool,
    ) -> Result<ProcessKillResult, MeshError> {
        tokio::task::spawn_blocking(move || crate::processes::kill_process(pid, force))
            .await
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::InternalError,
                    format!("结束进程任务失败：{error}"),
                )
            })?
    }

    // ---- opt-in HTTPS debugging -----------------------------------------

    pub fn https_debug_view(&self) -> meshvia_gateway::https_debug::HttpsDebugView {
        self.gateway.https_debug().view()
    }

    /// Persist and apply the debugging intent. A settings change that fails
    /// validation is rejected before anything is written, so the previous
    /// behaviour stays in force.
    pub async fn set_https_debug_settings(
        &self,
        settings: meshvia_gateway::https_debug::HttpsDebugSettings,
    ) -> Result<meshvia_gateway::https_debug::HttpsDebugView, MeshError> {
        settings.validate()?;
        {
            let mut config = self.config.lock().await;
            let previous = config.https_debug.clone();
            config.https_debug = settings.clone();
            if let Err(error) = config.save(&self.config_path) {
                config.https_debug = previous;
                return Err(error);
            }
        }
        self.gateway.https_debug().set_settings(settings)?;
        Ok(self.https_debug_view())
    }

    /// Generate a local debugging CA. The private key goes to the platform
    /// secret store; only the public certificate is written to the config.
    pub async fn generate_https_debug_ca(
        &self,
    ) -> Result<meshvia_gateway::https_debug::HttpsDebugView, MeshError> {
        let ca = Arc::new(meshvia_gateway::https_debug::DebugCa::generate()?);
        let key_reference = HTTPS_DEBUG_CA_SECRET;
        self.gateway_secrets
            .set(key_reference, &ca.key_pem())
            .await?;
        {
            let mut config = self.config.lock().await;
            let previous = config.https_debug_ca_cert.clone();
            config.https_debug_ca_cert = Some(ca.cert_pem().to_owned());
            if let Err(error) = config.save(&self.config_path) {
                config.https_debug_ca_cert = previous;
                let _ = self.gateway_secrets.delete(key_reference).await;
                return Err(error);
            }
        }
        self.gateway.https_debug().install_ca(ca);
        Ok(self.https_debug_view())
    }

    /// Remove the debugging CA and every capture. The stored key is deleted so
    /// a later generate cannot silently reuse the removed identity.
    pub async fn remove_https_debug_ca(
        &self,
    ) -> Result<meshvia_gateway::https_debug::HttpsDebugView, MeshError> {
        {
            let mut config = self.config.lock().await;
            let previous = config.https_debug_ca_cert.clone();
            config.https_debug_ca_cert = None;
            if let Err(error) = config.save(&self.config_path) {
                config.https_debug_ca_cert = previous;
                return Err(error);
            }
        }
        let _ = self.gateway_secrets.delete(HTTPS_DEBUG_CA_SECRET).await;
        self.gateway.https_debug().remove_ca();
        Ok(self.https_debug_view())
    }

    pub fn https_debug_requests(&self) -> Vec<meshvia_gateway::https_debug::HttpRequestView> {
        self.gateway.https_debug().requests()
    }

    pub fn clear_https_debug_capture(&self) -> usize {
        let runtime = self.gateway.https_debug();
        let before = runtime.requests().len();
        runtime.clear_capture();
        before
    }

    /// Rebuild the CA and settings from disk at startup. A CA whose key is
    /// missing or mismatched is reported instead of being half-installed.
    pub async fn restore_https_debug(&self) {
        let (settings, cert) = {
            let config = self.config.lock().await;
            (
                config.https_debug.clone(),
                config.https_debug_ca_cert.clone(),
            )
        };
        let runtime = self.gateway.https_debug();
        let _ = runtime.set_settings(settings);
        if let Some(cert_pem) = cert {
            let resolved = self.gateway_secrets.resolve(HTTPS_DEBUG_CA_SECRET).await;
            match resolved {
                Ok(key_pem) => {
                    match meshvia_gateway::https_debug::DebugCa::load(&cert_pem, &key_pem) {
                        Ok(ca) => runtime.install_ca(Arc::new(ca)),
                        Err(_) => {
                            // Do not delete the certificate silently: disabling the
                            // feature is enough for the UI to show the problem and
                            // let the user regenerate deliberately.
                            let mut config = self.config.lock().await;
                            config.https_debug.enabled = false;
                            let _ = config.save(&self.config_path);
                        }
                    }
                }
                Err(_) => {
                    let mut config = self.config.lock().await;
                    config.https_debug.enabled = false;
                    let _ = config.save(&self.config_path);
                }
            }
        }
    }

    // ---- Surge module compatibility -------------------------------------

    pub fn module_view(&self) -> ModuleSetView {
        let registry = self.gateway.https_debug().modules();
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
                    let capabilities = meshvia_gateway::sgmodule::capabilities(&module.manifest);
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
                        effective: capabilities.effective,
                        preview_only: capabilities.preview_only,
                        rule_status: capabilities.rule_status,
                        header_status: capabilities.header_status,
                        error: module.error.clone(),
                    }
                })
                .collect(),
            active: active_ids.len(),
        }
    }

    /// Parse a module and render its preview without running anything.
    pub async fn preview_module(&self, text: &str) -> Result<ModulePreviewView, MeshError> {
        let manifest = meshvia_gateway::sgmodule::parse_module(text)?;
        let authorized = self
            .config
            .lock()
            .await
            .https_debug
            .authorized_hosts
            .clone();
        let preview = meshvia_gateway::sgmodule::preview(&manifest, &authorized);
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
            unsupported: preview
                .manifest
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

    /// Import (or replace) a module. Importing alone never enables it.
    pub async fn import_module(&self, text: &str) -> Result<ModuleSetView, MeshError> {
        let manifest = meshvia_gateway::sgmodule::parse_module(text)?;
        let id = format!("m-{}", manifest.name);
        let module = meshvia_gateway::sgmodule::InstalledModule {
            id: id.clone(),
            name: manifest.name.clone(),
            enabled: false,
            manifest,
            approved_external: Vec::new(),
            imported_at_ms: now_ms(),
            error: None,
        };
        let previous = self.gateway.https_debug().modules();
        let mut registry = previous.clone();
        registry.upsert(module);
        // Importing is a definition change only: the module starts disabled, so
        // the active set stays empty while the installed definition becomes
        // visible immediately (without waiting for a restart).
        self.gateway
            .https_debug()
            .replace_modules(registry.clone())?;
        if let Err(error) = self.persist_module_registry(registry).await {
            let _ = self.gateway.https_debug().replace_modules(previous);
            return Err(error);
        }
        Ok(self.module_view())
    }

    /// Enable or disable one module atomically. A failed activation keeps the
    /// previous active set, so new requests keep the old behaviour.
    pub async fn set_module_enabled(
        &self,
        id: &str,
        enabled: bool,
    ) -> Result<ModuleSetView, MeshError> {
        let mut registry = self.gateway.https_debug().modules();
        let module = registry
            .installed()
            .iter()
            .find(|module| module.id == id)
            .cloned()
            .ok_or_else(|| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "模块不存在")
            })?;
        let mut updated = module;
        updated.enabled = enabled;
        registry.upsert(updated);
        // `replace_modules` computes the next active set and commits only when
        // every enabled module is runnable; a failure leaves the old set active.
        self.gateway
            .https_debug()
            .replace_modules(registry.clone())?;
        self.persist_module_registry(registry).await?;
        Ok(self.module_view())
    }

    pub async fn remove_module(&self, id: &str) -> Result<ModuleSetView, MeshError> {
        let previous = self.gateway.https_debug().modules();
        let mut registry = previous.clone();
        if !registry.remove(id) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "模块不存在",
            ));
        }
        // Commit the removal to the runtime registry as well as to disk, so
        // the list reflects the change without a restart.
        self.gateway
            .https_debug()
            .replace_modules(registry.clone())?;
        if let Err(error) = self.persist_module_registry(registry).await {
            let _ = self.gateway.https_debug().replace_modules(previous);
            return Err(error);
        }
        Ok(self.module_view())
    }

    async fn persist_module_registry(
        &self,
        registry: meshvia_gateway::sgmodule::ModuleRegistry,
    ) -> Result<(), MeshError> {
        {
            let mut config = self.config.lock().await;
            let previous = config.gateway_modules.clone();
            config.gateway_modules = registry.installed().to_vec();
            if let Err(error) = config.save(&self.config_path) {
                config.gateway_modules = previous;
                return Err(error);
            }
        }
        Ok(())
    }

    /// Restore imported modules at startup. Definitions load first; only
    /// modules whose activation still succeeds become active.
    pub async fn restore_modules(&self) {
        let modules = {
            let config = self.config.lock().await;
            config.gateway_modules.clone()
        };
        if modules.is_empty() {
            return;
        }
        let mut registry = meshvia_gateway::sgmodule::ModuleRegistry::default();
        for module in modules {
            registry.upsert(module);
        }
        // Keep the definitions even if activation fails; the UI shows why.
        let _ = self.gateway.https_debug().replace_modules(registry.clone());
    }

    pub async fn set_gateway_mode(&self, mode: GatewayMode) -> Result<GatewayView, MeshError> {
        let mut gateway = self.config.lock().await.gateway.clone();
        gateway.mode = mode;
        self.set_gateway_config(gateway).await
    }

    pub async fn gateway_add_rule(
        &self,
        kind: GatewayRuleKind,
        value: String,
        target: RuleTarget,
    ) -> Result<GatewayView, MeshError> {
        let mut gateway = self.config.lock().await.gateway.clone();
        let id = format!(
            "r-{}-{}",
            now_ms(),
            self.next_gateway_rule_seq.fetch_add(1, Ordering::SeqCst) + 1
        );
        gateway.rules.push(GatewayRuleConfig {
            id,
            kind,
            value,
            target,
            no_resolve: false,
        });
        self.set_gateway_config(gateway).await
    }

    pub async fn gateway_update_rule(
        &self,
        id: &str,
        kind: GatewayRuleKind,
        value: String,
        target: RuleTarget,
    ) -> Result<GatewayView, MeshError> {
        let mut gateway = self.config.lock().await.gateway.clone();
        let rule = gateway
            .rules
            .iter_mut()
            .find(|rule| rule.id == id)
            .ok_or_else(|| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "规则不存在")
            })?;
        rule.kind = kind;
        rule.value = value;
        rule.target = target;
        self.set_gateway_config(gateway).await
    }

    pub async fn gateway_delete_rule(&self, id: &str) -> Result<GatewayView, MeshError> {
        let mut gateway = self.config.lock().await.gateway.clone();
        let previous = gateway.rules.len();
        gateway.rules.retain(|rule| rule.id != id);
        if gateway.rules.len() == previous {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "规则不存在",
            ));
        }
        self.set_gateway_config(gateway).await
    }

    pub async fn gateway_move_rule(&self, id: &str, up: bool) -> Result<GatewayView, MeshError> {
        let mut gateway = self.config.lock().await.gateway.clone();
        let index = gateway
            .rules
            .iter()
            .position(|rule| rule.id == id)
            .ok_or_else(|| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "规则不存在")
            })?;
        let destination = if up {
            index.checked_sub(1)
        } else if index + 1 < gateway.rules.len() {
            Some(index + 1)
        } else {
            None
        };
        if let Some(destination) = destination {
            gateway.rules.swap(index, destination);
        }
        self.set_gateway_config(gateway).await
    }

    pub async fn gateway_set_default_target(
        &self,
        target: RuleTarget,
    ) -> Result<GatewayView, MeshError> {
        let mut gateway = self.config.lock().await.gateway.clone();
        gateway.default_target = target;
        self.set_gateway_config(gateway).await
    }

    pub async fn set_gateway_listen_port(&self, port: u16) -> Result<GatewayView, MeshError> {
        let mut gateway = self.config.lock().await.gateway.clone();
        gateway.listen_port = port;
        self.set_gateway_config(gateway).await
    }

    pub async fn set_gateway_default(
        &self,
        outbound: Option<String>,
    ) -> Result<GatewayView, MeshError> {
        let mut gateway = self.config.lock().await.gateway.clone();
        gateway.default_outbound = outbound.filter(|value| !value.trim().is_empty());
        self.set_gateway_config(gateway).await
    }

    pub async fn set_gateway_outbound_enabled(
        &self,
        id: &str,
        enabled: bool,
    ) -> Result<GatewayView, MeshError> {
        let mut gateway = self.config.lock().await.gateway.clone();
        if !enabled && gateway.default_outbound.as_deref() == Some(id) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "select another default outbound before disabling this one",
            ));
        }
        let outbound = gateway
            .outbounds
            .iter_mut()
            .find(|outbound| outbound.id == id)
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "gateway outbound is not configured",
                )
            })?;
        outbound.enabled = enabled;
        self.set_gateway_config(gateway).await
    }

    /// Whether adding this node would silently replace an existing one.
    ///
    /// Node identity is derived from protocol + endpoint, so a second add of the
    /// same endpoint updates the label and the credentials in place. The UI
    /// asks this first and must show which node it is about to update.
    pub async fn gateway_outbound_conflict(
        &self,
        protocol: String,
        host: String,
        port: u16,
    ) -> Result<Option<OutboundConflict>, MeshError> {
        let kind = match protocol.as_str() {
            "http_connect" | "http" => GatewayOutboundKind::HttpConnect,
            "https_proxy" | "https" => GatewayOutboundKind::HttpsProxy,
            "socks5" | "socks" => GatewayOutboundKind::Socks5,
            "shadowsocks" | "ss" => GatewayOutboundKind::Shadowsocks,
            other => {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("unsupported native proxy protocol {other:?}"),
                ))
            }
        };
        let endpoint = ProxyEndpoint { host, port };
        let base = GatewayOutboundConfig {
            id: String::new(),
            label: String::new(),
            kind,
            endpoint,
            method: None,
            secret_reference: None,
            enabled: true,
            subscription_id: None,
            server_name: None,
            tls_insecure: false,
        };
        let id = base.derived_id()?.to_string();
        let gateway = self.config.lock().await.gateway.clone();
        Ok(gateway
            .outbounds
            .iter()
            .find(|outbound| outbound.id == id)
            .map(|outbound| OutboundConflict {
                id: outbound.id.clone(),
                label: outbound.label.clone(),
                kind: outbound.kind.as_str().to_owned(),
                endpoint: outbound.endpoint.label(),
                has_credentials: outbound.secret_reference.is_some(),
                from_subscription: outbound.subscription_id.is_some(),
            }))
    }

    pub async fn gateway_add_proxy(
        &self,
        label: String,
        protocol: String,
        host: String,
        port: u16,
    ) -> Result<GatewayView, MeshError> {
        self.gateway_add_proxy_with_auth(label, protocol, host, port, None, None)
            .await
    }

    /// Add an HTTP CONNECT or SOCKS5 node. Static residential providers often
    /// need a username and password; both are stored in the gateway secret
    /// store, never in `desktop.json`.
    pub async fn gateway_add_proxy_with_auth(
        &self,
        label: String,
        protocol: String,
        host: String,
        port: u16,
        username: Option<String>,
        password: Option<String>,
    ) -> Result<GatewayView, MeshError> {
        let kind = match protocol.as_str() {
            "http_connect" | "http" => GatewayOutboundKind::HttpConnect,
            "https_proxy" | "https" => GatewayOutboundKind::HttpsProxy,
            "socks5" | "socks" => GatewayOutboundKind::Socks5,
            other => {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("unsupported native proxy protocol {other:?}"),
                ))
            }
        };
        let endpoint = ProxyEndpoint { host, port };
        ProxyTarget::new(endpoint.host.as_str(), endpoint.port)?;
        let base = GatewayOutboundConfig {
            id: String::new(),
            label: label.trim().to_owned(),
            kind,
            endpoint,
            method: None,
            secret_reference: None,
            enabled: true,
            subscription_id: None,
            server_name: None,
            tls_insecure: false,
        };
        let id = base.derived_id()?.to_string();
        let label = if base.label.is_empty() {
            format!("{} {}", kind.as_str(), base.endpoint.label())
        } else {
            base.label.clone()
        };
        let credentials = match (username, password) {
            (Some(username), password) => {
                let username = username.trim().to_owned();
                if username.is_empty() {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "proxy username must not be empty",
                    ));
                }
                Some(ProxyCredentials::new(
                    username,
                    password.unwrap_or_default(),
                )?)
            }
            (None, Some(password)) if !password.is_empty() => {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "proxy password requires a username",
                ))
            }
            (None, _) => None,
        };
        let reference = credentials.as_ref().map(|_| format!("gateway/{id}"));
        let mut gateway = self.config.lock().await.gateway.clone();
        let existing = gateway.outbounds.iter().find(|item| item.id == id).cloned();
        let enabled = existing
            .as_ref()
            .map(|outbound| outbound.enabled)
            .unwrap_or(true);
        gateway.outbounds.retain(|item| item.id != id);
        gateway.outbounds.push(GatewayOutboundConfig {
            id: id.clone(),
            label,
            enabled,
            secret_reference: reference.clone(),
            ..base
        });
        if let (Some(reference), Some(credentials)) = (&reference, credentials.as_ref()) {
            let secret = credentials.to_secret();
            self.gateway_secrets.set(reference, &secret).await?;
        }
        let result = self.set_gateway_config(gateway).await;
        if result.is_ok() {
            if let Some(previous) = existing.and_then(|outbound| outbound.secret_reference) {
                if Some(&previous) != reference.as_ref() {
                    let _ = self.gateway_secrets.delete(&previous).await;
                }
            }
        }
        result
    }

    pub async fn gateway_add_shadowsocks(
        &self,
        label: String,
        host: String,
        port: u16,
        method: String,
        password: String,
    ) -> Result<GatewayView, MeshError> {
        let password = Zeroizing::new(password);
        let endpoint = ProxyEndpoint { host, port };
        // Validate the cipher and key derivation before persisting anything.
        ShadowsocksClient::new(&endpoint, &method, &password, Duration::from_secs(1))?;
        let base = GatewayOutboundConfig {
            id: String::new(),
            label: label.trim().to_owned(),
            kind: GatewayOutboundKind::Shadowsocks,
            endpoint,
            method: Some(method),
            secret_reference: None,
            enabled: true,
            subscription_id: None,
            server_name: None,
            tls_insecure: false,
        };
        let id = base.derived_id()?.to_string();
        let reference = format!("gateway/{id}");
        let label = if base.label.is_empty() {
            format!("Shadowsocks {}", base.endpoint.label())
        } else {
            base.label.clone()
        };
        self.gateway_secrets.set(&reference, &password).await?;
        let mut gateway = self.config.lock().await.gateway.clone();
        let enabled = gateway
            .outbounds
            .iter()
            .find(|outbound| outbound.id == id)
            .map(|outbound| outbound.enabled)
            .unwrap_or(true);
        gateway.outbounds.retain(|outbound| outbound.id != id);
        gateway.outbounds.push(GatewayOutboundConfig {
            id,
            label,
            enabled,
            secret_reference: Some(reference.clone()),
            ..base
        });
        if let Err(error) = self.persist_gateway_config(gateway.clone()).await {
            let _ = self.gateway_secrets.delete(&reference).await;
            return Err(error);
        }
        let applied = self.gateway.apply(gateway).await;
        let view = self.gateway_view().await;
        applied.map(|_| view)
    }

    pub async fn gateway_import_node(
        &self,
        link: String,
        label: Option<String>,
    ) -> Result<GatewayView, MeshError> {
        let node = subscription::parse_node_link(&link)?;
        let override_label = label.filter(|value| !value.trim().is_empty());
        match node.kind {
            SubscriptionNodeKind::Shadowsocks => {
                let method = node.method.clone().ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "Shadowsocks 节点缺少加密方式",
                    )
                })?;
                let password = node
                    .password()
                    .ok_or_else(|| {
                        MeshError::with_context(
                            ErrorCode::InvalidConfiguration,
                            "Shadowsocks 节点缺少密码",
                        )
                    })?
                    .to_owned();
                self.gateway_add_shadowsocks(
                    override_label.unwrap_or_else(|| node.label.clone()),
                    node.endpoint.host.clone(),
                    node.endpoint.port,
                    method,
                    password,
                )
                .await
            }
            SubscriptionNodeKind::HttpConnect | SubscriptionNodeKind::Socks5 => {
                self.gateway_add_proxy_with_auth(
                    override_label.unwrap_or_else(|| node.label.clone()),
                    node.kind.as_str().to_owned(),
                    node.endpoint.host.clone(),
                    node.endpoint.port,
                    node.username.clone(),
                    node.password().map(ToOwned::to_owned),
                )
                .await
            }
        }
    }

    pub async fn gateway_import_access_key(
        &self,
        link: String,
        label: Option<String>,
    ) -> Result<GatewayView, MeshError> {
        self.gateway_import_node(link, label).await
    }

    async fn fetch_subscription(&self, url: &str) -> Result<Vec<u8>, MeshError> {
        let url = url.trim();
        if url.is_empty()
            || url.len() > 8192
            || url.chars().any(char::is_whitespace)
            || !(url.starts_with("http://") || url.starts_with("https://"))
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "订阅 URL 必须是 http:// 或 https:// 地址",
            ));
        }
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(10))
            .redirect(reqwest::redirect::Policy::limited(5))
            .user_agent("MeshVia/0.1")
            .build()
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::InternalError,
                    format!("creating the subscription client failed: {error}"),
                )
            })?;
        let response = client.get(url).send().await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("订阅请求失败: {}", error.without_url()),
            )
        })?;
        if !response.status().is_success() {
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("订阅服务器返回 HTTP {}", response.status().as_u16()),
            ));
        }
        if response
            .content_length()
            .is_some_and(|length| length > subscription::MAX_SUBSCRIPTION_BYTES as u64)
        {
            return Err(MeshError::with_context(
                ErrorCode::FrameTooLarge,
                "订阅内容超过 2 MiB 上限",
            ));
        }
        let bytes = response.bytes().await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("读取订阅内容失败: {}", error.without_url()),
            )
        })?;
        if bytes.len() > subscription::MAX_SUBSCRIPTION_BYTES {
            return Err(MeshError::with_context(
                ErrorCode::FrameTooLarge,
                "订阅内容超过 2 MiB 上限",
            ));
        }
        Ok(bytes.to_vec())
    }

    fn next_subscription_preview_id(&self) -> String {
        format!(
            "preview-{}-{}",
            now_ms(),
            self.next_gateway_subscription_seq
                .fetch_add(1, Ordering::SeqCst)
                + 1
        )
    }

    fn prune_pending_subscriptions(&self) {
        let now = now_ms();
        let mut pending = self
            .pending_subscriptions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        pending.retain(|_, preview| now.saturating_sub(preview.created_at_ms) < 30 * 60 * 1000);
        while pending.len() >= 8 {
            let Some(oldest) = pending.keys().next().cloned() else {
                break;
            };
            pending.remove(&oldest);
        }
    }

    pub async fn gateway_preview_subscription(
        &self,
        url: Option<String>,
        text: Option<String>,
    ) -> Result<SubscriptionPreview, MeshError> {
        let url = url
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        let text = text.filter(|value| !value.trim().is_empty());
        let (source_display, url_value, bytes) = match (url, text) {
            (Some(url), None) => {
                let bytes = self.fetch_subscription(&url).await?;
                (
                    redact_subscription_url(&url),
                    Some(Zeroizing::new(url)),
                    bytes,
                )
            }
            (None, Some(text)) => ("粘贴内容".to_owned(), None, text.into_bytes()),
            (Some(_), Some(_)) => {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "订阅只能使用 URL 或粘贴内容其中一种来源",
                ))
            }
            (None, None) => {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "请输入订阅 URL 或粘贴订阅内容",
                ))
            }
        };
        let mut text = String::from_utf8(bytes.clone()).map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidConfiguration, "订阅内容不是 UTF-8 文本")
        })?;
        if text.starts_with('\u{feff}') {
            text = text.trim_start_matches('\u{feff}').to_owned();
        }
        let parsed = subscription::parse_subscription(&text)?;
        let nodes = parsed
            .nodes
            .iter()
            .map(|node| SubscriptionNodePreview {
                label: node.label.clone(),
                kind: node.kind.as_str().to_owned(),
                endpoint: node.endpoint.clone(),
                method: node.method.clone(),
                has_credentials: node.has_credentials(),
            })
            .collect();
        let preview_id = self.next_subscription_preview_id();
        let preview = SubscriptionPreview {
            preview_id: preview_id.clone(),
            source: source_display.clone(),
            format: parsed.format.as_str().to_owned(),
            nodes,
            unsupported: parsed.unsupported.clone(),
            bytes: bytes.len(),
        };
        self.prune_pending_subscriptions();
        self.pending_subscriptions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                preview_id,
                PendingSubscription {
                    created_at_ms: now_ms(),
                    source_display,
                    url: url_value,
                    parsed,
                },
            );
        Ok(preview)
    }

    pub async fn gateway_apply_subscription(
        &self,
        preview_id: &str,
        name: String,
        subscription_id: Option<String>,
    ) -> Result<SubscriptionApplyResult, MeshError> {
        let pending = self
            .pending_subscriptions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(preview_id)
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "订阅预览已过期，请重新预览",
                )
            })?;
        let valid = pending.parsed.nodes.len();
        let unsupported = pending.parsed.unsupported.len();
        let view = self
            .apply_parsed_subscription(
                name,
                subscription_id,
                pending.source_display,
                pending.url,
                pending.parsed,
            )
            .await?;
        Ok(SubscriptionApplyResult {
            view,
            valid,
            unsupported,
        })
    }

    pub async fn gateway_refresh_subscription(
        &self,
        id: &str,
    ) -> Result<SubscriptionApplyResult, MeshError> {
        let subscription = {
            let config = self.config.lock().await;
            config
                .gateway
                .subscriptions
                .iter()
                .find(|subscription| subscription.id == id)
                .cloned()
                .ok_or_else(|| {
                    MeshError::with_context(ErrorCode::InvalidConfiguration, "订阅不存在")
                })?
        };
        let reference = subscription.url_reference.as_deref().ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "该订阅使用粘贴内容创建，没有可刷新的 URL",
            )
        })?;
        let url = self.gateway_secrets.resolve(reference).await?;
        let bytes = self.fetch_subscription(&url).await?;
        let text = String::from_utf8(bytes).map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidConfiguration, "订阅内容不是 UTF-8 文本")
        })?;
        let parsed = subscription::parse_subscription(text.trim_start_matches('\u{feff}'))?;
        let valid = parsed.nodes.len();
        let unsupported = parsed.unsupported.len();
        let view = self
            .apply_parsed_subscription(
                subscription.name,
                Some(subscription.id),
                subscription
                    .source
                    .unwrap_or_else(|| "订阅地址（已脱敏）".to_owned()),
                Some(url),
                parsed,
            )
            .await?;
        Ok(SubscriptionApplyResult {
            view,
            valid,
            unsupported,
        })
    }

    pub async fn gateway_delete_subscription(&self, id: &str) -> Result<GatewayView, MeshError> {
        let mut gateway = self.config.lock().await.gateway.clone();
        let subscription = gateway
            .subscriptions
            .iter()
            .find(|subscription| subscription.id == id)
            .cloned()
            .ok_or_else(|| {
                MeshError::with_context(ErrorCode::InvalidConfiguration, "订阅不存在")
            })?;
        let node_ids: BTreeSet<String> = gateway
            .outbounds
            .iter()
            .filter(|outbound| outbound.subscription_id.as_deref() == Some(id))
            .map(|outbound| outbound.id.clone())
            .collect();
        if gateway
            .default_outbound
            .as_ref()
            .is_some_and(|default| node_ids.contains(default))
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "默认出口仍在该订阅中，请先切换默认出口",
            ));
        }
        if matches!(&gateway.default_target, RuleTarget::Outbound { id } if node_ids.contains(id)) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "默认规则仍引用该订阅的节点，请先修改默认规则",
            ));
        }
        if let Some(rule) = gateway.rules.iter().find(
            |rule| matches!(&rule.target, RuleTarget::Outbound { id } if node_ids.contains(id)),
        ) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("规则 {} 仍引用该订阅的节点，请先修改规则", rule.id),
            ));
        }
        let removed: Vec<GatewayOutboundConfig> = gateway
            .outbounds
            .iter()
            .filter(|outbound| outbound.subscription_id.as_deref() == Some(id))
            .cloned()
            .collect();
        gateway
            .outbounds
            .retain(|outbound| outbound.subscription_id.as_deref() != Some(id));
        gateway
            .subscriptions
            .retain(|subscription| subscription.id != id);
        let view = self.set_gateway_config(gateway).await?;
        for outbound in removed {
            if let Some(reference) = outbound.secret_reference {
                let _ = self.gateway_secrets.delete(&reference).await;
            }
        }
        if let Some(reference) = subscription.url_reference {
            let _ = self.gateway_secrets.delete(&reference).await;
        }
        Ok(view)
    }

    async fn restore_secret_backups(&self, backups: &[(String, Option<Zeroizing<String>>)]) {
        for (reference, previous) in backups.iter().rev() {
            match previous {
                Some(secret) => {
                    let _ = self.gateway_secrets.set(reference, secret).await;
                }
                None => {
                    let _ = self.gateway_secrets.delete(reference).await;
                }
            }
        }
    }

    async fn apply_parsed_subscription(
        &self,
        name: String,
        subscription_id: Option<String>,
        source_display: String,
        url: Option<Zeroizing<String>>,
        parsed: ParsedSubscription,
    ) -> Result<GatewayView, MeshError> {
        let name = name.trim().to_owned();
        if name.is_empty() || name.chars().count() > 64 || name.chars().any(char::is_control) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "订阅名称必须为 1..=64 个字符",
            ));
        }
        if parsed.nodes.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "订阅中没有可用节点，保留上一份配置",
            ));
        }
        let gateway = self.config.lock().await.gateway.clone();
        let subscription_id = match subscription_id {
            Some(id) => {
                if !gateway
                    .subscriptions
                    .iter()
                    .any(|subscription| subscription.id == id)
                {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "要更新的订阅不存在",
                    ));
                }
                id
            }
            None => format!(
                "sub-{}-{}",
                now_ms(),
                self.next_gateway_subscription_seq
                    .fetch_add(1, Ordering::SeqCst)
                    + 1
            ),
        };
        let old_nodes: Vec<GatewayOutboundConfig> = gateway
            .outbounds
            .iter()
            .filter(|outbound| outbound.subscription_id.as_deref() == Some(&subscription_id))
            .cloned()
            .collect();
        let old_ids: BTreeSet<String> = old_nodes
            .iter()
            .map(|outbound| outbound.id.clone())
            .collect();
        let mut prepared = Vec::with_capacity(parsed.nodes.len());
        let mut new_ids = BTreeSet::new();
        for node in &parsed.nodes {
            let prepared_node =
                prepare_parsed_node(node, None, Some(subscription_id.clone()), true)?;
            let mut prepared_node = prepared_node;
            if let Some(existing) = old_nodes
                .iter()
                .find(|existing| existing.id == prepared_node.config.id)
            {
                prepared_node.config.enabled = existing.enabled;
            }
            if !new_ids.insert(prepared_node.config.id.clone()) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "订阅中出现重复节点，未更新",
                ));
            }
            if gateway.outbounds.iter().any(|outbound| {
                outbound.id == prepared_node.config.id
                    && outbound.subscription_id.as_deref() != Some(&subscription_id)
            }) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!(
                        "订阅节点 {} 与已有手动节点冲突，未更新",
                        prepared_node.config.label
                    ),
                ));
            }
            prepared.push(prepared_node);
        }
        let removed_ids: BTreeSet<String> = old_ids.difference(&new_ids).cloned().collect();
        if gateway
            .default_outbound
            .as_ref()
            .is_some_and(|default| removed_ids.contains(default))
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "新订阅不再包含当前默认出口；请先切换默认出口再更新订阅",
            ));
        }
        if matches!(&gateway.default_target, RuleTarget::Outbound { id } if removed_ids.contains(id))
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "新订阅不再包含默认规则引用的节点；未更新订阅",
            ));
        }
        if let Some(rule) = gateway.rules.iter().find(
            |rule| matches!(&rule.target, RuleTarget::Outbound { id } if removed_ids.contains(id)),
        ) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("新订阅不再包含规则 {} 引用的节点；未更新订阅", rule.id),
            ));
        }
        let mut next = gateway.clone();
        next.outbounds
            .retain(|outbound| outbound.subscription_id.as_deref() != Some(&subscription_id));
        next.outbounds
            .extend(prepared.iter().map(|node| node.config.clone()));
        let url_reference = url
            .as_ref()
            .map(|_| format!("gateway/subscription/{subscription_id}/url"));
        let old_url_reference = gateway
            .subscriptions
            .iter()
            .find(|subscription| subscription.id == subscription_id)
            .and_then(|subscription| subscription.url_reference.clone());
        let entry = GatewaySubscriptionConfig {
            id: subscription_id.clone(),
            name,
            source: Some(source_display),
            url_reference: url_reference.clone(),
            updated_at_ms: now_ms(),
        };
        if let Some(existing) = next
            .subscriptions
            .iter_mut()
            .find(|subscription| subscription.id == subscription_id)
        {
            *existing = entry;
        } else {
            next.subscriptions.push(entry);
        }
        let mut backups: Vec<(String, Option<Zeroizing<String>>)> = Vec::new();
        let mut new_refs = BTreeSet::new();
        for node in &prepared {
            if let Some((reference, secret)) = &node.secret {
                if !new_refs.insert(reference.clone()) {
                    continue;
                }
                backups.push((
                    reference.clone(),
                    self.gateway_secrets.resolve(reference).await.ok(),
                ));
                if let Err(error) = self.gateway_secrets.set(reference, secret).await {
                    self.restore_secret_backups(&backups).await;
                    return Err(error);
                }
            }
        }
        if let (Some(reference), Some(url)) = (&url_reference, url.as_ref()) {
            backups.push((
                reference.clone(),
                self.gateway_secrets.resolve(reference).await.ok(),
            ));
            if let Err(error) = self.gateway_secrets.set(reference, url).await {
                self.restore_secret_backups(&backups).await;
                return Err(error);
            }
        }
        match self.set_gateway_config(next).await {
            Ok(view) => {
                for old in &old_nodes {
                    if let Some(reference) = &old.secret_reference {
                        if !new_refs.contains(reference) {
                            let _ = self.gateway_secrets.delete(reference).await;
                        }
                    }
                }
                if let Some(old_reference) = old_url_reference {
                    if Some(&old_reference) != url_reference.as_ref() {
                        let _ = self.gateway_secrets.delete(&old_reference).await;
                    }
                }
                Ok(view)
            }
            Err(error) => {
                // Keep the last usable configuration when an update fails,
                // including the node and URL secrets that belonged to it.
                let _ = self.persist_gateway_config(gateway.clone()).await;
                let _ = self.gateway.apply(gateway).await;
                self.restore_secret_backups(&backups).await;
                Err(error)
            }
        }
    }

    pub async fn gateway_remove_outbound(&self, id: &str) -> Result<GatewayView, MeshError> {
        let mut gateway = self.config.lock().await.gateway.clone();
        if let Some(rule) = gateway.rules.iter().find(|rule| {
            matches!(&rule.target, RuleTarget::Outbound { id: reference } if reference == id)
        }) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("规则 {} 仍引用此节点，请先修改或删除该规则", rule.id),
            ));
        }
        if matches!(&gateway.default_target, RuleTarget::Outbound { id: reference } if reference == id)
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "默认规则仍引用此节点，请先修改默认规则",
            ));
        }
        let removed = gateway
            .outbounds
            .iter()
            .position(|outbound| outbound.id == id)
            .map(|index| gateway.outbounds.remove(index))
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "gateway outbound is not configured",
                )
            })?;
        if gateway.default_outbound.as_deref() == Some(id) {
            gateway.default_outbound = None;
        }
        self.persist_gateway_config(gateway.clone()).await?;
        let applied = self.gateway.apply(gateway).await;
        if let Some(reference) = removed.secret_reference {
            self.gateway_secrets.delete(&reference).await?;
        }
        let view = self.gateway_view().await;
        applied.map(|_| view)
    }

    pub async fn gateway_probe_outbound(
        &self,
        id: Option<String>,
        target: Option<String>,
    ) -> Result<GatewayProbe, MeshError> {
        let target = match target
            .as_deref()
            .map(str::trim)
            .filter(|value| !value.is_empty())
        {
            Some(value) => parse_probe_target(value)?,
            None => default_probe_target(),
        };
        let config = self.config.lock().await.gateway.clone();
        self.gateway
            .probe_outbound(&config, id.as_deref(), &target)
            .await
    }

    /// What the bounded watcher currently observes. This never authorizes or
    /// enables anything; `adopted_outbound` is populated only when the user
    /// already adopted the endpoint.
    pub async fn gateway_discovery(&self) -> GatewayDiscoveryView {
        let config = self.config.lock().await.gateway.clone();
        self.proxy_watch.view(&config).await
    }

    /// Explicit adoption of one verified candidate. The endpoint must have
    /// passed a real handshake for the requested protocol. Adoption enables
    /// the node but deliberately does not make it the default exit.
    pub async fn gateway_adopt_discovered(
        &self,
        candidate_id: &str,
        protocol: &str,
    ) -> Result<GatewayView, MeshError> {
        let kind = match protocol {
            "http_connect" | "http" => GatewayOutboundKind::HttpConnect,
            "https_proxy" | "https" => GatewayOutboundKind::HttpsProxy,
            "socks5" | "socks" => GatewayOutboundKind::Socks5,
            other => {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("unsupported candidate protocol {other:?}"),
                ))
            }
        };
        let candidate = self
            .proxy_watch
            .candidate(candidate_id)
            .await
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "the discovered proxy is no longer present",
                )
            })?;
        if !candidate
            .protocols
            .iter()
            .any(|verified| verified == kind.as_str())
        {
            return Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                "the discovered proxy has not passed a real handshake for this protocol",
            ));
        }
        let label = if candidate.label.trim().is_empty() {
            format!("{} {}", kind.as_str(), candidate.endpoint.label())
        } else {
            candidate.label.clone()
        };
        let base = GatewayOutboundConfig {
            id: String::new(),
            label,
            kind,
            endpoint: candidate.endpoint.clone(),
            method: None,
            secret_reference: None,
            enabled: true,
            subscription_id: None,
            server_name: None,
            tls_insecure: false,
        };
        let id = base.derived_id()?.to_string();
        let mut gateway = self.config.lock().await.gateway.clone();
        if let Some(existing) = gateway.outbounds.iter_mut().find(|item| item.id == id) {
            existing.enabled = true;
            existing.label = base.label.clone();
        } else {
            gateway.outbounds.push(GatewayOutboundConfig {
                id: id.clone(),
                ..base
            });
        }
        // Never set `default_outbound` here: a newly discovered proxy must not
        // silently become the exit for traffic the user did not route to it.
        self.set_gateway_config(gateway.clone()).await?;
        // `apply` probes the current default, not necessarily this node. Do a
        // real probe now so the registry health for the adopted node is
        // evidence, not a declaration.
        let _ = self
            .gateway
            .probe_outbound(&gateway, Some(&id), &default_probe_target())
            .await;
        Ok(self.gateway_view().await)
    }

    async fn persist_gateway_config(&self, gateway: GatewayConfig) -> Result<(), MeshError> {
        gateway.validate()?;
        let mut config = self.config.lock().await;
        let previous = config.gateway.clone();
        config.gateway = gateway;
        if let Err(error) = config.save(&self.config_path) {
            config.gateway = previous;
            return Err(error);
        }
        Ok(())
    }

    /// Change how controller HTTP traffic selects its egress. The policy is
    /// applied to the next controller request; a saved policy is authoritative.
    pub async fn set_control_plane_proxy(
        &self,
        policy: ControlPlaneNetworkPolicy,
    ) -> Result<(), MeshError> {
        policy.validate()?;
        {
            let mut config = self.config.lock().await;
            config.control_plane_proxy = policy;
            config.save(&self.config_path)?;
        }
        *self
            .controller_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        let _ = self.refresh_directory().await;
        Ok(())
    }

    pub async fn set_stun_server(&self, server: Option<String>) -> Result<(), MeshError> {
        let server = server
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        if let Some(value) = &server {
            if value.len() > 255 || !value.contains(':') || value.chars().any(char::is_whitespace) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "STUN server must be HOST:PORT",
                ));
            }
            let mut parts = value.rsplitn(2, ':');
            let port = parts.next().and_then(|port| port.parse::<u16>().ok());
            if !matches!(port, Some(port) if port != 0) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    "STUN server port is invalid",
                ));
            }
        }
        let mut config = self.config.lock().await;
        let enabled = server.is_some();
        config.stun_server = server;
        // The legacy setter with `None` was an explicit opt-out; preserve that
        // intent instead of silently enabling the new defaults.
        config.stun_enabled = Some(enabled);
        config.save(&self.config_path)
    }

    /// Enables or disables built-in STUN discovery when no explicit server is
    /// configured. This is surfaced as an advanced network setting.
    pub async fn set_stun_discovery(&self, enabled: bool) -> Result<(), MeshError> {
        let mut config = self.config.lock().await;
        config.stun_enabled = Some(enabled);
        config.save(&self.config_path)
    }

    pub(crate) async fn controller_client(&self) -> Result<Arc<ControllerClient>, MeshError> {
        let config = self.config.lock().await;
        let controller = config.controller.clone().ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::ControllerUnavailable,
                "no controller is configured",
            )
        })?;
        drop(config);
        let pin: [u8; 32] = hex::decode(&controller.pinned_public_hex)
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?
            .try_into()
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?;
        let policy = self.config.lock().await.control_plane_proxy.clone();
        ControllerClient::with_network_policy_and_resolver(
            controller.url,
            self.identity.identity(),
            Some(pin),
            policy,
            Some(self.endpoint_resolver.clone()),
        )
        .map(Arc::new)
    }

    /// Pin the built-in Controller only when the user has not chosen one.
    /// A custom Controller is never replaced by a default.
    pub async fn ensure_controller(
        &self,
        url: String,
        pinned_public_hex: String,
    ) -> Result<bool, MeshError> {
        if self.config.lock().await.controller.is_some() {
            return Ok(false);
        }
        self.set_controller(url, pinned_public_hex).await?;
        Ok(true)
    }

    /// Create the first computer's personal group. This is the one-click
    /// "start using MeshVia" path: the network name, ownership and local
    /// product marker are created together. A second computer must use
    /// `request_join` with a personal pairing code instead of calling this.
    pub async fn create_personal_group(&self, allow_exit: bool) -> Result<NetworkView, MeshError> {
        if self.config.lock().await.controller.is_none() {
            return Err(MeshError::with_context(
                ErrorCode::ControllerUnavailable,
                "a Controller must be configured before creating the personal group",
            ));
        }
        if let Some(existing) = self.config.lock().await.personal_network().cloned() {
            self.set_network_personal(existing.network_id, true).await?;
            if allow_exit {
                self.set_exit_provider_intent(true).await?;
            }
            let snapshot = self.snapshot().await;
            return snapshot
                .networks
                .into_iter()
                .find(|network| network.network_id == existing.network_id)
                .ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidStateTransition,
                        "the personal group is no longer present",
                    )
                });
        }
        // Network names are ASCII on the Controller; the UI localizes this
        // fixed name as "我的设备" based on the personal marker.
        let created = self.create_network("Personal Mesh".to_owned()).await?;
        {
            let mut config = self.config.lock().await;
            config.mark_personal(created.network_id);
            config.auto_connect = true;
            config.onboarding_complete = true;
            if allow_exit {
                config.exit_provider_enabled = true;
                // "Use this device for internet" is an everyday full-tunnel
                // action, not the bounded diagnostic scope. The provider data
                // plane still reports its real readiness separately.
                config.exit_provider_full_tunnel = true;
            }
            config.save(&self.config_path)?;
        }
        let _ = self.refresh_directory().await;
        // Publish the standing intent immediately. Waiting for the next 15 s
        // background tick makes the just-paired consumer see "no exit" even
        // though the owner already authorized it.
        if allow_exit {
            let _ = self.exit_provider_sync(created.network_id).await;
        }
        let snapshot = self.snapshot().await;
        snapshot
            .networks
            .into_iter()
            .find(|network| network.network_id == created.network_id)
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::InvalidStateTransition,
                    "the personal group was created but is missing from the snapshot",
                )
            })
    }

    /// Mark a joined network as this Mac's personal group. Used after the
    /// second computer's pairing request is approved; it does not change any
    /// Controller membership or permission.
    pub async fn set_network_personal(
        &self,
        network_id: NetworkId,
        personal: bool,
    ) -> Result<(), MeshError> {
        let mut config = self.config.lock().await;
        if config.network(network_id).is_none() {
            return Err(MeshError::with_context(
                ErrorCode::NetworkUnauthorized,
                "cannot mark a network that has not been joined",
            ));
        }
        if personal {
            config.mark_personal(network_id);
            config.auto_connect = true;
            config.onboarding_complete = true;
        } else if let Some(network) = config
            .networks
            .iter_mut()
            .find(|network| network.network_id == network_id)
        {
            network.personal = false;
        }
        config.save(&self.config_path)
    }

    async fn set_exit_provider_intent(&self, enabled: bool) -> Result<(), MeshError> {
        let mut config = self.config.lock().await;
        if config.exit_provider_enabled != enabled {
            config.exit_provider_enabled = enabled;
            config.save(&self.config_path)?;
        }
        Ok(())
    }

    /// Show a one-time personal pairing code and arm this Mac to approve the
    /// request it creates. The code is a short, typeable share code whose
    /// purpose is bound to the owner's existing personal network; only its
    /// hash reaches the Controller. The request is approved by the owner's
    /// app, which still writes the local trust record at admission time.
    pub async fn begin_personal_pairing(
        &self,
        network_id: NetworkId,
        allow_exit: bool,
    ) -> Result<PersonalPairingCodeView, MeshError> {
        self.require_joined(network_id).await?;
        self.set_network_personal(network_id, true).await?;
        let code = self
            .share_set_code(SharePurpose::Personal, Some(network_id))
            .await?;
        let code_value = code.code.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidStateTransition,
                "personal pairing code was not generated",
            )
        })?;
        let expires_at_ms = now_ms().saturating_add(15 * 60 * 1000);
        {
            let mut config = self.config.lock().await;
            config.personal_pairing = Some(PersonalPairing {
                network_id,
                expires_at_ms,
                code: Some(code_value.clone()),
                allow_exit,
            });
            config.exit_provider_enabled = allow_exit;
            config.exit_provider_full_tunnel = allow_exit;
            config.save(&self.config_path)?;
        }
        if allow_exit {
            // Make the offer discoverable before the second Mac finishes its
            // join, so its first one-click exit does not race the background
            // provider refresh.
            let _ = self.exit_provider_sync(network_id).await;
        }
        Ok(PersonalPairingCodeView {
            network_id,
            code: code_value,
            expires_at_ms,
        })
    }

    pub async fn cancel_personal_pairing(&self) -> Result<(), MeshError> {
        let code = {
            let config = self.config.lock().await;
            config.personal_pairing_code.clone()
        };
        if code.is_some() {
            let _ = self.share_clear_code(Some(SharePurpose::Personal)).await;
        }
        let mut config = self.config.lock().await;
        if config.clear_personal_pairing() {
            config.save(&self.config_path)?;
        }
        Ok(())
    }

    pub async fn join_personal_status(
        &self,
        network: NetworkId,
        pending_id: String,
    ) -> Result<JoinProgress, MeshError> {
        let progress = self.join_status(network, pending_id).await?;
        if progress.status == "approved" {
            self.set_network_personal(network, true).await?;
        }
        Ok(progress)
    }

    /// Approve the pending personal pairing request created by the short code
    /// this Mac just displayed. The code is one-time: after approval it is
    /// cleared, so a leaked old code cannot add another device.
    async fn process_personal_pairing(&self) {
        let (pairing, code_created_at_ms) = {
            let config = self.config.lock().await;
            (
                config.active_personal_pairing(now_ms()).cloned(),
                config.personal_pairing_code_created_at_ms,
            )
        };
        let Some(pairing) = pairing else {
            let stale_code = {
                let mut config = self.config.lock().await;
                let stale = config.personal_pairing_code.is_some();
                if config.clear_personal_pairing() {
                    let _ = config.save(&self.config_path);
                }
                stale
            };
            if stale_code {
                // An expired pairing code must not remain a valid lookup: the
                // requester would wait forever for an approval that will never
                // happen. Clear the local copy even if the Controller is
                // temporarily unreachable; the code is spendable only once.
                let _ = self.share_clear_code(Some(SharePurpose::Personal)).await;
                self.clear_personal_code_local().await;
            }
            return;
        };
        if self
            .config
            .lock()
            .await
            .network(pairing.network_id)
            .is_none()
        {
            let mut config = self.config.lock().await;
            config.clear_personal_pairing();
            let _ = config.save(&self.config_path);
            return;
        }
        let view = self.share_view().await;
        let Some(request) = latest_personal_request_after(&view.pending, code_created_at_ms) else {
            return;
        };
        let mut services = vec![
            ShareService::Terminal,
            ShareService::Files,
            ShareService::Desktop,
        ];
        if pairing.allow_exit {
            services.push(ShareService::Exit);
        }
        let approved = self
            .share_approve(request.request_id.clone(), services)
            .await
            .is_ok();
        if approved {
            let _ = self.cancel_personal_pairing().await;
        }
    }

    pub async fn create_network(&self, name: String) -> Result<NetworkView, MeshError> {
        if name.trim().is_empty() || name.chars().count() > 64 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "network name must be 1..=64 characters",
            ));
        }
        let client = self.controller_client().await?;
        let device_name = self.config.lock().await.device_name.clone();
        let device = self.identity.identity().record(device_name);
        let created = client.create_network(name.trim(), device).await?;
        let joined = JoinedNetwork {
            network_id: created.network.network_id,
            name: created.network.name.clone(),
            role: created.network.role.clone(),
            joined_at_ms: created.network.created_at_ms,
            personal: false,
        };
        {
            let mut config = self.config.lock().await;
            config
                .networks
                .retain(|network| network.network_id != joined.network_id);
            config.networks.push(joined.clone());
            config.save(&self.config_path)?;
        }
        let _ = self.refresh_directory().await;
        Ok(NetworkView {
            network_id: joined.network_id,
            name: joined.name,
            role: joined.role,
            joined_at_ms: joined.joined_at_ms,
            members: Vec::new(),
        })
    }

    pub async fn create_invite(&self, network: NetworkId) -> Result<InviteView, MeshError> {
        self.require_joined(network).await?;
        let client = self.controller_client().await?;
        let invite = client.create_invite(network).await?;
        Ok(InviteView {
            network_id: invite.network_id,
            code: invite.invite_code,
            expires_at_ms: invite.expires_at_ms,
        })
    }

    pub async fn request_join(&self, invite_code: String) -> Result<JoinProgress, MeshError> {
        let code = InviteCode::decode(&invite_code)?;
        let client = self.controller_client().await?;
        let device_name = self.config.lock().await.device_name.clone();
        let device = self.identity.identity().record(device_name.clone());
        let response = client
            .join(meshvia_connect::control::JoinRequest {
                invite_code,
                device,
                display_name: device_name,
            })
            .await?;
        if response.network_id != code.network_id {
            return Err(MeshError::with_context(
                ErrorCode::ControllerRejected,
                "join response is for a different network",
            ));
        }
        Ok(JoinProgress {
            network_id: response.network_id,
            pending_id: response.pending_id,
            status: response.status,
            network_name: None,
        })
    }

    pub async fn join_status(
        &self,
        network: NetworkId,
        pending_id: String,
    ) -> Result<JoinProgress, MeshError> {
        let client = self.controller_client().await?;
        let response = client.join_status(network, pending_id.clone()).await?;
        if response.status == "approved" {
            let name = response
                .network
                .as_ref()
                .map(|network| network.name.clone())
                .unwrap_or_else(|| "network".to_owned());
            let role = response
                .network
                .as_ref()
                .map(|network| network.role.clone())
                .unwrap_or_else(|| "member".to_owned());
            let joined_at_ms = response
                .network
                .as_ref()
                .map(|network| network.created_at_ms)
                .unwrap_or_else(now_ms);
            {
                let mut config = self.config.lock().await;
                if config.network(network).is_none() {
                    config.networks.push(JoinedNetwork {
                        network_id: network,
                        name: name.clone(),
                        role,
                        joined_at_ms,
                        personal: false,
                    });
                    config.save(&self.config_path)?;
                }
            }
            let _ = self.refresh_directory().await;
            self.trust_current_members(network).await;
            return Ok(JoinProgress {
                network_id: network,
                pending_id,
                status: response.status,
                network_name: Some(name),
            });
        }
        Ok(JoinProgress {
            network_id: network,
            pending_id,
            status: response.status,
            network_name: response.network.map(|network| network.name),
        })
    }

    pub async fn pending_joins(
        &self,
        network: NetworkId,
    ) -> Result<Vec<PendingJoinView>, MeshError> {
        self.require_joined(network).await?;
        let client = self.controller_client().await?;
        let pending = client.pending_joins(network).await?;
        Ok(pending
            .pending
            .into_iter()
            .map(|join: PendingJoinInfo| PendingJoinView {
                pending_id: join.pending_id,
                device_id: join.device.device_id.to_hex(),
                display_name: join.display_name,
                requested_at_ms: join.requested_at_ms,
            })
            .collect())
    }

    pub async fn approve_join(
        &self,
        network: NetworkId,
        pending_id: String,
    ) -> Result<(), MeshError> {
        self.require_joined(network).await?;
        let client = self.controller_client().await?;
        let approved = client.approve_join(network, pending_id).await?;
        {
            let mut config = self.config.lock().await;
            config.trust(network, &approved.member);
            self.access.update(&config);
            config.save(&self.config_path)?;
        }
        let _ = self.refresh_directory().await;
        Ok(())
    }

    pub async fn reject_join(
        &self,
        network: NetworkId,
        pending_id: String,
    ) -> Result<(), MeshError> {
        self.require_joined(network).await?;
        let client = self.controller_client().await?;
        client.reject_join(network, pending_id).await?;
        Ok(())
    }

    pub async fn voice_room(
        &self,
        request: meshvia_connect::voice::VoiceRequest,
    ) -> Result<meshvia_connect::voice::VoiceResponse, MeshError> {
        use meshvia_connect::voice::{VOICE_PATH, VOICE_RESPONSE};

        self.require_joined(request.network_id).await?;
        self.controller_client()
            .await?
            .verified_control_request(VOICE_PATH, request, VOICE_RESPONSE)
            .await
    }

    pub async fn members_view(&self, network: NetworkId) -> Result<MembersView, MeshError> {
        let joined = self.require_joined(network).await?;
        let client = self.controller_client().await?;
        let members = client.members(network).await?;
        let overlay = assign_overlay(&members.members)?;
        let local_id = self.identity.identity().device_id();
        let session = self.status.get();
        let config = self.config.lock().await.clone();
        let alias_installed = self
            .ssh_alias
            .as_ref()
            .map(SshAliasConfig::include_installed)
            .unwrap_or(false);
        let alias_error = self
            .ssh_alias_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let views = members
            .members
            .iter()
            .map(|member| {
                let device_id = member.device.device_id;
                let is_local = device_id == local_id;
                let ssh =
                    self.ssh_profile_view(&config, device_id, alias_installed, alias_error.clone());
                let shared = config.shared_access(device_id);
                DeviceView {
                    network_id: network,
                    network_name: joined.name.clone(),
                    device_id: device_id.to_hex(),
                    display_name: member.device.display_name.clone(),
                    role: member.role.clone(),
                    is_local,
                    connected: !is_local
                        && session.peer == Some(device_id)
                        && matches!(
                            session.state,
                            SessionState::Connected | SessionState::Degraded
                        ),
                    trusted: config.is_trusted(network, device_id, &member.device.identity_public),
                    address_v4: overlay
                        .get(&device_id)
                        .map(|address| address.ipv4.to_string()),
                    address_v6: overlay
                        .get(&device_id)
                        .map(|address| address.ipv6.to_string()),
                    services: RemoteAccess::allowed_services(&config, device_id, now_ms()),
                    personal: joined.personal,
                    shared_direction: shared.map(|access| access.direction),
                    shared_services: shared
                        .map(|access| access.services.clone())
                        .unwrap_or_default(),
                    ssh,
                }
            })
            .collect();
        Ok(MembersView {
            network_id: network,
            name: members.network.name,
            role: members.network.role,
            epoch: members.network.epoch,
            lease_ttl_ms: members.lease_ttl_ms,
            members: views,
            revoked: members
                .revoked
                .iter()
                .map(|device| device.to_hex())
                .collect(),
            server_time_ms: members.server_time_ms,
        })
    }

    pub async fn revoke_device(
        &self,
        network: NetworkId,
        device: DeviceId,
    ) -> Result<(), MeshError> {
        self.require_joined(network).await?;
        let client = self.controller_client().await?;
        client.revoke(network, device).await?;
        {
            let mut config = self.config.lock().await;
            config
                .remote_grants
                .retain(|grant| grant.device_id != device);
            config.untrust(device);
            self.access.update(&config);
            config.save(&self.config_path)?;
        }
        if self.status.get().peer == Some(device) {
            self.disconnect().await?;
        }
        let _ = self.refresh_directory().await;
        Ok(())
    }

    pub async fn leave_network(&self, network: NetworkId) -> Result<(), MeshError> {
        let current = self.status.get();
        if current.network == Some(network)
            && matches!(
                current.state,
                SessionState::Connecting
                    | SessionState::Connected
                    | SessionState::Degraded
                    | SessionState::Reconnecting
            )
        {
            self.disconnect().await?;
        }
        let mut config = self.config.lock().await;
        config
            .networks
            .retain(|joined| joined.network_id != network);
        config
            .trusted_devices
            .retain(|trust| trust.network_id != network);
        config
            .shared_access
            .retain(|access| access.network_id != network);
        self.access.update(&config);
        config.save(&self.config_path)?;
        drop(config);
        self.directory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .members
            .remove(&network.to_hex());
        Ok(())
    }

    async fn require_joined(&self, network: NetworkId) -> Result<JoinedNetwork, MeshError> {
        self.config
            .lock()
            .await
            .network(network)
            .cloned()
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::NetworkUnauthorized,
                    "this network is not joined locally",
                )
            })
    }

    pub async fn refresh_directory(&self) -> Result<(), MeshError> {
        let networks = self.config.lock().await.networks.clone();
        let client = match self.controller_client().await {
            Ok(client) => client,
            Err(error) => {
                *self
                    .controller_error
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(error.clone());
                return Err(error);
            }
        };
        let mut updated = BTreeMap::new();
        let mut first_error = None;
        let mut revoked_networks = BTreeSet::new();
        for network in &networks {
            match client.members(network.network_id).await {
                Ok(members) => {
                    updated.insert(network.network_id.to_hex(), members.members);
                }
                Err(error) => {
                    if matches!(
                        error.code,
                        ErrorCode::DeviceRevoked | ErrorCode::NetworkUnauthorized
                    ) {
                        // The Controller is authoritative: this device is no
                        // longer a member. Remove stale local visibility and
                        // trust instead of showing a network that can never
                        // connect again. Re-pairing is a new explicit action.
                        revoked_networks.insert(network.network_id);
                    }
                    if first_error.is_none() {
                        first_error = Some(error);
                    }
                }
            }
        }
        if !revoked_networks.is_empty() {
            {
                let mut config = self.config.lock().await;
                config
                    .networks
                    .retain(|network| !revoked_networks.contains(&network.network_id));
                config
                    .trusted_devices
                    .retain(|trust| !revoked_networks.contains(&trust.network_id));
                config
                    .shared_access
                    .retain(|access| !revoked_networks.contains(&access.network_id));
                config.save(&self.config_path)?;
            }
            let known = {
                let mut directory = self
                    .directory
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner());
                for network in &revoked_networks {
                    directory.members.remove(&network.to_hex());
                }
                directory
                    .members
                    .values()
                    .flatten()
                    .map(|member| member.device.device_id.to_hex())
                    .collect::<BTreeSet<String>>()
            };
            let mut config = self.config.lock().await;
            config
                .remote_grants
                .retain(|grant| known.contains(&grant.device_id.to_hex()));
            self.access.update(&config);
            config.save(&self.config_path)?;
        }
        let known = {
            let mut directory = self
                .directory
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            for (network, members) in updated {
                directory.members.insert(network, members);
            }
            directory.refreshed_at_ms = now_ms();
            directory.error = first_error.clone();
            // A device that is no longer an active member of any joined
            // network loses its remote grants. This is a local safety cleanup;
            // the controller and macOS remain authoritative.
            if first_error.is_none() {
                Some(
                    directory
                        .members
                        .values()
                        .flatten()
                        .map(|member| member.device.device_id.to_hex())
                        .collect::<BTreeSet<String>>(),
                )
            } else {
                None
            }
        };
        if let Some(known) = known {
            let mut config = self.config.lock().await;
            let before = config.remote_grants.len();
            config
                .remote_grants
                .retain(|grant| known.contains(&grant.device_id.to_hex()));
            if config.remote_grants.len() != before {
                let _ = config.save(&self.config_path);
            }
            self.access.update(&config);
        }
        *self
            .controller_error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = first_error.clone();
        first_error.map_or(Ok(()), Err)
    }

    /// Record the explicit pairing decision for every current peer of a
    /// network we just joined or created. This runs only at those user-driven
    /// moments, never on a background refresh, so a later-added member is
    /// visible but remains untrusted until the user acts.
    async fn trust_current_members(&self, network: NetworkId) -> usize {
        let members = self
            .directory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .members
            .get(&network.to_hex())
            .cloned()
            .unwrap_or_default();
        let local = self.identity.identity().device_id();
        let mut config = self.config.lock().await;
        let mut added = 0;
        for member in &members {
            if member.device.device_id == local {
                continue;
            }
            if config.trust(network, member) == TrustChange::Added {
                added += 1;
            }
        }
        if added > 0 {
            let _ = config.save(&self.config_path);
        }
        self.access.update(&config);
        added
    }

    pub async fn trust_device(&self, device: DeviceId) -> Result<(), MeshError> {
        let (network, member) = self.member_snapshot(device)?;
        let mut config = self.config.lock().await;
        if config.trust(network, &member) == TrustChange::IdentityChanged {
            return Err(MeshError::with_context(
                ErrorCode::UntrustedDevice,
                "the device identity key changed; it must be paired again",
            ));
        }
        self.access.update(&config);
        config.save(&self.config_path)
    }

    pub async fn untrust_device(&self, device: DeviceId) -> Result<(), MeshError> {
        let mut config = self.config.lock().await;
        config.untrust(device);
        config.remove_shared_access(device);
        config
            .remote_grants
            .retain(|grant| grant.device_id != device);
        self.access.update(&config);
        config.save(&self.config_path)?;
        drop(config);
        if self.status.get().peer == Some(device) {
            self.disconnect().await?;
        }
        Ok(())
    }

    fn member_snapshot(&self, device: DeviceId) -> Result<(NetworkId, MemberInfo), MeshError> {
        let directory = self
            .directory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        for (network, members) in &directory.members {
            if let Some(member) = members
                .iter()
                .find(|member| member.device.device_id == device)
            {
                let network_id = self
                    .config
                    .try_lock()
                    .ok()
                    .and_then(|config| {
                        config
                            .networks
                            .iter()
                            .find(|joined| joined.network_id.to_hex() == *network)
                            .map(|joined| joined.network_id)
                    })
                    .ok_or_else(|| {
                        MeshError::with_context(
                            ErrorCode::NetworkUnauthorized,
                            "the device is not in a joined network",
                        )
                    })?;
                return Ok((network_id, member.clone()));
            }
        }
        Err(MeshError::with_context(
            ErrorCode::UntrustedDevice,
            "the device is not in the current member directory",
        ))
    }

    pub async fn complete_onboarding(&self) -> Result<(), MeshError> {
        let mut config = self.config.lock().await;
        config.onboarding_complete = true;
        config.save(&self.config_path)
    }

    pub async fn set_inbound_remote(&self, policy: InboundRemotePolicy) -> Result<(), MeshError> {
        let mut config = self.config.lock().await;
        config.inbound_remote = policy;
        config.inbound_remote_configured = true;
        self.access.update(&config);
        config.save(&self.config_path)
    }

    async fn session_context(&self) -> Result<(Vec<NetworkId>, Option<SessionContext>), MeshError> {
        let config = self.config.lock().await.clone();
        let networks: Vec<NetworkId> = config
            .networks
            .iter()
            .map(|network| network.network_id)
            .collect();
        if config.controller.is_none() || networks.is_empty() {
            return Ok((networks, None));
        }
        let client = self.controller_client().await?;
        let stun_server = resolve_stun_server(&config).await?;
        // `None` means auto-select. An explicit "system" keeps the previous
        // wildcard socket; a named interface must exist or the connect fails
        // instead of silently using another VPN's route.
        let underlay_interface = meshvia_connect::platform::select_underlay_interface(
            config.underlay_interface.as_deref(),
        )?
        .map(|interface| interface.name);
        let relay_wss_ca = config.relay_wss_ca.as_ref().map(PathBuf::from);
        Ok((
            networks,
            Some(SessionContext {
                identity: self.identity.identity(),
                client,
                helper: self.helper.clone(),
                access: self.access.clone(),
                stun_enabled: config.stun_enabled.unwrap_or(true),
                stun_server,
                underlay_interface,
                relay_wss_ca,
                endpoint_resolver: self.endpoint_resolver.clone(),
                status: self.status.clone(),
                diag: self.session_diag.clone(),
                negotiation: self.negotiation.clone(),
                exit_forwarding: self.exit_forwarding.clone(),
            }),
        ))
    }

    pub async fn connect(&self, network: NetworkId, peer: DeviceId) -> Result<(), MeshError> {
        self.min_offer_expiry_ms.store(0, Ordering::Relaxed);
        self.require_joined(network).await?;
        if peer == self.identity.identity().device_id() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "cannot connect to this device",
            ));
        }
        let (name, identity_public) = {
            let directory = self
                .directory
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let member = directory
                .members
                .get(&network.to_hex())
                .and_then(|members| {
                    members
                        .iter()
                        .find(|member| member.device.device_id == peer)
                })
                .ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::UntrustedDevice,
                        "the device is not in the current member directory",
                    )
                })?;
            (
                member.device.display_name.clone(),
                member.device.identity_public.clone(),
            )
        };
        {
            let config = self.config.lock().await;
            if !config.is_trusted(network, peer, &identity_public) {
                return Err(MeshError::with_context(
                    ErrorCode::UntrustedDevice,
                    "trust this device once before connecting",
                ));
            }
        }
        self.start_supervisor(network, peer, name).await
    }

    async fn start_supervisor(
        &self,
        network: NetworkId,
        peer: DeviceId,
        peer_name: String,
    ) -> Result<(), MeshError> {
        self.stop_supervisor().await;
        let (_, context) = self.session_context().await?;
        let Some(context) = context else {
            return Err(MeshError::with_context(
                ErrorCode::ControllerUnavailable,
                "configure a controller and join a network first",
            ));
        };
        let cancel = CancellationToken::new();
        let task = spawn_initiator(context, network, peer, peer_name, cancel.clone());
        *self.supervisor.lock().await = Some(SupervisorHandle { cancel, task });
        Ok(())
    }

    async fn stop_supervisor(&self) {
        // A user action (connect/disconnect/yield) also cancels an in-flight
        // replacement negotiation so it cannot commit after the decision.
        if let Some(cancel) = self.replacement.lock().await.clone() {
            cancel.cancel();
        }
        let handle = self.supervisor.lock().await.take();
        if let Some(handle) = handle {
            handle.cancel.cancel();
            let _ = tokio::time::timeout(Duration::from_secs(15), handle.task).await;
        }
    }

    pub async fn disconnect(&self) -> Result<(), MeshError> {
        self.min_offer_expiry_ms.store(0, Ordering::Relaxed);
        self.status.update(|view| {
            view.state = SessionState::Disconnecting;
        });
        if let Some(cancel) = self.active_cancel().lock().await.clone() {
            cancel.cancel();
        }
        self.stop_supervisor().await;
        self.status.clear_after_disconnect();
        Ok(())
    }

    async fn auto_connect_if_idle(&self) {
        let config = self.config.lock().await.clone();
        if !config.auto_connect {
            return;
        }
        let status = self.status.get();
        if status.desired
            || !matches!(status.state, SessionState::Idle | SessionState::Failed)
            || supervisor_busy(&*self.supervisor.lock().await)
        {
            return;
        }
        let local = self.identity.identity().device_id();
        let directory = self
            .directory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .members
            .clone();
        for network in &config.networks {
            let Some(members) = directory.get(&network.network_id.to_hex()) else {
                continue;
            };
            let mut peers: Vec<(DeviceId, String)> = members
                .iter()
                .filter(|member| {
                    member.device.device_id != local
                        && member.device.device_id > local
                        && config.is_trusted(
                            network.network_id,
                            member.device.device_id,
                            &member.device.identity_public,
                        )
                })
                .map(|member| (member.device.device_id, member.device.display_name.clone()))
                .collect();
            peers.sort_by_key(|(device, _)| *device);
            if let Some((peer, name)) = peers.into_iter().next() {
                let _ = self.start_supervisor(network.network_id, peer, name).await;
                return;
            }
        }
    }

    pub async fn grant_remote(
        &self,
        device: DeviceId,
        service: RemoteService,
        ttl_seconds: u64,
    ) -> Result<(), MeshError> {
        let mut config = self.config.lock().await;
        let known = self
            .directory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .members
            .values()
            .flatten()
            .any(|member| member.device.device_id == device);
        if !known {
            return Err(MeshError::with_context(
                ErrorCode::UntrustedDevice,
                "remote access can only be granted to a current network member",
            ));
        }
        let ttl = if ttl_seconds == 0 {
            DEFAULT_GRANT_TTL
        } else {
            Duration::from_secs(ttl_seconds.max(60))
        };
        RemoteAccess::grant(&mut config, device, service, now_ms(), ttl)?;
        self.access.update(&config);
        config.save(&self.config_path)
    }

    pub async fn revoke_remote(
        &self,
        device: DeviceId,
        service: RemoteService,
    ) -> Result<(), MeshError> {
        let mut config = self.config.lock().await;
        let changed = RemoteAccess::revoke(&mut config, device, service);
        if changed {
            self.access.update(&config);
            config.save(&self.config_path)?;
        }
        Ok(())
    }

    fn share_service_to_remote(service: ShareService) -> Option<RemoteService> {
        match service {
            ShareService::Terminal => Some(RemoteService::Terminal),
            ShareService::Files => Some(RemoteService::Files),
            ShareService::Desktop => Some(RemoteService::Desktop),
            ShareService::Exit => None,
        }
    }

    /// Create or rotate a short code. `Personal` is a one-time pairing code
    /// bound to the owner's existing personal network; `Shared` is the stable
    /// code used by "share this Mac". Only the code hash reaches the
    /// Controller. Rotating a code does not revoke existing access.
    pub async fn share_set_code(
        &self,
        purpose: SharePurpose,
        network_id: Option<NetworkId>,
    ) -> Result<ShareCodeView, MeshError> {
        let code = generate_share_code();
        let normalized = normalize_share_code_input(&code)?;
        let hash = share_code_hash(&normalized);
        let client = self.controller_client().await?;
        let device_name = self.config.lock().await.device_name.clone();
        let record = self.identity.identity().record(device_name);
        let response = client
            .set_share_code(record, hash, purpose, network_id)
            .await?;
        let mut config = self.config.lock().await;
        match purpose {
            SharePurpose::Shared => {
                config.share_code = Some(code.clone());
                config.share_code_created_at_ms = response.updated_at_ms;
            }
            SharePurpose::Personal => {
                config.personal_pairing_code = Some(code.clone());
                config.personal_pairing_code_created_at_ms = response.updated_at_ms;
            }
        }
        config.save(&self.config_path)?;
        Ok(ShareCodeView {
            configured: true,
            code: Some(code),
            created_at_ms: response.updated_at_ms,
        })
    }

    pub async fn share_clear_code(
        &self,
        purpose: Option<SharePurpose>,
    ) -> Result<ShareCodeView, MeshError> {
        if self.config.lock().await.controller.is_some() {
            let client = self.controller_client().await?;
            let device_name = self.config.lock().await.device_name.clone();
            let record = self.identity.identity().record(device_name);
            client.clear_share_code(record, purpose).await?;
        }
        let mut config = self.config.lock().await;
        let clear_shared = matches!(purpose, None | Some(SharePurpose::Shared));
        let clear_personal = matches!(purpose, None | Some(SharePurpose::Personal));
        if clear_shared {
            config.share_code = None;
            config.share_code_created_at_ms = 0;
        }
        if clear_personal {
            config.personal_pairing_code = None;
            config.personal_pairing_code_created_at_ms = 0;
            config.clear_personal_pairing();
        }
        config.save(&self.config_path)?;
        Ok(ShareCodeView {
            configured: config.share_code.is_some(),
            code: config.share_code.clone(),
            created_at_ms: config.share_code_created_at_ms,
        })
    }

    async fn clear_personal_code_local(&self) {
        let mut config = self.config.lock().await;
        config.personal_pairing_code = None;
        config.personal_pairing_code_created_at_ms = 0;
        config.clear_personal_pairing();
        let _ = config.save(&self.config_path);
    }

    pub async fn share_view(&self) -> ShareView {
        let (configured, code, created_at_ms, has_controller, device_name) = {
            let config = self.config.lock().await;
            (
                config.share_code.is_some(),
                config.share_code.clone(),
                config.share_code_created_at_ms,
                config.controller.is_some(),
                config.device_name.clone(),
            )
        };
        let mut pending = Vec::new();
        let mut error = None;
        if has_controller {
            let record = self.identity.identity().record(device_name);
            match self.controller_client().await {
                Ok(client) => match client.pending_share_requests(record).await {
                    Ok(response) => {
                        pending = response
                            .requests
                            .into_iter()
                            .map(|request| PendingShareView {
                                request_id: request.request_id,
                                requester_device_id: request.requester_device_id.to_hex(),
                                display_name: request.display_name,
                                purpose: request.purpose,
                                requested_at_ms: request.requested_at_ms,
                            })
                            .collect();
                    }
                    Err(failure) => error = Some(failure),
                },
                Err(failure) => error = Some(failure),
            }
        }
        ShareView {
            configured,
            code,
            created_at_ms,
            pending,
            error,
        }
    }

    /// Submit a short-code request. This only creates a pending request; it
    /// never joins a network or grants access.
    pub async fn share_request(&self, code: String) -> Result<ShareProgressView, MeshError> {
        let normalized = normalize_share_code_input(&code)?;
        let client = self.controller_client().await?;
        let device_name = self.config.lock().await.device_name.clone();
        let record = self.identity.identity().record(device_name.clone());
        let response = client
            .share_request(record, device_name, normalized)
            .await?;
        Ok(ShareProgressView {
            request_id: response.request_id,
            owner_device_id: response.owner_device_id.to_hex(),
            owner_name: response.owner_name,
            purpose: response.purpose,
            status: response.status,
        })
    }

    /// Poll a short-code request. A shared request joins an isolated pair
    /// network; a personal request joins the owner's existing personal group.
    pub async fn share_status(&self, request_id: String) -> Result<ShareStatusView, MeshError> {
        let client = self.controller_client().await?;
        let device_name = self.config.lock().await.device_name.clone();
        let record = self.identity.identity().record(device_name);
        let response = client.share_status(record, request_id).await?;
        if response.status == "approved" {
            let Some(network) = response.network.clone() else {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidStateTransition,
                    "approved share has no network",
                ));
            };
            let Some(owner) = response.owner.clone() else {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidStateTransition,
                    "approved share has no owner member",
                ));
            };
            {
                let mut config = self.config.lock().await;
                if config.network(network.network_id).is_none() {
                    config.networks.push(JoinedNetwork {
                        network_id: network.network_id,
                        name: network.name.clone(),
                        role: "member".to_owned(),
                        joined_at_ms: network.created_at_ms,
                        personal: response.purpose == SharePurpose::Personal,
                    });
                }
                if response.purpose == SharePurpose::Personal {
                    config.mark_personal(network.network_id);
                    config.auto_connect = true;
                    config.onboarding_complete = true;
                }
                config.trust(network.network_id, &owner);
                if response.purpose == SharePurpose::Personal {
                    config.remove_shared_access(owner.device.device_id);
                    // The joining Mac's one explicit confirmation also lets
                    // the owner use this Mac. A fresh install has never made
                    // an inbound-sharing decision, so enable the three remote
                    // capabilities; an existing deliberate choice is kept.
                    if !config.inbound_remote_configured() {
                        config.inbound_remote = InboundRemotePolicy {
                            allow_trusted: true,
                            terminal: true,
                            files: true,
                            desktop: true,
                        };
                        config.inbound_remote_configured = true;
                    }
                    if config.inbound_remote.allow_trusted {
                        let now = now_ms();
                        for (remote, enabled) in [
                            (RemoteService::Terminal, config.inbound_remote.terminal),
                            (RemoteService::Files, config.inbound_remote.files),
                            (RemoteService::Desktop, config.inbound_remote.desktop),
                        ] {
                            if enabled {
                                RemoteAccess::grant(
                                    &mut config,
                                    owner.device.device_id,
                                    remote,
                                    now,
                                    crate::remote::MAX_GRANT_TTL,
                                )?;
                            }
                        }
                    }
                } else {
                    config.upsert_shared_access(crate::config::SharedAccess {
                        network_id: network.network_id,
                        device_id: owner.device.device_id,
                        display_name: owner.device.display_name.clone(),
                        direction: crate::config::SharedDirection::GrantedToMe,
                        services: response.services.clone(),
                        granted_at_ms: response.decided_at_ms.unwrap_or_else(now_ms),
                    });
                }
                self.access.update(&config);
                config.save(&self.config_path)?;
            }
            let _ = self.refresh_directory().await;
        }
        Ok(ShareStatusView {
            request_id: response.request_id,
            status: response.status,
            purpose: response.purpose,
            owner_name: response.owner_name,
            network_id: response.network.map(|network| network.network_id.to_hex()),
            services: response.services,
            reason: response.reason,
        })
    }

    /// Approve a short-code request. For a shared request this creates an
    /// isolated network; for a personal request it adds the requester to the
    /// existing personal network. The owner's inbound policy is widened only
    /// for the listed services and only for this one device; macOS still
    /// requires its own Remote Login/Screen Sharing authentication.
    pub async fn share_approve(
        &self,
        request_id: String,
        services: Vec<ShareService>,
    ) -> Result<ShareStatusView, MeshError> {
        if services.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "select at least one service to share",
            ));
        }
        let client = self.controller_client().await?;
        let device_name = self.config.lock().await.device_name.clone();
        let record = self.identity.identity().record(device_name);
        let response = client
            .approve_share(record, request_id, services.clone())
            .await?;
        let network = response.network;
        let requester = response.requester;
        let personal = response.request.purpose == SharePurpose::Personal;
        {
            let mut config = self.config.lock().await;
            if !personal && config.network(network.network_id).is_none() {
                config.networks.push(JoinedNetwork {
                    network_id: network.network_id,
                    name: network.name.clone(),
                    role: "admin".to_owned(),
                    joined_at_ms: network.created_at_ms,
                    personal: false,
                });
            }
            if personal {
                config.mark_personal(network.network_id);
                config.auto_connect = true;
                config.onboarding_complete = true;
            }
            config.trust(network.network_id, &requester);
            let now = now_ms();
            let mut allow_terminal = config.inbound_remote.terminal;
            let mut allow_files = config.inbound_remote.files;
            let mut allow_desktop = config.inbound_remote.desktop;
            for service in &services {
                if let Some(remote) = Self::share_service_to_remote(*service) {
                    RemoteAccess::grant(
                        &mut config,
                        requester.device.device_id,
                        remote,
                        now,
                        crate::remote::MAX_GRANT_TTL,
                    )?;
                    match remote {
                        RemoteService::Terminal => allow_terminal = true,
                        RemoteService::Files => allow_files = true,
                        RemoteService::Desktop => allow_desktop = true,
                    }
                }
            }
            if allow_terminal || allow_files || allow_desktop {
                config.inbound_remote.allow_trusted = true;
                config.inbound_remote.terminal = allow_terminal;
                config.inbound_remote.files = allow_files;
                config.inbound_remote.desktop = allow_desktop;
                config.inbound_remote_configured = true;
            }
            if services.contains(&ShareService::Exit) {
                config.exit_provider_enabled = true;
                config.exit_provider_full_tunnel = true;
            }
            if personal {
                config.remove_shared_access(requester.device.device_id);
            } else {
                config.upsert_shared_access(crate::config::SharedAccess {
                    network_id: network.network_id,
                    device_id: requester.device.device_id,
                    display_name: requester.device.display_name.clone(),
                    direction: crate::config::SharedDirection::GrantedByMe,
                    services: services.clone(),
                    granted_at_ms: now,
                });
            }
            self.access.update(&config);
            config.save(&self.config_path)?;
        }
        if services.contains(&ShareService::Exit) {
            // The explicit Exit grant is the provider authorization. Publish
            // its offer now instead of waiting for the standing refresh tick.
            let _ = self.exit_provider_sync(network.network_id).await;
        }
        if personal {
            // A personal pairing code is one-time. Clear it after the first
            // approval so a copied code cannot admit another device.
            let _ = self.share_clear_code(Some(SharePurpose::Personal)).await;
            self.clear_personal_code_local().await;
        }
        let _ = self.refresh_directory().await;
        Ok(ShareStatusView {
            request_id: response.request.request_id,
            status: response.request.status,
            purpose: response.request.purpose,
            owner_name: response.request.owner_name,
            network_id: Some(network.network_id.to_hex()),
            services: response.request.services,
            reason: response.request.reason,
        })
    }

    pub async fn share_reject(&self, request_id: String) -> Result<(), MeshError> {
        let client = self.controller_client().await?;
        let device_name = self.config.lock().await.device_name.clone();
        let record = self.identity.identity().record(device_name);
        client
            .reject_share(record, request_id, Some("rejected by owner".to_owned()))
            .await?;
        Ok(())
    }

    /// Remove a fixed-code share in either direction. When this Mac granted
    /// the access, the Controller membership is revoked first; when the other
    /// side granted it, only local trust/access is removed.
    pub async fn share_revoke(&self, device_id: DeviceId) -> Result<(), MeshError> {
        let access = self.config.lock().await.shared_access(device_id).cloned();
        let Some(access) = access else {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "the device has no fixed-code share record",
            ));
        };
        if matches!(
            access.direction,
            crate::config::SharedDirection::GrantedByMe
        ) {
            self.revoke_device(access.network_id, device_id).await?;
        }
        {
            let mut config = self.config.lock().await;
            config.untrust(device_id);
            config
                .remote_grants
                .retain(|grant| grant.device_id != device_id);
            config.remove_shared_access(device_id);
            config
                .networks
                .retain(|network| network.network_id != access.network_id);
            self.access.update(&config);
            config.save(&self.config_path)?;
        }
        Ok(())
    }

    pub async fn shared_devices(&self) -> Vec<SharedDeviceView> {
        self.config
            .lock()
            .await
            .shared_access
            .iter()
            .map(|access| SharedDeviceView {
                network_id: access.network_id.to_hex(),
                device_id: access.device_id.to_hex(),
                display_name: access.display_name.clone(),
                direction: access.direction,
                services: access.services.clone(),
                granted_at_ms: access.granted_at_ms,
            })
            .collect()
    }

    /// Check whether this Mac's inbound policy allows `device` to use
    /// `service`. This is the same policy the bridge enforces on every packet;
    /// the method exists for tests and future Remote Agent entry points, not as
    /// a substitute for data-path enforcement.
    pub async fn require_remote(
        &self,
        device: DeviceId,
        service: RemoteService,
    ) -> Result<(), MeshError> {
        let (network, _member) = self.member_snapshot(device)?;
        if !self
            .access
            .allowed_services(network, device, now_ms())
            .contains(&service)
        {
            return Err(MeshError::with_context(
                ErrorCode::PermissionDenied,
                "this device is not allowed to use the requested service on this Mac",
            ));
        }
        Ok(())
    }

    /// The overlay address of a current member, used to target SSH/SFTP and the
    /// system screen-sharing client. It never accepts an address from the UI.
    pub async fn device_address(
        &self,
        device: DeviceId,
    ) -> Result<(NetworkId, std::net::IpAddr), MeshError> {
        let directory = self
            .directory
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .members
            .clone();
        for (network, members) in &directory {
            if let Some(_member) = members
                .iter()
                .find(|member| member.device.device_id == device)
            {
                let overlay = assign_overlay(members)?;
                let address = overlay
                    .get(&device)
                    .ok_or_else(|| MeshError::new(ErrorCode::InternalError))?;
                let network_id = self
                    .config
                    .lock()
                    .await
                    .networks
                    .iter()
                    .find(|joined| joined.network_id.to_hex() == *network)
                    .map(|joined| joined.network_id)
                    .ok_or_else(|| MeshError::new(ErrorCode::InternalError))?;
                return Ok((network_id, std::net::IpAddr::V4(address.ipv4)));
            }
        }
        Err(MeshError::with_context(
            ErrorCode::UntrustedDevice,
            "the device is not in the current member directory",
        ))
    }

    /// Probe the peer's remote-service ports through the live Mesh session.
    /// A reachable port is evidence that the peer's data plane currently
    /// accepts TCP 22/5900; it is not proof of the peer's MeshVia grant or of
    /// macOS authentication. Callers must present it as an observed probe.
    pub async fn probe_peer_services(
        &self,
        device: DeviceId,
    ) -> Result<RemoteServiceStatus, MeshError> {
        let (network, member) = self.member_snapshot(device)?;
        if !self
            .access
            .is_trusted(network, device, &member.device.identity_public)
        {
            return Err(MeshError::with_context(
                ErrorCode::UntrustedDevice,
                "remote services can only be probed for a trusted device",
            ));
        }
        let status = self.status.get();
        if status.peer != Some(device)
            || !matches!(
                status.state,
                SessionState::Connected | SessionState::Degraded
            )
        {
            return Err(MeshError::with_context(
                ErrorCode::InvalidStateTransition,
                "connect to the device before probing its remote services",
            ));
        }
        let (_network, address) = self.device_address(device).await?;
        let timeout = Duration::from_secs(2);
        let (ssh_listening, screen_sharing_listening) = tokio::join!(
            tcp_probe_timeout(address, 22, timeout),
            tcp_probe_timeout(address, 5900, timeout),
        );
        Ok(RemoteServiceStatus {
            address: address.to_string(),
            ssh_listening,
            screen_sharing_listening,
            checked_at_ms: now_ms(),
        })
    }

    fn remote_error(error: MeshError) -> SshError {
        SshError::new(
            SshErrorKind::PermissionDenied,
            error
                .context
                .unwrap_or_else(|| "remote access is not authorized".to_owned()),
        )
    }

    fn ssh_storage_error(error: MeshError) -> SshError {
        SshError::new(
            SshErrorKind::Io,
            error
                .context
                .unwrap_or_else(|| "saving the SSH profile failed".to_owned()),
        )
    }

    fn require_ssh_trust(
        config: &DesktopConfig,
        network: NetworkId,
        member: &MemberInfo,
        device: DeviceId,
    ) -> Result<(), SshError> {
        if !config.is_trusted(network, device, &member.device.identity_public) {
            return Err(SshError::new(
                SshErrorKind::PermissionDenied,
                "the device is not trusted for this network",
            ));
        }
        Ok(())
    }

    async fn ssh_member(&self, device: DeviceId) -> Result<(NetworkId, MemberInfo), SshError> {
        self.member_snapshot(device).map_err(Self::remote_error)
    }

    async fn ssh_address(&self, device: DeviceId) -> Result<std::net::IpAddr, SshError> {
        self.device_address(device)
            .await
            .map(|(_, address)| address)
            .map_err(Self::remote_error)
    }

    /// First-time terminal setup: one host-key confirmation, one key
    /// installation and one proof that the managed key alone works.
    #[allow(clippy::too_many_arguments)]
    pub async fn ssh_setup(
        &self,
        device: DeviceId,
        username: String,
        password: Option<String>,
        host_key_fingerprint: Option<String>,
        accept_changed: bool,
        install_alias: bool,
    ) -> Result<SshProfileView, SshError> {
        if !crate::ssh::valid_username(&username) {
            return Err(SshError::new(
                SshErrorKind::PermissionDenied,
                "invalid SSH username",
            ));
        }
        let (network, member) = self.ssh_member(device).await?;
        {
            let config = self.config.lock().await;
            Self::require_ssh_trust(&config, network, &member, device)?;
        }
        let address = self.ssh_address(device).await?;
        if !tcp_probe(address, 22).await {
            return Err(SshError::new(
                SshErrorKind::RemoteServiceUnavailable,
                "SSH port 22 is not reachable over the Mesh; the peer may be offline, the network may still be connecting, or macOS Remote Login may be disabled",
            ));
        }

        let host_key = match self.ssh.inspect_host_key(device, address).await {
            Ok(inspection) => inspection,
            Err(error)
                if matches!(
                    error.kind,
                    SshErrorKind::UnknownHostKey | SshErrorKind::HostKeyChanged
                ) =>
            {
                let Some(prompt) = error.host_key.clone() else {
                    return Err(error);
                };
                let Some(fingerprint) = host_key_fingerprint.as_deref() else {
                    return Err(error);
                };
                self.ssh
                    .trust_host_key(device, fingerprint, accept_changed)?;
                crate::ssh::HostKeyInspection {
                    fingerprint: prompt.fingerprint,
                    algorithm: prompt.algorithm,
                }
            }
            Err(error) => return Err(error),
        };

        let alias = self
            .ssh_alias
            .as_ref()
            .map(|config| config.choose_alias(&member.device.display_name, device))
            .unwrap_or_else(|| format!("device-{}.meshvia", &device.to_hex()[..8]));
        if install_alias {
            let Some(alias_config) = self.ssh_alias.as_ref() else {
                return Err(SshError::new(
                    SshErrorKind::Io,
                    "the system SSH config is unavailable because HOME is not set",
                ));
            };
            alias_config.install_include().map_err(|error| {
                SshError::new(
                    SshErrorKind::Io,
                    format!("installing the MeshVia SSH include failed: {error}"),
                )
            })?;
        }

        let key = self.ssh.ensure_managed_key(device)?;
        self.ssh
            .install_managed_key(device, address, &username, password, &key)
            .await?;
        self.ssh
            .verify_managed_key(device, address, &username, &key.path)
            .await?;

        {
            let mut config = self.config.lock().await;
            config.set_ssh_profile(crate::config::SshProfile {
                device_id: device,
                username: username.clone(),
                key_path: key.path.display().to_string(),
                alias: alias.clone(),
                alias_include: install_alias,
                configured_at_ms: now_ms(),
            });
            config
                .save(&self.config_path)
                .map_err(Self::ssh_storage_error)?;
        }
        let config = self.config.lock().await.clone();
        let alias_error = self.refresh_ssh_alias_config(&config);
        let alias_installed = self
            .ssh_alias
            .as_ref()
            .map(SshAliasConfig::include_installed)
            .unwrap_or(false);
        Ok(SshProfileView {
            state: SshProfileState::Ready,
            configured: true,
            username: Some(username),
            alias: Some(alias),
            alias_include: install_alias,
            alias_installed: install_alias && alias_installed,
            alias_error,
            host_key_fingerprint: Some(host_key.fingerprint),
            key_present: true,
        })
    }

    /// The only identity a terminal may use: persisted SshProfile, managed
    /// key and the device-level host key. Used by open/list/end so all three
    /// paths enforce exactly the same trust checks.
    async fn ssh_terminal_identity(
        &self,
        device: DeviceId,
    ) -> Result<(String, PathBuf, std::net::IpAddr), SshError> {
        let (network, member) = self.ssh_member(device).await?;
        let (username, key_path) = {
            let config = self.config.lock().await;
            Self::require_ssh_trust(&config, network, &member, device)?;
            let profile = config.ssh_profile(device).ok_or_else(|| {
                SshError::new(
                    SshErrorKind::SetupRequired,
                    "terminal setup has not been completed for this device",
                )
            })?;
            if !self.ssh.host_key_trusted(device) {
                return Err(SshError::new(
                    SshErrorKind::SetupRequired,
                    "the SSH host key has not been confirmed for this device",
                ));
            }
            (profile.username.clone(), PathBuf::from(&profile.key_path))
        };
        let address = self.ssh_address(device).await?;
        Ok((username, key_path, address))
    }

    /// One-click terminal: no username or password is accepted from the UI.
    /// The persisted profile, managed key and device-level host key are the
    /// only identities used.
    pub async fn open_terminal(
        &self,
        device: DeviceId,
        cols: u32,
        rows: u32,
        session_id: Option<String>,
    ) -> Result<TerminalSession, SshError> {
        let (username, key_path, address) = self.ssh_terminal_identity(device).await?;
        if !tcp_probe(address, 22).await {
            return Err(SshError::new(
                SshErrorKind::RemoteServiceUnavailable,
                "SSH port 22 is not reachable over the Mesh; the peer may be offline, the network may still be connecting, or macOS Remote Login may be disabled",
            ));
        }
        self.ssh
            .open_terminal_with_id(
                device, address, &username, &key_path, cols, rows, session_id,
            )
            .await
    }

    /// Lists the MeshVia-owned persistent screen sessions on a device.
    pub async fn list_remote_sessions(
        &self,
        device: DeviceId,
    ) -> Result<Vec<RemoteTerminalSession>, SshError> {
        let (username, key_path, address) = self.ssh_terminal_identity(device).await?;
        self.ssh
            .list_remote_sessions(device, address, &username, &key_path)
            .await
    }

    /// Ends a detached persistent session by id, without requiring a local
    /// terminal handle.
    pub async fn end_remote_session_by_id(
        &self,
        device: DeviceId,
        session_id: &str,
    ) -> Result<(), SshError> {
        let (username, key_path, address) = self.ssh_terminal_identity(device).await?;
        self.ssh
            .end_remote_session_by_id(device, address, &username, &key_path, session_id)
            .await
    }

    /// Revoke the MeshVia-managed SSH key. This is separate from mesh trust:
    /// it removes this client's private key and, when the peer is reachable,
    /// the matching authorized_keys line.
    pub async fn ssh_revoke(&self, device: DeviceId) -> Result<SshRevokeOutcome, SshError> {
        let profile = {
            let config = self.config.lock().await;
            config.ssh_profile(device).cloned().ok_or_else(|| {
                SshError::new(
                    SshErrorKind::SetupRequired,
                    "there is no SSH profile to revoke",
                )
            })?
        };
        let key_path = PathBuf::from(&profile.key_path);
        let mut remote_key_removed = false;
        let mut warning = None;
        match self.ssh_address(device).await {
            Ok(address) if tcp_probe(address, 22).await => {
                match self
                    .ssh
                    .remove_managed_key(device, address, &profile.username, &key_path)
                    .await
                {
                    Ok(()) => remote_key_removed = true,
                    Err(error) => {
                        warning = Some(format!(
                            "remote authorized_keys cleanup failed: {}",
                            error.message
                        ));
                    }
                }
            }
            Ok(_) => {
                warning = Some(
                    "the device is offline; the local key was deleted but the remote authorized_keys entry could not be removed"
                        .to_owned(),
                );
            }
            Err(error) => {
                warning = Some(format!(
                    "the device address is unavailable; the local key was deleted but the remote authorized_keys entry could not be removed: {}",
                    error.message
                ));
            }
        }
        if let Err(error) = self.ssh.forget_host_key(device) {
            warning
                .get_or_insert_with(|| format!("removing the host key failed: {}", error.message));
        }
        for path in [
            key_path.clone(),
            PathBuf::from(format!("{}.pub", key_path.display())),
        ] {
            match std::fs::remove_file(&path) {
                Ok(()) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => {
                    warning.get_or_insert_with(|| {
                        format!("deleting {} failed: {error}", path.display())
                    });
                }
            }
        }
        {
            let mut config = self.config.lock().await;
            config.remove_ssh_profile(device);
            config
                .save(&self.config_path)
                .map_err(Self::ssh_storage_error)?;
        }
        let config = self.config.lock().await.clone();
        self.cleanup_ssh_alias_if_unused(&config);
        self.refresh_ssh_alias_config(&config);
        Ok(SshRevokeOutcome {
            remote_key_removed,
            warning,
        })
    }

    pub async fn set_ssh_alias_enabled(
        &self,
        device: DeviceId,
        enabled: bool,
    ) -> Result<(), SshError> {
        if enabled {
            let Some(alias_config) = self.ssh_alias.as_ref() else {
                return Err(SshError::new(
                    SshErrorKind::Io,
                    "the system SSH config is unavailable because HOME is not set",
                ));
            };
            alias_config.install_include().map_err(|error| {
                SshError::new(
                    SshErrorKind::Io,
                    format!("installing the MeshVia SSH include failed: {error}"),
                )
            })?;
        }
        {
            let mut config = self.config.lock().await;
            let profile = config
                .ssh_profiles
                .iter_mut()
                .find(|profile| profile.device_id == device)
                .ok_or_else(|| {
                    SshError::new(
                        SshErrorKind::SetupRequired,
                        "there is no SSH profile for this device",
                    )
                })?;
            profile.alias_include = enabled;
            config
                .save(&self.config_path)
                .map_err(Self::ssh_storage_error)?;
        }
        let config = self.config.lock().await.clone();
        self.cleanup_ssh_alias_if_unused(&config);
        self.refresh_ssh_alias_config(&config);
        Ok(())
    }

    pub fn terminal_write(&self, session: &str, data: Vec<u8>) -> Result<(), SshError> {
        self.ssh.write(session, data)
    }

    pub fn terminal_resize(&self, session: &str, cols: u32, rows: u32) -> Result<(), SshError> {
        self.ssh.resize(session, cols, rows)
    }

    pub fn terminal_ack(&self, session: &str, bytes: usize, stage: &str) -> Result<(), SshError> {
        self.ssh.ack(session, bytes, stage)
    }

    pub fn terminal_diag_note(&self, session: &str, message: &str) -> Result<(), SshError> {
        self.ssh.diag_note(session, message)
    }

    pub fn terminal_diag_event(
        &self,
        session: &str,
        event: &str,
        value: u64,
        detail: &str,
    ) -> Result<(), SshError> {
        self.ssh.diag_event(session, event, value, detail)
    }

    pub fn terminal_close(&self, session: &str) -> Result<(), SshError> {
        self.ssh.close(session)
    }

    /// Explicitly terminate the remote persistent session owned by a terminal.
    /// A normal window close only detaches; this is the destructive action.
    pub async fn terminal_end_remote(&self, session: &str) -> Result<(), SshError> {
        self.ssh.end_remote_session(session).await
    }

    pub fn trust_ssh_host(
        &self,
        device: DeviceId,
        fingerprint: &str,
        accept_changed: bool,
    ) -> Result<(), SshError> {
        self.ssh.trust_host_key(device, fingerprint, accept_changed)
    }

    /// Daily SFTP path: reuse the one-time SshProfile, managed key and
    /// device-scoped host key. No username, password or key selection.
    pub async fn open_sftp_profile(&self, device: DeviceId) -> Result<(String, String), SshError> {
        let (network, member) = self.ssh_member(device).await?;
        let (username, key_path) = {
            let config = self.config.lock().await;
            Self::require_ssh_trust(&config, network, &member, device)?;
            let profile = config.ssh_profile(device).ok_or_else(|| {
                SshError::new(
                    SshErrorKind::SetupRequired,
                    "file transfer setup has not been completed for this device",
                )
            })?;
            if !self.ssh.host_key_trusted(device) {
                return Err(SshError::new(
                    SshErrorKind::SetupRequired,
                    "the SSH host key has not been confirmed for this device",
                ));
            }
            (profile.username.clone(), PathBuf::from(&profile.key_path))
        };
        let address = self.ssh_address(device).await?;
        if !tcp_probe(address, 22).await {
            return Err(SshError::new(
                SshErrorKind::RemoteServiceUnavailable,
                "SFTP is not reachable; enable macOS Remote Login on the peer",
            ));
        }
        self.sftp
            .open_profile(device, address, &username, &key_path)
            .await
    }

    pub async fn sftp_list(&self, session: &str, path: &str) -> Result<RemoteListing, SshError> {
        self.sftp.list(session, path).await
    }

    pub async fn sftp_mkdir(&self, session: &str, path: &str) -> Result<(), SshError> {
        self.sftp.mkdir(session, path).await
    }

    pub async fn sftp_remove(
        &self,
        session: &str,
        path: &str,
        is_dir: bool,
    ) -> Result<(), SshError> {
        self.sftp.remove(session, path, is_dir).await
    }

    pub async fn sftp_rename(&self, session: &str, from: &str, to: &str) -> Result<(), SshError> {
        self.sftp.rename(session, from, to).await
    }

    pub async fn sftp_download(
        &self,
        session: &str,
        remote: &str,
        local: std::path::PathBuf,
        overwrite: bool,
    ) -> Result<Transfer, SshError> {
        self.sftp
            .start_download(session, remote, &local, overwrite)
            .await
    }

    pub async fn sftp_upload(
        &self,
        session: &str,
        local: std::path::PathBuf,
        remote: &str,
        overwrite: bool,
    ) -> Result<Transfer, SshError> {
        self.sftp
            .start_upload(session, &local, remote, overwrite)
            .await
    }

    pub fn sftp_cancel(&self, transfer_id: &str) -> bool {
        self.sftp.cancel(transfer_id)
    }

    pub async fn sftp_close(&self, session: &str) {
        self.sftp.close(session).await;
    }

    /// Probe remote service reachability over the overlay address. This only
    /// proves that a TCP listener exists; SSH authentication and Screen
    /// Sharing login are still required.
    pub async fn remote_service_status(
        &self,
        device: DeviceId,
    ) -> Result<RemoteServiceStatus, MeshError> {
        let (_, address) = self.device_address(device).await?;
        let ssh = tcp_probe(address, 22).await;
        let screen = tcp_probe(address, 5900).await;
        Ok(RemoteServiceStatus {
            address: address.to_string(),
            ssh_listening: ssh,
            screen_sharing_listening: screen,
            checked_at_ms: now_ms(),
        })
    }

    /// The exact URL handed to the macOS Screen Sharing client. The address is
    /// derived from the signed member directory, never from UI input.
    pub async fn screen_sharing_url(&self, device: DeviceId) -> Result<String, SshError> {
        let (network, member) = self.member_snapshot(device).map_err(Self::remote_error)?;
        if !self
            .config
            .lock()
            .await
            .is_trusted(network, device, &member.device.identity_public)
        {
            return Err(SshError::new(
                SshErrorKind::PermissionDenied,
                "the device is not trusted for screen sharing",
            ));
        }
        let (_, address) = self
            .device_address(device)
            .await
            .map_err(Self::remote_error)?;
        if !tcp_probe(address, 5900).await {
            return Err(SshError::new(
                SshErrorKind::RemoteServiceUnavailable,
                "Screen Sharing is not reachable; the peer must allow Desktop access and enable macOS Screen Sharing",
            ));
        }
        Ok(format!("vnc://{address}"))
    }
}

impl Drop for DesktopService {
    fn drop(&mut self) {
        self.shutdown.cancel();
        if let Ok(mut slot) = self.supervisor.try_lock() {
            if let Some(handle) = slot.take() {
                handle.cancel.cancel();
                handle.task.abort();
            }
        }
    }
}

async fn resolve_stun_address(server: &str) -> Result<SocketAddr, MeshError> {
    let lookup = tokio::time::timeout(Duration::from_secs(3), tokio::net::lookup_host(server))
        .await
        .map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("resolving STUN server {server} timed out"),
            )
        })?;
    lookup
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("resolving STUN server {server} failed: {error}"),
            )
        })?
        .next()
        .ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("STUN server {server} resolved to no address"),
            )
        })
}

async fn resolve_stun_server(config: &DesktopConfig) -> Result<Option<SocketAddr>, MeshError> {
    if !config.stun_enabled.unwrap_or(true) {
        return Ok(None);
    }
    if let Some(server) = config.stun_server.as_deref() {
        return resolve_stun_address(server).await.map(Some);
    }
    for server in meshvia_connect::platform::DEFAULT_STUN_SERVERS {
        if let Ok(address) = resolve_stun_address(server).await {
            return Ok(Some(address));
        }
    }
    // Discovery is best-effort: a resolver outage must not prevent a relay
    // session from being established.
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn personal_pairing_never_auto_approves_a_rotated_code_request() {
        let pending = vec![
            PendingShareView {
                request_id: "old".to_owned(),
                requester_device_id: "old-device".to_owned(),
                display_name: "Old request".to_owned(),
                purpose: SharePurpose::Personal,
                requested_at_ms: 1_000,
            },
            PendingShareView {
                request_id: "new".to_owned(),
                requester_device_id: "new-device".to_owned(),
                display_name: "New request".to_owned(),
                purpose: SharePurpose::Personal,
                requested_at_ms: 2_000,
            },
        ];
        let selected = latest_personal_request_after(&pending, 1_500).unwrap();
        assert_eq!(selected.request_id, "new");
        assert!(latest_personal_request_after(&pending, 3_000).is_none());
    }

    #[tokio::test]
    async fn disabled_stun_does_not_select_a_custom_server() {
        let config = DesktopConfig {
            stun_enabled: Some(false),
            stun_server: Some("127.0.0.1:3478".to_owned()),
            ..DesktopConfig::default()
        };
        assert!(resolve_stun_server(&config).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn disabled_stun_does_not_probe_default_servers() {
        let directory = std::env::temp_dir().join(format!(
            "meshvia-stun-disabled-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let service = DesktopService::open_with_options(&directory, true)
            .await
            .unwrap();
        {
            let mut config = service.config.lock().await;
            config.controller = Some(crate::config::ControllerConfig {
                url: "http://127.0.0.1:9".to_owned(),
                pinned_public_hex: "11".repeat(32),
            });
            config.networks.push(JoinedNetwork {
                network_id: NetworkId::from_bytes([77; 16]),
                name: "STUN opt-out regression".to_owned(),
                role: "admin".to_owned(),
                joined_at_ms: 1,
                personal: false,
            });
            config.stun_enabled = Some(false);
            config.underlay_interface = Some("system".to_owned());
        }
        let (_, context) = service.session_context().await.unwrap();
        let context = context.unwrap();
        assert!(context.stun_server.is_none());
        let socket = Arc::new(tokio::net::UdpSocket::bind("127.0.0.1:0").await.unwrap());
        let candidates = crate::supervisor::stun_candidates(&context, &socket).await;
        let timeline = std::fs::read_to_string(directory.join("session-diag.log")).unwrap();
        let probes: Vec<serde_json::Value> = timeline
            .lines()
            .map(|line| serde_json::from_str(line).unwrap())
            .filter(|event: &serde_json::Value| event["event"] == "stun_probe")
            .collect();
        drop(context);
        drop(service);
        std::fs::remove_dir_all(directory).unwrap();
        assert!(candidates.is_empty());
        assert!(
            probes.is_empty(),
            "STUN opt-out still sent queries: {probes:?}"
        );
    }

    #[test]
    fn empty_supervisor_slot_is_not_busy() {
        assert!(!supervisor_busy(&None));
    }

    /// A failed bridge is owned by the initiator retry supervisor. Starting a
    /// replacement candidate in that state created two concurrent offers in
    /// the 2026-12-02 incident; the responder accepted one and then treated
    /// the leftover offer as a trigger to replace the healthy new session.
    #[test]
    fn initiator_replacement_requires_a_live_degraded_bridge() {
        let mut status = SessionView {
            state: SessionState::Degraded,
            health: Some("keepalive_recovering".to_owned()),
            ..SessionView::default()
        };
        assert!(DesktopService::initiator_replacement_allowed(&status));
        for state in [
            SessionState::Connected,
            SessionState::Connecting,
            SessionState::Reconnecting,
            SessionState::Idle,
            SessionState::Failed,
            SessionState::Disconnecting,
        ] {
            status.state = state;
            assert!(
                !DesktopService::initiator_replacement_allowed(&status),
                "{state:?} must be recovered by the retry owner, not a parallel offer"
            );
        }
    }

    #[test]
    fn validating_path_does_not_replace_live_initiator_bridge() {
        for health in ["path_validating", "connected_healthy", "degraded"] {
            let status = SessionView {
                state: SessionState::Degraded,
                health: Some(health.to_owned()),
                ..SessionView::default()
            };
            assert!(
                !DesktopService::initiator_replacement_allowed(&status),
                "{health} should keep the current bridge running"
            );
        }
    }

    /// Regression for the responder freeze: a completed session task must not
    /// count as an active owner, or idle auto-connect and inbound acceptance
    /// would be skipped forever after any finished attempt.
    #[tokio::test]
    async fn finished_supervisor_tasks_are_not_busy() {
        let done = tokio::spawn(async {});
        for _ in 0..50 {
            if done.is_finished() {
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(done.is_finished(), "the empty task should have finished");
        assert!(!supervisor_busy(&Some(SupervisorHandle {
            cancel: CancellationToken::new(),
            task: done,
        })));

        let running = tokio::spawn(async { std::future::pending::<()>().await });
        assert!(supervisor_busy(&Some(SupervisorHandle {
            cancel: CancellationToken::new(),
            task: running,
        })));
    }
}
