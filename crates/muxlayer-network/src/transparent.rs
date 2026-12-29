//! Authenticated local IPC bridge between the macOS transparent proxy system
//! extension and the Rust network service.
//!
//! Security boundary:
//! - the listening socket lives in a 0700 directory owned by the current user;
//!   the socket and the per-launch random token file are 0600;
//! - every connection must come from the same UID, present a valid hello with
//!   the bearer token, and (when configured) pass a code-signature requirement
//!   matched against the peer process' kernel audit identity;
//! - identity evidence forwarded by the extension is re-resolved to stable
//!   policy keys from the executable path on disk, never from the reported
//!   display name, bundle id claim or PID.
//!
//! The bridge only carries flow metadata; policy evaluation and payload relay
//! stay inside `meshvia-gateway`'s single router/outbound/connection tracker.

use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

use sha2::{Digest, Sha256};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::net::{UnixListener, UnixStream};
use tokio_util::sync::CancellationToken;

use meshvia_gateway::proxy::ProxyTarget;
use meshvia_gateway::runtime::{GatewayRuntime, GatewayState};
use meshvia_gateway::transparent::{
    read_json_line, write_json_line, SourceIdentityEvidence, TransparentDecision,
    TransparentDecisionKind, TransparentFlowMeta, TransparentFlowReply, TransparentIdentity,
};
use meshvia_gateway::tun::TunDataPlane;
use meshvia_types::MeshError;

use crate::apps::{app_bundle_path, BundleIdCache};
use crate::error::{NetworkError, NetworkResult};
use crate::service::{TransparentBridgeHandle, TransparentBridgeInfo, TransparentBridgeSnapshot};

pub const TRANSPARENT_IPC_VERSION: u16 = 1;
pub const DEFAULT_TRANSPARENT_PEER_REQUIREMENT: &str = "identifier \"com.mengmian.agentgate.transparent\" and anchor apple generic and certificate leaf[subject.OU] = \"2X563CM9Y5\"";
const HELLO_TIMEOUT: Duration = Duration::from_secs(5);
/// Upper bound on concurrent authenticated/unauthenticated bridge clients so
/// a burst cannot grow the gateway's descriptor table without bound.
const MAX_BRIDGE_CLIENTS: usize = 1024;
const MAX_TOKEN_LEN: usize = 128;
const MAX_CLIENT_LEN: usize = 64;
const MAX_IDENTITY_ID_LEN: usize = 253;

// ── wire protocol ───────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransparentHello {
    pub version: u16,
    pub token: String,
    pub client: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransparentAuthReply {
    pub ok: bool,
    #[serde(default)]
    pub protocol_version: u16,
    #[serde(default)]
    pub gateway_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum TransparentRequest {
    Evaluate {
        meta: TransparentFlowMeta,
    },
    TcpFlow {
        meta: TransparentFlowMeta,
    },
    UdpFlow {
        meta: TransparentFlowMeta,
    },
    Status,
    /// Switch this authenticated connection to the native TUN packet session:
    /// every following message is `u32be length | raw IP packet` in both
    /// directions. The connection never returns to JSON requests.
    TunSession,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransparentEvaluateReply {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub decision: Option<TransparentDecision>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TransparentStatusReply {
    pub ok: bool,
    pub protocol_version: u16,
    pub gateway_available: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gateway_generation: Option<u64>,
    #[serde(default)]
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
struct TransparentErrorReply {
    ok: bool,
    error: String,
}

// ── options ─────────────────────────────────────────────────────

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransparentBridgeOptions {
    /// Code-signing requirement the extension process must satisfy. `None` is
    /// only for local tests; production defaults to a fail-closed requirement.
    pub peer_requirement: Option<String>,
    /// Physical interface used to bind gateway outbound sockets while a TUN
    /// session is active. `None` auto-selects the underlay interface; tests
    /// may pin `lo0` to keep loopback fixtures isolated.
    pub tun_bypass_interface: Option<String>,
}

impl TransparentBridgeOptions {
    pub fn production_default() -> Self {
        let requirement = std::env::var("MUXLAYER_TRANSPARENT_PEER_REQUIREMENT")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_TRANSPARENT_PEER_REQUIREMENT.to_owned());
        let tun_bypass_interface = std::env::var("MUXLAYER_TUN_BYPASS_INTERFACE")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        Self {
            peer_requirement: Some(requirement),
            tun_bypass_interface,
        }
    }
}

impl Default for TransparentBridgeOptions {
    fn default() -> Self {
        Self::production_default()
    }
}

// ── platform capability ─────────────────────────────────────────

pub const fn platform_supported() -> bool {
    cfg!(target_os = "macos")
}

// ── identity resolution ─────────────────────────────────────────

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IdentityEvidenceTrust {
    /// The executable path came from resolving the kernel audit token through
    /// the code-signing API.
    AuditTokenVerified,
    /// The path/signing identifier came from the extension's flow metadata
    /// snapshot taken at flow creation.
    ExtensionSnapshot,
    /// No safe identity could be derived.
    Unidentified,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ResolvedFlowIdentity {
    pub identity: TransparentIdentity,
    pub trust: IdentityEvidenceTrust,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

fn valid_bundle_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= MAX_IDENTITY_ID_LEN
        && value
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'))
        && !value.starts_with('.')
        && !value.ends_with('.')
        && !value.contains("..")
}

fn sanitized_path(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.len() > 512
        || !trimmed.starts_with('/')
        || trimmed.contains("..")
        || trimmed.chars().any(|c| c.is_control() || c == '\0')
    {
        return None;
    }
    Some(trimmed.trim_end_matches('/').to_owned())
}

// SecCodeCopyPath returns the bundle directory for a bundled executable.
// Resolve the innermost bundle before deriving process rules and path keys.
// Keep the original location if the bundle cannot be read so the outer
// application policy still applies.
fn resolved_executable_path(location: &str) -> Option<String> {
    if !location.ends_with(".app") {
        return None;
    }
    #[cfg(target_os = "macos")]
    {
        use core_foundation::{bundle::CFBundle, url::CFURL};

        let bundle = CFBundle::new(CFURL::from_path(location, true)?)?;
        let executable = bundle.executable_url()?.to_path()?;
        if !executable.starts_with(location) {
            return None;
        }
        sanitized_path(executable.to_str()?)
    }
    #[cfg(not(target_os = "macos"))]
    None
}

fn file_name(path: &str) -> Option<String> {
    Path::new(path)
        .file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .filter(|name| !name.is_empty())
}

#[cfg(target_os = "macos")]
fn audit_token_executable_path(hex_token: &str) -> Option<String> {
    use core_foundation::base::TCFType;
    use core_foundation::data::CFData;
    use security_framework::os::macos::code_signing::{Flags, GuestAttributes, SecCode};

    let bytes = hex::decode(hex_token).ok()?;
    if bytes.len() != 32 {
        return None;
    }
    let data = CFData::from_buffer(&bytes);
    let mut attributes = GuestAttributes::new();
    attributes.set_audit_token(data.as_concrete_TypeRef());
    let code = SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE).ok()?;
    let url = code.path(Flags::NONE).ok()?;
    url.to_path()
        .map(|path| path.to_string_lossy().into_owned())
}

#[cfg(not(target_os = "macos"))]
fn audit_token_executable_path(_hex_token: &str) -> Option<String> {
    None
}

/// Resolve flow source evidence to stable policy identity keys.
///
/// The authoritative source is the executable path (ideally recovered from the
/// kernel audit token). An application bundle's outermost `.app` wins so helper
/// processes inherit the main app's policy; a CLI binary keeps its own path.
/// Display names and PID values never become policy keys.
pub fn resolve_flow_identity(
    evidence: &SourceIdentityEvidence,
    cache: &BundleIdCache,
) -> ResolvedFlowIdentity {
    let audit_path = evidence
        .audit_token
        .as_deref()
        .and_then(audit_token_executable_path)
        .and_then(|path| sanitized_path(&path));
    let audit_mismatch = audit_path.as_ref().is_some_and(|resolved| {
        evidence
            .executable_path
            .as_deref()
            .and_then(sanitized_path)
            .is_some_and(|claimed| claimed != *resolved)
    });
    let (path, trust) = match audit_path {
        Some(path) => (Some(path), IdentityEvidenceTrust::AuditTokenVerified),
        None => (
            evidence.executable_path.as_deref().and_then(sanitized_path),
            IdentityEvidenceTrust::ExtensionSnapshot,
        ),
    };

    let mut keys: Vec<String> = Vec::new();
    let mut process_names: Vec<String> = Vec::new();
    let mut label: Option<String> = None;

    if let Some(location) = path {
        let path = resolved_executable_path(&location).unwrap_or_else(|| location.clone());
        let bundle = app_bundle_path(&path);
        let bundle_id = bundle
            .as_ref()
            .and_then(|_| cache.bundle_id_for_executable(&path))
            .filter(|id| valid_bundle_id(id));
        if let Some(name) = file_name(&path) {
            if !process_names.contains(&name) {
                process_names.push(name.clone());
            }
            label = Some(name);
        }
        if let Some(bundle) = bundle.as_ref() {
            if let Some(stem) = bundle
                .file_stem()
                .map(|stem| stem.to_string_lossy().into_owned())
            {
                if !stem.is_empty() {
                    label = Some(stem.clone());
                    if !process_names.contains(&stem) {
                        process_names.push(stem);
                    }
                }
            }
        }
        if let Some(bundle_id) = bundle_id {
            keys.push(format!("bundle:{bundle_id}"));
        }
        // Preserve exact legacy policies on the attested code location.
        // Never derive extra directory keys from arbitrary binary paths.
        keys.push(format!("path:{location}"));
        if path != location {
            keys.push(format!("path:{path}"));
        }
        if keys.is_empty() {
            return ResolvedFlowIdentity {
                identity: TransparentIdentity::default(),
                trust: IdentityEvidenceTrust::Unidentified,
                detail: Some("invalid_path".to_owned()),
            };
        }
        let mut detail = None;
        if audit_mismatch {
            detail = Some("executable_path_mismatch".to_owned());
        }
        return ResolvedFlowIdentity {
            identity: TransparentIdentity {
                app_keys: keys,
                process_names,
                app_label: label,
                process_pid: evidence.pid.filter(|pid| *pid != 0),
                executable_path: Some(path.clone()),
            }
            .sanitized(),
            trust,
            detail,
        };
    }

    // No usable executable path: only a code-signing identifier from the
    // kernel-provided flow metadata can identify the app.
    let signing = evidence
        .bundle_id
        .as_deref()
        .or(evidence.signing_identifier.as_deref())
        .filter(|value| valid_bundle_id(value));
    if let Some(id) = signing {
        keys.push(format!("bundle:{id}"));
        if let Some(name) = evidence
            .process_name
            .as_deref()
            .filter(|name| !name.is_empty() && name.len() <= 128)
        {
            process_names.push(name.to_owned());
        }
        label = Some(
            id.rsplit('.')
                .next()
                .filter(|part| !part.is_empty())
                .unwrap_or(id)
                .to_owned(),
        );
        return ResolvedFlowIdentity {
            identity: TransparentIdentity {
                app_keys: keys,
                process_names,
                app_label: label,
                process_pid: evidence.pid.filter(|pid| *pid != 0),
                executable_path: None,
            }
            .sanitized(),
            trust: IdentityEvidenceTrust::ExtensionSnapshot,
            detail: Some("path_unavailable".to_owned()),
        };
    }

    ResolvedFlowIdentity {
        identity: TransparentIdentity {
            app_keys: Vec::new(),
            process_names: Vec::new(),
            app_label: evidence.process_name.clone().filter(|name| {
                !name.is_empty() && name.len() <= 128 && !name.chars().any(char::is_control)
            }),
            process_pid: evidence.pid.filter(|pid| *pid != 0),
            executable_path: None,
        }
        .sanitized(),
        trust: IdentityEvidenceTrust::Unidentified,
        detail: Some("identity_unavailable".to_owned()),
    }
}

// ── peer authentication ─────────────────────────────────────────

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut diff = 0u8;
    for (a, b) in left.iter().zip(right.iter()) {
        diff |= a ^ b;
    }
    diff == 0
}

#[cfg(target_os = "macos")]
fn validate_requirement(requirement: &str) -> Result<(), String> {
    use security_framework::os::macos::code_signing::SecRequirement;
    use std::str::FromStr;

    if requirement.trim().is_empty() || requirement.len() > 1024 {
        return Err("empty or oversized peer requirement".to_owned());
    }
    SecRequirement::from_str(requirement)
        .map(|_| ())
        .map_err(|error| format!("invalid peer requirement: {error}"))
}

#[cfg(target_os = "macos")]
fn verify_peer_signature(pid: i32, requirement: &str) -> Result<(), String> {
    use security_framework::os::macos::code_signing::{
        Flags, GuestAttributes, SecCode, SecRequirement,
    };
    use std::str::FromStr;

    let mut attributes = GuestAttributes::new();
    attributes.set_pid(pid);
    // The root-owned system extension bundle is unreadable to the host.
    // Ask Security.framework to validate the running code directly.
    // kSecGuestAttributeDynamicCode is exposed only as an unsafe extern static.
    use core_foundation::{base::TCFType, string::CFString};
    let dynamic_code = CFString::new("dynamicCode");
    attributes.set_other(
        dynamic_code.as_concrete_TypeRef(),
        core_foundation::boolean::CFBoolean::true_value(),
    );
    let code = SecCode::copy_guest_with_attribues(None, &attributes, Flags::NONE)
        .map_err(|error| format!("peer code lookup failed: {error}"))?;
    let requirement = SecRequirement::from_str(requirement)
        .map_err(|error| format!("requirement failed: {error}"))?;
    code.check_validity(Flags::NONE, &requirement)
        .map_err(|error| format!("peer code signature rejected: {error}"))
}

#[cfg(not(target_os = "macos"))]
fn validate_requirement(_requirement: &str) -> Result<(), String> {
    Err("platform does not support transparent peer authentication".to_owned())
}

#[cfg(not(target_os = "macos"))]
fn verify_peer_signature(_pid: i32, _requirement: &str) -> Result<(), String> {
    Err("platform does not support transparent peer authentication".to_owned())
}

// ── bridge server ───────────────────────────────────────────────

struct ServerContext {
    runtime: Arc<GatewayRuntime>,
    token: Arc<String>,
    own_uid: u32,
    peer_requirement: Option<String>,
    connected: Arc<AtomicU64>,
    bundle_cache: Arc<BundleIdCache>,
    tun_bypass_interface: Option<String>,
    tun_bypass_sessions: std::sync::Mutex<usize>,
    /// Live production TUN data plane while a TunSession is attached, so the
    /// service/UI can read its bounded TunStats without exposing internals.
    tun_plane: Arc<std::sync::Mutex<Option<Arc<TunDataPlane>>>>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunSessionReply {
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Holds the process-global gateway outbound bypass while one or more TUN
/// sessions are active on this bridge. Reference counted per bridge so a
/// disconnect of one session cannot unprotect another.
struct TunBypassSession {
    context: Arc<ServerContext>,
}

impl TunBypassSession {
    fn acquire(context: &Arc<ServerContext>) -> Result<Self, MeshError> {
        let mut sessions = context
            .tun_bypass_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *sessions == 0 {
            let interface =
                match context.tun_bypass_interface.as_deref() {
                    Some(name) => name.to_owned(),
                    None => match meshvia_connect::platform::select_underlay_interface(None) {
                        Ok(Some(interface)) => interface.name,
                        Ok(None) => return Err(MeshError::with_context(
                            meshvia_types::ErrorCode::PlatformUnsupported,
                            "no physical underlay interface is available for TUN outbound bypass",
                        )),
                        Err(error) => return Err(error),
                    },
                };
            meshvia_connect::platform::set_outbound_bypass_interface(&interface)?;
        }
        *sessions += 1;
        drop(sessions);
        Ok(Self {
            context: context.clone(),
        })
    }
}

impl Drop for TunBypassSession {
    fn drop(&mut self) {
        let mut sessions = self
            .context
            .tun_bypass_sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if *sessions > 0 {
            *sessions -= 1;
        }
        if *sessions == 0 {
            meshvia_connect::platform::clear_outbound_bypass_interface();
        }
    }
}

struct ClientGuard {
    connected: Arc<AtomicU64>,
}

impl Drop for ClientGuard {
    fn drop(&mut self) {
        self.connected.fetch_sub(1, Ordering::SeqCst);
    }
}

async fn send_json_line(stream: &mut UnixStream, value: &impl Serialize) -> Result<(), MeshError> {
    write_json_line(stream, value).await
}

async fn reject_auth(stream: &mut UnixStream, error: &str) -> Result<(), MeshError> {
    let reply = TransparentAuthReply {
        ok: false,
        protocol_version: TRANSPARENT_IPC_VERSION,
        gateway_available: false,
        error: Some(error.to_owned()),
    };
    send_json_line(stream, &reply).await?;
    let _ = stream.shutdown().await;
    Ok(())
}

/// A peer is trusted when it runs as the bridge's own user (protected by the
/// 0700 directory and 0600 token), or when it is the root system extension
/// and has passed the configured code-signature requirement. A root peer
/// without a verified requirement is never accepted.
fn peer_uid_authorized(peer_uid: u32, own_uid: u32, requirement_verified: bool) -> bool {
    peer_uid == own_uid || (peer_uid == 0 && requirement_verified)
}

fn invalid_flow_reply(error: &str) -> TransparentFlowReply {
    TransparentFlowReply {
        ok: false,
        decision: TransparentDecisionKind::FailClosed,
        connection_id: None,
        managed: false,
        app_policy_id: None,
        app_key: None,
        rule_id: None,
        outbound_label: None,
        error: Some(error.to_owned()),
        detail: Some(error.to_owned()),
    }
}

async fn handle_client(mut stream: UnixStream, context: Arc<ServerContext>) {
    context.connected.fetch_add(1, Ordering::SeqCst);
    let _guard = ClientGuard {
        connected: context.connected.clone(),
    };

    // Same-user check first: a different UID cannot even read the token.
    // macOS system extensions run as root in a global context, so the root
    // peer is allowed only when it proves the configured Developer ID
    // signature requirement below; other UIDs are rejected outright.
    let Ok(cred) = stream.peer_cred() else {
        return;
    };
    let peer_uid = cred.uid();
    if peer_uid != context.own_uid && peer_uid != 0 {
        return;
    }

    let hello_line = match tokio::time::timeout(HELLO_TIMEOUT, read_json_line(&mut stream)).await {
        Ok(Ok(Some(line))) => line,
        Ok(Ok(None)) => return,
        Ok(Err(_)) => {
            let _ = reject_auth(&mut stream, "bad_request").await;
            return;
        }
        Err(_) => return,
    };
    let hello: TransparentHello = match serde_json::from_slice(&hello_line) {
        Ok(value) => value,
        Err(_) => {
            let _ = reject_auth(&mut stream, "bad_request").await;
            return;
        }
    };
    if hello.token.len() > MAX_TOKEN_LEN
        || hello.client.is_empty()
        || hello.client.len() > MAX_CLIENT_LEN
        || hello.client.chars().any(|c| c.is_control())
    {
        let _ = reject_auth(&mut stream, "bad_request").await;
        return;
    }
    if hello.version != TRANSPARENT_IPC_VERSION {
        let _ = reject_auth(&mut stream, "unsupported_version").await;
        return;
    }
    if !constant_time_eq(hello.token.as_bytes(), context.token.as_bytes()) {
        let _ = reject_auth(&mut stream, "auth_failed").await;
        return;
    }
    let requirement_verified = if let Some(requirement) = context.peer_requirement.as_deref() {
        match cred.pid() {
            Some(pid) => verify_peer_signature(pid, requirement).is_ok(),
            None => false,
        }
    } else {
        false
    };
    if context.peer_requirement.is_some() && !requirement_verified {
        let _ = reject_auth(&mut stream, "peer_signature_rejected").await;
        return;
    }
    if !peer_uid_authorized(peer_uid, context.own_uid, requirement_verified) {
        let _ = reject_auth(&mut stream, "peer_uid_rejected").await;
        return;
    }

    let status = context.runtime.status().await;
    let auth = TransparentAuthReply {
        ok: true,
        protocol_version: TRANSPARENT_IPC_VERSION,
        gateway_available: status.state == GatewayState::Running,
        error: None,
    };
    if send_json_line(&mut stream, &auth).await.is_err() {
        return;
    }

    loop {
        let line = match read_json_line(&mut stream).await {
            Ok(Some(line)) => line,
            _ => return,
        };
        let request: TransparentRequest = match serde_json::from_slice(&line) {
            Ok(request) => request,
            Err(_) => {
                let _ = send_json_line(
                    &mut stream,
                    &TransparentErrorReply {
                        ok: false,
                        error: "invalid_request".to_owned(),
                    },
                )
                .await;
                return;
            }
        };
        match request {
            TransparentRequest::Status => {
                let status = context.runtime.status().await;
                let reply = TransparentStatusReply {
                    ok: true,
                    protocol_version: TRANSPARENT_IPC_VERSION,
                    gateway_available: status.state == GatewayState::Running,
                    gateway_generation: Some(status.generation),
                    enabled: true,
                };
                if send_json_line(&mut stream, &reply).await.is_err() {
                    return;
                }
            }
            TransparentRequest::Evaluate { meta } => {
                let reply = match evaluate_request(&context, &meta).await {
                    Ok(decision) => TransparentEvaluateReply {
                        ok: true,
                        decision: Some(decision),
                        error: None,
                    },
                    Err(error) => TransparentEvaluateReply {
                        ok: false,
                        decision: None,
                        error: Some(error.code.clone()),
                    },
                };
                if send_json_line(&mut stream, &reply).await.is_err() {
                    return;
                }
            }
            TransparentRequest::TunSession => {
                let _bypass_guard = match TunBypassSession::acquire(&context) {
                    Ok(guard) => guard,
                    Err(error) => {
                        let reply = TunSessionReply {
                            ok: false,
                            error: Some(
                                error
                                    .context
                                    .clone()
                                    .unwrap_or_else(|| error.code.name().to_owned()),
                            ),
                        };
                        let _ = send_json_line(&mut stream, &reply).await;
                        let _ = stream.shutdown().await;
                        return;
                    }
                };
                if send_json_line(
                    &mut stream,
                    &TunSessionReply {
                        ok: true,
                        error: None,
                    },
                )
                .await
                .is_err()
                {
                    return;
                }
                let plane = meshvia_gateway::tun::TunDataPlane::new(
                    context.runtime.clone(),
                    meshvia_gateway::tun::TunConfig::default(),
                );
                if let Ok(mut slot) = context.tun_plane.lock() {
                    *slot = Some(plane.clone());
                }
                let (reader, writer) = meshvia_gateway::tun::split_framed_packet_stream(stream);
                let result = plane
                    .run(Box::new(reader), Box::new(writer), CancellationToken::new())
                    .await;
                if let Ok(mut slot) = context.tun_plane.lock() {
                    if slot
                        .as_ref()
                        .is_some_and(|current| Arc::ptr_eq(current, &plane))
                    {
                        *slot = None;
                    }
                }
                if let Err(error) = result {
                    eprintln!(
                        "[tun-bridge] packet session ended with error: {} ({})",
                        error.code.name(),
                        error.context.as_deref().unwrap_or("")
                    );
                }
                return;
            }
            TransparentRequest::TcpFlow { meta } => {
                let resolved = match prepare_flow(&context, &meta) {
                    Ok(value) => value,
                    Err(error) => {
                        let reply = invalid_flow_reply(&error.message);
                        let _ = write_json_line(&mut stream, &reply).await;
                        return;
                    }
                };
                if resolved.trust == IdentityEvidenceTrust::Unidentified
                    && resolved.identity.app_keys.is_empty()
                {
                    // Unidentified system traffic is not dropped here: the
                    // gateway still evaluates global rules for the target.
                }
                let _ = context
                    .runtime
                    .serve_transparent_tcp(stream, resolved.target, resolved.identity)
                    .await;
                return;
            }
            TransparentRequest::UdpFlow { meta } => {
                let resolved = match prepare_flow(&context, &meta) {
                    Ok(value) => value,
                    Err(error) => {
                        let reply = invalid_flow_reply(&error.message);
                        let _ = write_json_line(&mut stream, &reply).await;
                        return;
                    }
                };
                let _ = context
                    .runtime
                    .serve_transparent_udp(stream, resolved.target, resolved.identity)
                    .await;
                return;
            }
        }
    }
}

struct PreparedFlow {
    target: ProxyTarget,
    identity: TransparentIdentity,
    #[allow(dead_code)]
    trust: IdentityEvidenceTrust,
}

async fn evaluate_request(
    context: &ServerContext,
    meta: &TransparentFlowMeta,
) -> Result<TransparentDecision, NetworkError> {
    let prepared = prepare_flow(context, meta)?;
    Ok(context
        .runtime
        .evaluate_transparent_flow(&prepared.target, &prepared.identity)
        .await)
}

fn prepare_flow(
    context: &ServerContext,
    meta: &TransparentFlowMeta,
) -> Result<PreparedFlow, NetworkError> {
    meta.validate().map_err(|error| {
        NetworkError::with_detail("invalid_flow", "流程元数据无效", error.to_string())
    })?;
    let target = meta.target().map_err(|error| {
        NetworkError::with_detail("invalid_flow", "流程目标无效", error.to_string())
    })?;
    let resolved = resolve_flow_identity(&meta.identity, &context.bundle_cache);
    Ok(PreparedFlow {
        target,
        identity: resolved.identity,
        trust: resolved.trust,
    })
}

async fn run_bridge(
    listener: UnixListener,
    context: Arc<ServerContext>,
    cancel: CancellationToken,
) {
    let mut clients = tokio::task::JoinSet::new();
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            joined = clients.join_next(), if !clients.is_empty() => {
                let _ = joined;
            }
            accepted = listener.accept() => {
                match accepted {
                    Ok((stream, _)) => {
                        if clients.len() >= MAX_BRIDGE_CLIENTS {
                            drop(stream);
                            continue;
                        }
                        clients.spawn(handle_client(stream, context.clone()));
                    }
                    Err(error) if error.kind() == std::io::ErrorKind::Interrupted => continue,
                    Err(_) => break,
                }
            }
        }
    }
    clients.abort_all();
    while clients.join_next().await.is_some() {}
}

fn generate_token() -> NetworkResult<String> {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).map_err(|error| {
        NetworkError::with_detail("token_failed", "无法生成本地 IPC 令牌", error.to_string())
    })?;
    Ok(hex::encode(bytes))
}

/// macOS `sockaddr_un` paths are limited to 104 bytes including the NUL
/// terminator. Long state directories fall back to a short per-user
/// directory under `/tmp` (created/verified 0700 by the caller).
fn bridge_ipc_dir(state_dir: &Path, uid: u32) -> (PathBuf, Option<PathBuf>) {
    use std::os::unix::ffi::OsStrExt as _;
    let candidate = state_dir.join("bridge.sock");
    if candidate.as_os_str().as_bytes().len() < 104 {
        return (state_dir.to_path_buf(), None);
    }
    let digest = Sha256::digest(state_dir.as_os_str().as_bytes());
    let dir = PathBuf::from("/tmp").join(format!("muxlayer-t-{uid}-{}", hex::encode(&digest[..8])));
    (dir.clone(), Some(dir))
}

/// Create or validate a private fallback IPC directory. Never follows a
/// symlink and never accepts a directory owned by another user or writable by
/// anyone else.
fn ensure_private_bridge_dir(dir: &Path, own_uid: u32) -> NetworkResult<()> {
    match std::fs::symlink_metadata(dir) {
        Ok(meta) => {
            if !meta.is_dir() || meta.uid() != own_uid || meta.mode() & 0o077 != 0 {
                return Err(NetworkError::with_detail(
                    "bridge_io",
                    "透明代理 IPC 兜底目录不安全",
                    format!("unexpected owner or mode at {}", dir.display()),
                ));
            }
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            std::fs::DirBuilder::new()
                .mode(0o700)
                .create(dir)
                .map_err(|error| {
                    NetworkError::with_detail(
                        "bridge_io",
                        "无法创建透明代理 IPC 兜底目录",
                        error.to_string(),
                    )
                })?;
            std::fs::set_permissions(dir, PermissionsExt::from_mode(0o700)).map_err(|error| {
                NetworkError::with_detail(
                    "bridge_io",
                    "无法设置透明代理 IPC 兜底目录权限",
                    error.to_string(),
                )
            })?;
        }
        Err(error) => {
            return Err(NetworkError::with_detail(
                "bridge_io",
                "无法读取透明代理 IPC 兜底目录",
                error.to_string(),
            ));
        }
    }
    Ok(())
}

/// Start the bridge server on `state_dir/transparent/bridge.sock`.
pub(crate) fn spawn_bridge(
    runtime: Arc<GatewayRuntime>,
    state_dir: &Path,
    options: TransparentBridgeOptions,
) -> NetworkResult<TransparentBridgeHandle> {
    if !platform_supported() {
        return Err(NetworkError::new(
            "platform_unsupported",
            "当前平台不支持 macOS 透明应用代理桥接",
        ));
    }
    if let Some(requirement) = options.peer_requirement.as_deref() {
        validate_requirement(requirement).map_err(|error| {
            NetworkError::with_detail("invalid_peer_requirement", "扩展签名校验规则无效", error)
        })?;
    }
    let dir = state_dir.to_path_buf();
    std::fs::create_dir_all(&dir).map_err(|error| {
        NetworkError::with_detail("bridge_io", "无法创建透明代理 IPC 目录", error.to_string())
    })?;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).map_err(|error| {
        NetworkError::with_detail(
            "bridge_io",
            "无法设置透明代理 IPC 目录权限",
            error.to_string(),
        )
    })?;
    let own_uid = std::fs::metadata(&dir)
        .map_err(|error| {
            NetworkError::with_detail("bridge_io", "无法读取透明代理 IPC 目录", error.to_string())
        })?
        .uid();
    let (ipc_dir, cleanup_dir) = bridge_ipc_dir(&dir, own_uid);
    if let Some(fallback) = cleanup_dir.as_deref() {
        ensure_private_bridge_dir(fallback, own_uid)?;
    }
    let socket_path = ipc_dir.join("bridge.sock");
    let token_path = ipc_dir.join("bridge.token");
    if socket_path.exists() {
        match std::os::unix::net::UnixStream::connect(&socket_path) {
            Ok(_) => {
                return Err(NetworkError::new(
                    "bridge_already_running",
                    "透明应用代理桥接已在运行",
                ))
            }
            Err(_) => {
                let _ = std::fs::remove_file(&socket_path);
            }
        }
    }
    let token = generate_token()?;
    let std_listener = std::os::unix::net::UnixListener::bind(&socket_path).map_err(|error| {
        NetworkError::with_detail(
            "bridge_io",
            "无法绑定透明代理 IPC 套接字",
            error.to_string(),
        )
    })?;
    std_listener.set_nonblocking(true).map_err(|error| {
        NetworkError::with_detail(
            "bridge_io",
            "无法设置透明代理 IPC 套接字",
            error.to_string(),
        )
    })?;
    std::fs::set_permissions(&socket_path, std::fs::Permissions::from_mode(0o600)).map_err(
        |error| {
            let _ = std::fs::remove_file(&socket_path);
            NetworkError::with_detail("bridge_io", "无法设置 IPC 套接字权限", error.to_string())
        },
    )?;
    {
        use std::io::Write as _;
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .truncate(true)
            .write(true)
            .mode(0o600)
            .open(&token_path)
            .map_err(|error| {
                let _ = std::fs::remove_file(&socket_path);
                NetworkError::with_detail(
                    "bridge_io",
                    "无法写入透明代理令牌文件",
                    error.to_string(),
                )
            })?;
        file.write_all(token.as_bytes()).map_err(|error| {
            let _ = std::fs::remove_file(&token_path);
            let _ = std::fs::remove_file(&socket_path);
            NetworkError::with_detail("bridge_io", "无法写入透明代理令牌", error.to_string())
        })?;
        file.flush().map_err(|error| {
            let _ = std::fs::remove_file(&token_path);
            let _ = std::fs::remove_file(&socket_path);
            NetworkError::with_detail("bridge_io", "无法刷新透明代理令牌", error.to_string())
        })?;
    }
    std::fs::set_permissions(&token_path, std::fs::Permissions::from_mode(0o600)).map_err(
        |error| NetworkError::with_detail("bridge_io", "无法设置令牌文件权限", error.to_string()),
    )?;
    let listener = match UnixListener::from_std(std_listener) {
        Ok(listener) => listener,
        Err(error) => {
            let _ = std::fs::remove_file(&token_path);
            let _ = std::fs::remove_file(&socket_path);
            return Err(NetworkError::with_detail(
                "bridge_io",
                "无法接管透明代理 IPC 监听",
                error.to_string(),
            ));
        }
    };
    let connected = Arc::new(AtomicU64::new(0));
    let tun_plane: Arc<std::sync::Mutex<Option<Arc<TunDataPlane>>>> =
        Arc::new(std::sync::Mutex::new(None));
    let context = Arc::new(ServerContext {
        runtime,
        token: Arc::new(token),
        own_uid,
        peer_requirement: options.peer_requirement.clone(),
        connected: connected.clone(),
        bundle_cache: Arc::new(BundleIdCache::new()),
        tun_bypass_interface: options.tun_bypass_interface.clone(),
        tun_bypass_sessions: std::sync::Mutex::new(0),
        tun_plane: tun_plane.clone(),
    });
    let cancel = CancellationToken::new();
    let task_cancel = cancel.clone();
    let task = tokio::spawn(run_bridge(listener, context, task_cancel));
    let info = TransparentBridgeInfo {
        socket_path: socket_path.to_string_lossy().into_owned(),
        token_path: token_path.to_string_lossy().into_owned(),
        protocol_version: TRANSPARENT_IPC_VERSION,
    };
    Ok(TransparentBridgeHandle {
        info,
        connected,
        peer_requirement_configured: options.peer_requirement.is_some(),
        cancel,
        task,
        socket_path,
        token_path,
        cleanup_dir,
        tun_plane,
    })
}

pub(crate) async fn stop_bridge(handle: TransparentBridgeHandle) {
    handle.cancel.cancel();
    let mut task = handle.task;
    if tokio::time::timeout(Duration::from_secs(3), &mut task)
        .await
        .is_err()
    {
        task.abort();
    }
    let _ = std::fs::remove_file(&handle.socket_path);
    let _ = std::fs::remove_file(&handle.token_path);
    if let Some(dir) = handle.cleanup_dir.as_deref() {
        let _ = std::fs::remove_dir(dir);
    }
}

pub(crate) fn bridge_snapshot(handle: &TransparentBridgeHandle) -> TransparentBridgeSnapshot {
    let tun_stats = handle
        .tun_plane
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|plane| plane.stats()));
    TransparentBridgeSnapshot {
        running: true,
        socket_path: Some(handle.info.socket_path.clone()),
        token_path: Some(handle.info.token_path.clone()),
        connected_clients: handle.connected.load(Ordering::SeqCst),
        peer_requirement_configured: handle.peer_requirement_configured,
        tun_stats,
    }
}

#[cfg(test)]
mod tests {
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore = "requires a running root-owned MuxLayer system extension"]
    fn verifies_running_transparent_extension() {
        let pid = std::env::var("MUXLAYER_TEST_EXTENSION_PID")
            .unwrap()
            .parse()
            .unwrap();
        let requirement = r#"identifier "com.mengmian.agentgate.transparent" and anchor apple generic and certificate leaf[subject.OU] = "2X563CM9Y5""#;
        super::verify_peer_signature(pid, requirement).unwrap();
        assert!(super::verify_peer_signature(
            pid,
            &requirement.replace("2X563CM9Y5", "WRONGTEAM0")
        )
        .is_err());
    }

    use super::*;

    #[test]
    fn constant_time_compare_requires_exact_match() {
        assert!(constant_time_eq(b"token", b"token"));
        assert!(!constant_time_eq(b"token", b"tokeN"));
        assert!(!constant_time_eq(b"short", b"longer"));
        assert!(!constant_time_eq(b"", b"x"));
    }

    #[test]
    fn bundle_id_validation_rejects_spoof_shapes() {
        assert!(valid_bundle_id("com.example.app"));
        assert!(valid_bundle_id("com.example.app-1_x"));
        assert!(!valid_bundle_id(""));
        assert!(!valid_bundle_id(".com.example"));
        assert!(!valid_bundle_id("com..example"));
        assert!(!valid_bundle_id("com.example app"));
        assert!(!valid_bundle_id(&"a".repeat(300)));
    }

    #[test]
    fn path_sanitizer_rejects_traversal_and_relative_paths() {
        assert_eq!(
            sanitized_path("/Applications/A.app/Contents/MacOS/A/").as_deref(),
            Some("/Applications/A.app/Contents/MacOS/A")
        );
        assert!(sanitized_path("/usr/bin/../etc/passwd").is_none());
        assert!(sanitized_path("relative/path").is_none());
        assert!(sanitized_path("").is_none());
    }

    #[test]
    fn peer_authorization_accepts_root_only_with_verified_signature() {
        assert!(peer_uid_authorized(501, 501, false));
        assert!(peer_uid_authorized(501, 501, true));
        assert!(peer_uid_authorized(0, 501, true));
        assert!(!peer_uid_authorized(0, 501, false));
        assert!(!peer_uid_authorized(502, 501, true));
        assert!(!peer_uid_authorized(501, 0, false));
    }

    #[test]
    fn long_state_dirs_use_a_short_socket_directory() {
        let short = Path::new("/tmp/mlr9-short");
        assert_eq!(bridge_ipc_dir(short, 501), (short.to_path_buf(), None));
        let long = Path::new("/tmp/mux-final-w1/home/Library/Application Support/com.mengmian.agentgate/network/transparent");
        let socket = long.join("bridge.sock");
        assert!(socket.as_os_str().len() >= 104);
        let (dir, cleanup) = bridge_ipc_dir(long, 501);
        assert_ne!(dir, long);
        assert_eq!(cleanup.as_deref(), Some(dir.as_path()));
        let socket = dir.join("bridge.sock");
        assert!(
            socket.as_os_str().len() < 104,
            "short socket path: {}",
            socket.display()
        );
        assert_eq!(dir.parent(), Some(Path::new("/tmp")));
        assert!(
            dir.file_name()
                .and_then(|name| name.to_str())
                .is_some_and(|name| name.starts_with("muxlayer-t-501-")),
            "fallback dir: {}",
            dir.display()
        );
        assert_ne!(bridge_ipc_dir(long, 502).0, dir);
    }

    #[test]
    fn production_options_require_a_signature_requirement() {
        let options = TransparentBridgeOptions {
            peer_requirement: None,
            tun_bypass_interface: None,
        };
        assert!(options.peer_requirement.is_none());
        let default = TransparentBridgeOptions::production_default();
        assert!(default.peer_requirement.is_some());
        if std::env::var("MUXLAYER_TRANSPARENT_PEER_REQUIREMENT").is_err() {
            assert_eq!(
                default.peer_requirement.as_deref(),
                Some(DEFAULT_TRANSPARENT_PEER_REQUIREMENT)
            );
        }
    }
}
