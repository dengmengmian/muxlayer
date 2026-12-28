//! In-process SSH terminal, one-time setup and host-key trust.
//!
//! A configured device has exactly one SSH identity: a MeshVia-owned Ed25519
//! key, a remote macOS user and a host-key trust record keyed by the Mesh
//! device id. The system `ssh` alias renders from the same profile and reads
//! the same known_hosts file, so GUI and Terminal cannot drift into two
//! different identities.
//!
//! Mesh membership never bypasses SSH authentication. The first setup may use
//! the system SSH agent or a password once to install the MeshVia public key;
//! later connections use only the managed key.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use meshvia_connect::identity::DeviceId;
use meshvia_connect::wire::now_ms;
use russh::client::{self, AuthResult, Handle, KeyboardInteractiveAuthResponse};
use russh::keys::agent::client::AgentClient;
use russh::keys::agent::AgentIdentity;
use russh::keys::known_hosts::{
    check_known_hosts_path, known_host_keys_path, learn_known_hosts_path,
};
use russh::keys::ssh_key::{HashAlg, PublicKey};
use russh::keys::{PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use serde::Serialize;
use tokio::sync::{mpsc, Notify};
use tokio_util::sync::CancellationToken;
use zeroize::Zeroizing;

use meshvia_types::{ErrorCode, MeshError};

const SSH_PORT: u16 = 22;
const PENDING_TTL_MS: u64 = 5 * 60 * 1000;
const SCRIPT_TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Debug, Clone, Copy, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum SshErrorKind {
    UnknownHostKey,
    HostKeyChanged,
    AuthRequired,
    AuthFailed,
    SetupRequired,
    Conflict,
    ConnectionFailed,
    PermissionDenied,
    RemoteServiceUnavailable,
    Protocol,
    Cancelled,
    Io,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostKeyPrompt {
    pub device_id: String,
    pub fingerprint: String,
    pub algorithm: String,
    pub changed: bool,
}

#[derive(Debug, Clone, Serialize)]
pub struct HostKeyInspection {
    pub fingerprint: String,
    pub algorithm: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct SshError {
    pub kind: SshErrorKind,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host_key: Option<HostKeyPrompt>,
}

impl SshError {
    pub fn new(kind: SshErrorKind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            host_key: None,
        }
    }

    fn host_key(kind: SshErrorKind, prompt: HostKeyPrompt) -> Self {
        Self {
            kind,
            message: if prompt.changed {
                "the SSH host key changed; verify the device before trusting it".to_owned()
            } else {
                "the SSH host key is not trusted yet".to_owned()
            },
            host_key: Some(prompt),
        }
    }
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum TerminalEvent {
    /// Authentication and PTY startup succeeded; the remote shell is running.
    /// `persistent` is true only when the PTY is owned by a remote screen
    /// session that survives an SSH transport loss.
    Ready {
        persistent: bool,
    },
    /// The transport was lost and the session task is reconnecting without
    /// user action. Input received during this phase is reported as dropped,
    /// never replayed.
    Reconnecting {
        attempt: u32,
        delay_ms: u64,
        reason: String,
    },
    /// A new SSH transport is attached. `persistent` distinguishes the
    /// original remote PTY from a replacement shell.
    Restored {
        attempt: u32,
        persistent: bool,
    },
    /// Input arrived while no transport existed and was not sent.
    InputDropped {
        bytes: u64,
    },
    /// A write was in flight when the transport failed; delivery is unknown.
    /// It is intentionally not retried.
    InputUncertain {
        bytes: u64,
    },
    Data {
        stream: u8,
        data: String,
    },
    /// Periodic liveness marker from the local session task. It proves the
    /// task and its `select!` loop are alive; it does not claim the remote is
    /// producing output (idle shells are healthy).
    Heartbeat {
        at_ms: u64,
    },
    Exit {
        code: u32,
    },
    Closed {
        reason: String,
    },
    Error {
        message: String,
    },
}

#[derive(Debug)]
pub enum TerminalCommand {
    Write(Vec<u8>),
    Resize { cols: u32, rows: u32 },
    Close,
}

/// Output flow control shared with the window. The frontend acknowledges
/// bytes after xterm has parsed them; the reader pauses before buffering more
/// than `OUTPUT_HIGH_WATER_MARK` unacknowledged bytes, which propagates
/// backpressure to the SSH channel instead of growing memory without bound.
pub struct TerminalFlow {
    produced: AtomicU64,
    acked: AtomicU64,
    closed: AtomicBool,
    notify: Notify,
}

impl TerminalFlow {
    fn new() -> Self {
        Self {
            produced: AtomicU64::new(0),
            acked: AtomicU64::new(0),
            closed: AtomicBool::new(false),
            notify: Notify::new(),
        }
    }

    fn produced(&self, bytes: usize) {
        self.produced.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    fn ack(&self, bytes: usize) {
        if bytes == 0 {
            return;
        }
        // Multiple Tauri commands can acknowledge concurrently; `fetch_add`
        // keeps every byte accounted for. `pending` saturates at zero, so a
        // late ack beyond `produced` is harmless.
        self.acked.fetch_add(bytes as u64, Ordering::Relaxed);
        self.notify.notify_waiters();
    }

    fn pending(&self) -> u64 {
        self.produced
            .load(Ordering::Relaxed)
            .saturating_sub(self.acked.load(Ordering::Relaxed))
    }

    fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        self.notify.notify_waiters();
    }
}

pub struct TerminalSession {
    pub id: String,
    pub events: mpsc::UnboundedReceiver<TerminalEvent>,
    pub flow: Arc<TerminalFlow>,
}

#[derive(Debug)]
pub(crate) struct ClientError(String);

impl std::fmt::Display for ClientError {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter.write_str(&self.0)
    }
}

impl std::error::Error for ClientError {}

async fn ssh_agent_available() -> bool {
    #[cfg(unix)]
    {
        AgentClient::connect_env().await.is_ok()
    }
    #[cfg(windows)]
    {
        AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent")
            .await
            .is_ok()
    }
    #[cfg(not(any(unix, windows)))]
    {
        false
    }
}

impl From<russh::Error> for ClientError {
    fn from(error: russh::Error) -> Self {
        Self(format!("ssh: {error}"))
    }
}

#[derive(Debug, Clone)]
struct PendingKey {
    key: PublicKey,
    prompt: HostKeyPrompt,
    recorded_at_ms: u64,
}

pub(crate) struct ClientHandler {
    device_id_label: String,
    device_id_hex: String,
    known_hosts: PathBuf,
    port: u16,
    pending: Arc<Mutex<HashMap<String, PendingKey>>>,
    outcome: Arc<Mutex<Option<HostKeyPrompt>>>,
}

impl ClientHandler {
    fn public_key(key: &PublicKeyOrCertificate) -> PublicKey {
        match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            PublicKeyOrCertificate::Certificate(certificate) => {
                certificate.public_key().clone().into()
            }
        }
    }
}

impl russh::client::Handler for ClientHandler {
    type Error = ClientError;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let key = Self::public_key(server_public_key);
        let prompt = HostKeyPrompt {
            device_id: self.device_id_hex.clone(),
            fingerprint: key.fingerprint(HashAlg::Sha256).to_string(),
            algorithm: key.algorithm().to_string(),
            changed: false,
        };
        *self
            .outcome
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(prompt.clone());
        match check_known_hosts_path(&self.device_id_label, self.port, &key, &self.known_hosts) {
            Ok(true) => Ok(true),
            Ok(false) => {
                let prompt = HostKeyPrompt {
                    changed: false,
                    ..prompt
                };
                self.remember(prompt, key);
                Ok(false)
            }
            Err(_) => {
                let prompt = HostKeyPrompt {
                    changed: true,
                    ..prompt
                };
                self.remember(prompt, key);
                Ok(false)
            }
        }
    }
}

impl ClientHandler {
    fn remember(&self, prompt: HostKeyPrompt, key: PublicKey) {
        *self
            .outcome
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(prompt.clone());
        // `trust_host_key` looks the pending key up by the known-hosts label
        // (`meshvia-<hex>`), not by the raw device id carried in the prompt.
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                self.device_id_label.clone(),
                PendingKey {
                    key,
                    prompt,
                    recorded_at_ms: now_ms(),
                },
            );
    }
}

#[derive(Debug, Clone)]
pub struct ManagedKey {
    pub path: PathBuf,
    pub public_line: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct RemoteTerminalSession {
    /// The terminal session id (the part after `meshvia-`), safe to pass back
    /// to the terminal window and to `end_remote_session_by_id`.
    pub id: String,
    pub name: String,
    pub attached: bool,
}

fn parse_screen_list(output: &str) -> Vec<RemoteTerminalSession> {
    let mut sessions = Vec::new();
    for line in output.lines() {
        let line = line.trim();
        let Some((pid_name, state)) = line.split_once(char::is_whitespace) else {
            continue;
        };
        let Some((_pid, name)) = pid_name.split_once('.') else {
            continue;
        };
        let Some(id) = name.strip_prefix("meshvia-") else {
            continue;
        };
        if !valid_session_id(id) {
            continue;
        }
        sessions.push(RemoteTerminalSession {
            id: id.to_owned(),
            name: name.to_owned(),
            attached: state.trim_start().starts_with("(Attached)"),
        });
    }
    sessions.sort_by(|left, right| left.id.cmp(&right.id));
    sessions.dedup_by(|left, right| left.id == right.id);
    sessions
}

#[derive(Clone)]
struct TerminalTarget {
    device: DeviceId,
    address: std::net::IpAddr,
    username: String,
    key_path: PathBuf,
}

struct TerminalHandle {
    commands: mpsc::UnboundedSender<TerminalCommand>,
    flow: Arc<TerminalFlow>,
    target: TerminalTarget,
    /// Present only when this terminal's PTY is owned by a remote screen
    /// session. It is the exact `-S` name used to attach and to end the
    /// session explicitly.
    screen_name: Option<String>,
}

/// Structured, content-free terminal diagnostics. It records byte counts,
/// timing, queue depth and session lifecycle so an input/output stall can be
/// attributed to a layer without logging commands, pasted text or secrets.
struct TerminalDiag {
    file: Mutex<Option<std::fs::File>>,
    started: std::time::Instant,
}

impl TerminalDiag {
    fn open(state_dir: &Path) -> Self {
        let path = state_dir.join("terminal-diag.log");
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
            file: Mutex::new(file),
            started: std::time::Instant::now(),
        }
    }

    fn note(&self, event: &str, session: &str, bytes: usize, detail: &str) {
        use std::io::Write as _;
        let mut guard = self
            .file
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(file) = guard.as_mut() else {
            return;
        };
        let line = serde_json::json!({
            "t_ms": self.started.elapsed().as_millis() as u64,
            "event": event,
            "session": session,
            "bytes": bytes,
            "detail": detail,
        });
        let _ = writeln!(file, "{line}");
    }
}

struct TerminalTrace {
    id: String,
    diag: Arc<TerminalDiag>,
}

impl TerminalTrace {
    fn note(&self, event: &str, bytes: usize, detail: &str) {
        self.diag.note(event, &self.id, bytes, detail);
    }
}

#[derive(Clone)]
pub struct SshManager {
    state_dir: PathBuf,
    known_hosts: PathBuf,
    port: u16,
    pending: Arc<Mutex<HashMap<String, PendingKey>>>,
    sessions: Arc<Mutex<HashMap<String, TerminalHandle>>>,
    diag: Arc<TerminalDiag>,
}

fn host_label(device: DeviceId) -> String {
    format!("meshvia-{}", device.to_hex())
}

pub(crate) fn valid_username(username: &str) -> bool {
    !username.is_empty()
        && username.len() <= 64
        && !username.contains('/')
        && !username.contains('\\')
        && !username.chars().any(char::is_control)
        && !username.chars().any(char::is_whitespace)
}

/// Session ids come from either the backend or the window that owns the
/// terminal. Keep them opaque and filename/event safe.
pub(crate) fn valid_session_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

fn key_marker(device: DeviceId) -> String {
    format!("meshvia:{}", device.to_hex())
}

fn normalized_public_line(
    device: DeviceId,
    key: &PublicKey,
    public_path: &Path,
) -> Result<String, SshError> {
    let encoded = match std::fs::read_to_string(public_path) {
        Ok(contents) => contents,
        Err(_) => key.to_openssh().map_err(|error| {
            SshError::new(
                SshErrorKind::Io,
                format!("encoding the SSH public key failed: {error}"),
            )
        })?,
    };
    let mut fields = encoded.split_whitespace();
    let algorithm = fields.next().ok_or_else(|| {
        SshError::new(
            SshErrorKind::Io,
            "the SSH public key file is empty or malformed",
        )
    })?;
    let body = fields.next().ok_or_else(|| {
        SshError::new(
            SshErrorKind::Io,
            "the SSH public key file is missing its base64 body",
        )
    })?;
    if !algorithm.starts_with("ssh-") && !algorithm.starts_with("ecdsa-") {
        return Err(SshError::new(
            SshErrorKind::Io,
            "the SSH public key uses an unsupported algorithm",
        ));
    }
    Ok(format!("{algorithm} {body} {}", key_marker(device)))
}

impl SshManager {
    pub fn new(state_dir: &Path) -> Result<Self, MeshError> {
        std::fs::create_dir_all(state_dir).map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("creating {} failed: {error}", state_dir.display()),
            )
        })?;
        let known_hosts = state_dir.join("ssh_known_hosts");
        if !known_hosts.exists() {
            std::fs::write(&known_hosts, b"").map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("creating {} failed: {error}", known_hosts.display()),
                )
            })?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&known_hosts, std::fs::Permissions::from_mode(0o600))
                .map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!("chmod {} failed: {error}", known_hosts.display()),
                    )
                })?;
        }
        Ok(Self {
            state_dir: state_dir.to_path_buf(),
            known_hosts,
            port: SSH_PORT,
            pending: Arc::new(Mutex::new(HashMap::new())),
            sessions: Arc::new(Mutex::new(HashMap::new())),
            diag: Arc::new(TerminalDiag::open(state_dir)),
        })
    }

    pub fn known_hosts_path(&self) -> &Path {
        &self.known_hosts
    }

    /// Test/fault-injection constructor: the production desktop always uses
    /// port 22, but an integration test may front sshd with a controllable
    /// local proxy to inject a transport loss deterministically.
    pub fn with_port(state_dir: &Path, port: u16) -> Result<Self, MeshError> {
        let mut manager = Self::new(state_dir)?;
        manager.port = port;
        Ok(manager)
    }

    pub fn managed_key_path(&self, device: DeviceId) -> PathBuf {
        self.state_dir
            .join("ssh")
            .join(format!("id_ed25519_{}", &device.to_hex()[..16]))
    }

    pub fn key_marker(device: DeviceId) -> String {
        key_marker(device)
    }

    pub fn host_key_fingerprints(&self, device: DeviceId) -> Vec<String> {
        known_host_keys_path(&host_label(device), self.port, &self.known_hosts)
            .unwrap_or_default()
            .into_iter()
            .map(|(_, key)| key.fingerprint(HashAlg::Sha256).to_string())
            .collect()
    }

    pub fn host_key_algorithms(&self, device: DeviceId) -> Vec<String> {
        let mut algorithms: Vec<String> =
            known_host_keys_path(&host_label(device), self.port, &self.known_hosts)
                .unwrap_or_default()
                .into_iter()
                .map(|(_, key)| key.algorithm().to_string())
                .collect();
        algorithms.sort();
        algorithms.dedup();
        algorithms
    }

    pub fn host_key_trusted(&self, device: DeviceId) -> bool {
        !self.host_key_fingerprints(device).is_empty()
    }

    /// Confirm the exact key that was already presented during a failed
    /// connection attempt. There is no "trust any key" operation.
    pub fn trust_host_key(
        &self,
        device: DeviceId,
        fingerprint: &str,
        accept_changed: bool,
    ) -> Result<(), SshError> {
        let label = host_label(device);
        let pending = {
            let mut pending = self
                .pending
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            pending.retain(|_, key| now_ms().saturating_sub(key.recorded_at_ms) < PENDING_TTL_MS);
            pending.get(&label).cloned().ok_or_else(|| {
                SshError::new(
                    SshErrorKind::UnknownHostKey,
                    "no pending host key; retry the connection",
                )
            })?
        };
        if pending.prompt.fingerprint != fingerprint {
            return Err(SshError::new(
                SshErrorKind::HostKeyChanged,
                "the fingerprint does not match the key presented by the server",
            ));
        }
        let algorithm = pending.key.algorithm();
        let algorithm_name = algorithm.to_string();
        let recorded =
            known_host_keys_path(&label, self.port, &self.known_hosts).unwrap_or_default();
        let conflicting = recorded
            .iter()
            .any(|(_, key)| key.algorithm() == algorithm && *key != pending.key);
        if conflicting {
            if !pending.prompt.changed || !accept_changed {
                return Err(SshError::new(
                    SshErrorKind::HostKeyChanged,
                    "a different host key is already recorded for this device; explicit confirmation is required",
                ));
            }
            self.remove_known_host_entries(device, Some(&algorithm_name))?;
        }
        learn_known_hosts_path(&label, self.port, &pending.key, &self.known_hosts).map_err(
            |error| {
                SshError::new(
                    SshErrorKind::Io,
                    format!("writing known_hosts failed: {error}"),
                )
            },
        )?;
        self.set_known_hosts_permissions();
        self.pending
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .remove(&label);
        Ok(())
    }

    fn set_known_hosts_permissions(&self) {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ =
                std::fs::set_permissions(&self.known_hosts, std::fs::Permissions::from_mode(0o600));
        }
    }

    fn remove_known_host_entries(
        &self,
        device: DeviceId,
        algorithm: Option<&str>,
    ) -> Result<(), SshError> {
        let label = host_label(device);
        let contents = std::fs::read_to_string(&self.known_hosts).map_err(|error| {
            SshError::new(
                SshErrorKind::Io,
                format!("reading known_hosts failed: {error}"),
            )
        })?;
        let mut kept = String::new();
        for line in contents.lines() {
            let mut fields = line.split_whitespace();
            let host = fields.next();
            let key_type = fields.next();
            let remove = host == Some(label.as_str())
                && algorithm
                    .map(|algorithm| key_type == Some(algorithm))
                    .unwrap_or(true);
            if !remove {
                kept.push_str(line);
                kept.push('\n');
            }
        }
        if kept != contents {
            std::fs::write(&self.known_hosts, kept).map_err(|error| {
                SshError::new(
                    SshErrorKind::Io,
                    format!("writing known_hosts failed: {error}"),
                )
            })?;
            self.set_known_hosts_permissions();
        }
        Ok(())
    }

    pub fn forget_host_key(&self, device: DeviceId) -> Result<(), SshError> {
        self.remove_known_host_entries(device, None)
    }

    /// Generate (or reuse) the MeshVia-owned identity for a device. The key is
    /// created by the system `ssh-keygen` so the exact file is also usable by
    /// OpenSSH without a conversion layer.
    pub fn ensure_managed_key(&self, device: DeviceId) -> Result<ManagedKey, SshError> {
        let path = self.managed_key_path(device);
        let public_path = PathBuf::from(format!("{}.pub", path.display()));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                SshError::new(
                    SshErrorKind::Io,
                    format!("creating the SSH key directory failed: {error}"),
                )
            })?;
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
            }
        }
        if path.exists() {
            let key = PrivateKey::from_openssh(&std::fs::read(&path).map_err(|error| {
                SshError::new(
                    SshErrorKind::Io,
                    format!("reading the SSH key failed: {error}"),
                )
            })?)
            .map_err(|error| {
                SshError::new(
                    SshErrorKind::Io,
                    format!("the MeshVia SSH key is not a valid OpenSSH key: {error}"),
                )
            })?;
            if key.is_encrypted() {
                return Err(SshError::new(
                    SshErrorKind::AuthRequired,
                    "the MeshVia SSH key is encrypted; remove it and run setup again",
                ));
            }
            return Ok(ManagedKey {
                path,
                public_line: normalized_public_line(device, key.public_key(), &public_path)?,
            });
        }
        if public_path.exists() {
            return Err(SshError::new(
                SshErrorKind::Conflict,
                "a MeshVia SSH public key exists without its private key; remove the orphaned .pub file",
            ));
        }
        let comment = key_marker(device);
        let output = std::process::Command::new("ssh-keygen")
            .args(["-q", "-t", "ed25519", "-N", "", "-C", &comment, "-f"])
            .arg(&path)
            .output()
            .map_err(|error| {
                SshError::new(
                    SshErrorKind::Io,
                    format!("running ssh-keygen failed: {error}"),
                )
            })?;
        if !output.status.success() {
            let message = String::from_utf8_lossy(&output.stderr);
            return Err(SshError::new(
                SshErrorKind::Io,
                format!("ssh-keygen could not create the MeshVia SSH key: {message}"),
            ));
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).map_err(
                |error| {
                    SshError::new(
                        SshErrorKind::Io,
                        format!("chmod on the MeshVia SSH key failed: {error}"),
                    )
                },
            )?;
        }
        let key = PrivateKey::from_openssh(&std::fs::read(&path).map_err(|error| {
            SshError::new(
                SshErrorKind::Io,
                format!("reading the SSH key failed: {error}"),
            )
        })?)
        .map_err(|error| {
            SshError::new(
                SshErrorKind::Io,
                format!("ssh-keygen produced an invalid key: {error}"),
            )
        })?;
        Ok(ManagedKey {
            path,
            public_line: normalized_public_line(device, key.public_key(), &public_path)?,
        })
    }

    async fn connect_handshake(
        &self,
        device: DeviceId,
        address: std::net::IpAddr,
    ) -> Result<(Handle<ClientHandler>, Option<HostKeyPrompt>), SshError> {
        let outcome = Arc::new(Mutex::new(None));
        let handler = ClientHandler {
            device_id_label: host_label(device),
            device_id_hex: device.to_hex(),
            known_hosts: self.known_hosts.clone(),
            port: self.port,
            pending: self.pending.clone(),
            outcome: outcome.clone(),
        };
        let config = Arc::new(client::Config {
            inactivity_timeout: None,
            keepalive_interval: Some(Duration::from_secs(30)),
            keepalive_max: 3,
            nodelay: true,
            ..Default::default()
        });
        match client::connect(config, (address, self.port), handler).await {
            Ok(handle) => {
                let prompt = outcome
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone();
                Ok((handle, prompt))
            }
            Err(error) => {
                if let Some(prompt) = outcome
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .clone()
                {
                    return Err(SshError::host_key(
                        if prompt.changed {
                            SshErrorKind::HostKeyChanged
                        } else {
                            SshErrorKind::UnknownHostKey
                        },
                        prompt,
                    ));
                }
                Err(SshError::new(
                    SshErrorKind::ConnectionFailed,
                    format!("SSH connection failed: {error}"),
                ))
            }
        }
    }

    /// Observe the host key without authenticating or changing trust. A new
    /// key is returned as `UnknownHostKey` so the setup UI can show one
    /// fingerprint confirmation; a changed key is returned as an error.
    pub async fn inspect_host_key(
        &self,
        device: DeviceId,
        address: std::net::IpAddr,
    ) -> Result<HostKeyInspection, SshError> {
        let (handle, prompt) = self.connect_handshake(device, address).await?;
        let prompt = prompt.ok_or_else(|| {
            SshError::new(
                SshErrorKind::Protocol,
                "the SSH server did not present a host key",
            )
        })?;
        let _ = handle
            .disconnect(russh::Disconnect::ByApplication, "host key inspection", "")
            .await;
        Ok(HostKeyInspection {
            fingerprint: prompt.fingerprint,
            algorithm: prompt.algorithm,
        })
    }

    async fn authenticate_identity(
        &self,
        handle: &mut Handle<ClientHandler>,
        username: &str,
        key_path: &Path,
    ) -> Result<bool, SshError> {
        let bytes = std::fs::read(key_path).map_err(|error| {
            SshError::new(
                SshErrorKind::SetupRequired,
                format!("the MeshVia SSH key is missing: {error}"),
            )
        })?;
        let key = PrivateKey::from_openssh(&bytes).map_err(|error| {
            SshError::new(
                SshErrorKind::Io,
                format!("the MeshVia SSH key is unreadable: {error}"),
            )
        })?;
        if key.is_encrypted() {
            return Err(SshError::new(
                SshErrorKind::AuthRequired,
                "the MeshVia SSH key is encrypted and cannot be used automatically",
            ));
        }
        let key = PrivateKeyWithHashAlg::new(Arc::new(key), None);
        match handle.authenticate_publickey(username, key).await {
            Ok(AuthResult::Success) => Ok(true),
            Ok(_) => Ok(false),
            Err(error) => Err(SshError::new(
                SshErrorKind::Protocol,
                format!("public-key authentication failed: {error}"),
            )),
        }
    }

    async fn authenticate_agent(&self, handle: &mut Handle<ClientHandler>, username: &str) -> bool {
        #[cfg(unix)]
        {
            let Ok(mut agent) = AgentClient::connect_env().await else {
                return false;
            };
            return self
                .authenticate_agent_stream(handle, username, &mut agent)
                .await;
        }
        #[cfg(windows)]
        {
            let Ok(mut agent) =
                AgentClient::connect_named_pipe(r"\\.\pipe\openssh-ssh-agent").await
            else {
                return false;
            };
            return self
                .authenticate_agent_stream(handle, username, &mut agent)
                .await;
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = (handle, username);
            false
        }
    }

    async fn authenticate_agent_stream<S>(
        &self,
        handle: &mut Handle<ClientHandler>,
        username: &str,
        agent: &mut AgentClient<S>,
    ) -> bool
    where
        S: russh::keys::agent::client::AgentStream + Send + Unpin,
    {
        let Ok(identities) = agent.request_identities().await else {
            return false;
        };
        for identity in identities {
            let AgentIdentity::PublicKey { key, .. } = identity else {
                continue;
            };
            if let Ok(AuthResult::Success) = handle
                .authenticate_publickey_with(username, key, None, agent)
                .await
            {
                return true;
            }
        }
        false
    }

    async fn authenticate_password(
        &self,
        handle: &mut Handle<ClientHandler>,
        username: &str,
        password: &str,
    ) -> bool {
        if let Ok(AuthResult::Success) = handle.authenticate_password(username, password).await {
            return true;
        }
        match handle
            .authenticate_keyboard_interactive_start(username, None::<String>)
            .await
        {
            Ok(KeyboardInteractiveAuthResponse::Success) => true,
            Ok(KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. }) => {
                let responses = vec![password.to_owned(); prompts.len()];
                matches!(
                    handle
                        .authenticate_keyboard_interactive_respond(responses)
                        .await,
                    Ok(KeyboardInteractiveAuthResponse::Success)
                )
            }
            Ok(_) | Err(_) => false,
        }
    }

    /// One-time setup authentication: the managed key (if a previous setup was
    /// interrupted), then the system agent, then an explicit password.
    async fn authenticate_for_setup(
        &self,
        handle: &mut Handle<ClientHandler>,
        username: &str,
        key_path: Option<&Path>,
        password: Option<&Zeroizing<String>>,
    ) -> Result<(), SshError> {
        if let Some(key_path) = key_path {
            if key_path.exists()
                && self
                    .authenticate_identity(handle, username, key_path)
                    .await?
            {
                return Ok(());
            }
        }
        let agent_attempted = ssh_agent_available().await;
        if self.authenticate_agent(handle, username).await {
            return Ok(());
        }
        if let Some(password) = password {
            if self
                .authenticate_password(handle, username, password.as_str())
                .await
            {
                return Ok(());
            }
            return Err(SshError::new(
                SshErrorKind::AuthFailed,
                "SSH authentication was rejected",
            ));
        }
        if agent_attempted {
            Err(SshError::new(
                SshErrorKind::AuthFailed,
                "no SSH agent key was accepted by the server, and no password was supplied",
            ))
        } else {
            Err(SshError::new(
                SshErrorKind::AuthRequired,
                "no SSH agent key is available; enter the remote password to finish setup",
            ))
        }
    }

    async fn authenticate_agent_or_password(
        &self,
        handle: &mut Handle<ClientHandler>,
        username: &str,
        password: Option<&Zeroizing<String>>,
    ) -> Result<(), SshError> {
        let agent_attempted = ssh_agent_available().await;
        if self.authenticate_agent(handle, username).await {
            return Ok(());
        }
        if let Some(password) = password {
            if self
                .authenticate_password(handle, username, password.as_str())
                .await
            {
                return Ok(());
            }
            return Err(SshError::new(
                SshErrorKind::AuthFailed,
                "SSH authentication was rejected",
            ));
        }
        if agent_attempted {
            Err(SshError::new(
                SshErrorKind::AuthFailed,
                "no SSH agent key was accepted by the server",
            ))
        } else {
            Err(SshError::new(
                SshErrorKind::AuthRequired,
                "no SSH agent key is available; enter the remote password or load a key",
            ))
        }
    }

    async fn connect_for_sftp(
        &self,
        device: DeviceId,
        address: std::net::IpAddr,
        username: &str,
        password: Option<&Zeroizing<String>>,
    ) -> Result<Handle<ClientHandler>, SshError> {
        let (mut handle, _) = self.connect_handshake(device, address).await?;
        self.authenticate_agent_or_password(&mut handle, username, password)
            .await?;
        Ok(handle)
    }

    pub(crate) async fn connect_with_identity(
        &self,
        device: DeviceId,
        address: std::net::IpAddr,
        username: &str,
        key_path: &Path,
    ) -> Result<Handle<ClientHandler>, SshError> {
        if !key_path.exists() {
            return Err(SshError::new(
                SshErrorKind::SetupRequired,
                "the MeshVia SSH key is missing; run terminal setup again",
            ));
        }
        let (mut handle, _) = self.connect_handshake(device, address).await?;
        if self
            .authenticate_identity(&mut handle, username, key_path)
            .await?
        {
            Ok(handle)
        } else {
            Err(SshError::new(
                SshErrorKind::AuthFailed,
                "the MeshVia SSH key was rejected by the remote Mac; run terminal setup again",
            ))
        }
    }

    async fn exec_script(
        &self,
        handle: Handle<ClientHandler>,
        script: &str,
    ) -> Result<(u32, String), SshError> {
        let mut channel = handle.channel_open_session().await.map_err(|error| {
            SshError::new(
                SshErrorKind::Protocol,
                format!("opening SSH channel failed: {error}"),
            )
        })?;
        channel.exec(true, "sh -s").await.map_err(|error| {
            SshError::new(
                SshErrorKind::Protocol,
                format!("starting the remote setup command failed: {error}"),
            )
        })?;
        channel
            .data_bytes(script.as_bytes().to_vec())
            .await
            .map_err(|error| {
                SshError::new(
                    SshErrorKind::Protocol,
                    format!("sending the remote setup script failed: {error}"),
                )
            })?;
        channel.eof().await.map_err(|error| {
            SshError::new(
                SshErrorKind::Protocol,
                format!("closing the remote setup input failed: {error}"),
            )
        })?;
        let mut output = Vec::new();
        let mut exit = None;
        let collect = async {
            while let Some(message) = channel.wait().await {
                match message {
                    ChannelMsg::Data { data } => output.extend_from_slice(&data),
                    ChannelMsg::ExtendedData { data, .. } => output.extend_from_slice(&data),
                    ChannelMsg::ExitStatus { exit_status } => exit = Some(exit_status),
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
        };
        tokio::time::timeout(SCRIPT_TIMEOUT, collect)
            .await
            .map_err(|_| {
                SshError::new(SshErrorKind::Protocol, "the remote setup command timed out")
            })?;
        let _ = handle
            .disconnect(russh::Disconnect::ByApplication, "setup complete", "")
            .await;
        let text = String::from_utf8_lossy(&output).trim().to_owned();
        Ok((exit.unwrap_or(1), text))
    }

    /// Install the managed public key into the remote user's
    /// `~/.ssh/authorized_keys`. Only lines carrying this device's MeshVia
    /// marker are replaced; other keys are preserved byte-for-byte.
    pub async fn install_managed_key(
        &self,
        device: DeviceId,
        address: std::net::IpAddr,
        username: &str,
        password: Option<String>,
        key: &ManagedKey,
    ) -> Result<(), SshError> {
        if !valid_username(username) {
            return Err(SshError::new(
                SshErrorKind::PermissionDenied,
                "invalid SSH username",
            ));
        }
        let password = password.map(Zeroizing::new);
        let (mut handle, _) = self.connect_handshake(device, address).await?;
        self.authenticate_for_setup(&mut handle, username, Some(&key.path), password.as_ref())
            .await?;
        let script = install_key_script(device, &key.public_line);
        let (code, output) = self.exec_script(handle, &script).await?;
        if code != 0 {
            return Err(SshError::new(
                SshErrorKind::PermissionDenied,
                format!("the remote Mac refused the authorized_keys update: {output}"),
            ));
        }
        Ok(())
    }

    /// Prove that the managed key alone authenticates and can execute a
    /// command. This is the setup acceptance test, not just a handshake.
    pub async fn verify_managed_key(
        &self,
        device: DeviceId,
        address: std::net::IpAddr,
        username: &str,
        key_path: &Path,
    ) -> Result<(), SshError> {
        let handle = self
            .connect_with_identity(device, address, username, key_path)
            .await?;
        let (code, output) = self
            .exec_script(handle, "printf 'MESHVIA_KEY_OK\\n'")
            .await?;
        if code == 0 && output == "MESHVIA_KEY_OK" {
            Ok(())
        } else {
            Err(SshError::new(
                SshErrorKind::AuthFailed,
                "the MeshVia key authenticated but the remote shell check failed",
            ))
        }
    }

    /// Remove the managed key from the remote account. The caller still
    /// deletes local material even when this fails, and reports the warning.
    pub async fn remove_managed_key(
        &self,
        device: DeviceId,
        address: std::net::IpAddr,
        username: &str,
        key_path: &Path,
    ) -> Result<(), SshError> {
        let handle = self
            .connect_with_identity(device, address, username, key_path)
            .await?;
        let (code, output) = self.exec_script(handle, &remove_key_script(device)).await?;
        if code == 0 {
            Ok(())
        } else {
            Err(SshError::new(
                SshErrorKind::PermissionDenied,
                format!("the remote authorized_keys cleanup failed: {output}"),
            ))
        }
    }

    pub async fn open_terminal(
        &self,
        device: DeviceId,
        address: std::net::IpAddr,
        username: &str,
        key_path: &Path,
        cols: u32,
        rows: u32,
    ) -> Result<TerminalSession, SshError> {
        self.open_terminal_with_id(device, address, username, key_path, cols, rows, None)
            .await
    }

    /// Open a terminal with a caller-supplied session id. The desktop window
    /// creates the id first, attaches its event listener and only then opens
    /// the PTY, so the shell's first prompt cannot be emitted before anyone is
    /// listening.
    #[allow(clippy::too_many_arguments)]
    pub async fn open_terminal_with_id(
        &self,
        device: DeviceId,
        address: std::net::IpAddr,
        username: &str,
        key_path: &Path,
        cols: u32,
        rows: u32,
        requested_session_id: Option<String>,
    ) -> Result<TerminalSession, SshError> {
        if !valid_username(username) {
            return Err(SshError::new(
                SshErrorKind::PermissionDenied,
                "invalid SSH username",
            ));
        }
        if cols == 0 || rows == 0 || cols > 1000 || rows > 1000 {
            return Err(SshError::new(
                SshErrorKind::Protocol,
                "invalid terminal size",
            ));
        }
        let id = match requested_session_id {
            Some(id) => {
                if !valid_session_id(&id) {
                    return Err(SshError::new(
                        SshErrorKind::Protocol,
                        "invalid terminal session id",
                    ));
                }
                if self
                    .sessions
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .contains_key(&id)
                {
                    return Err(SshError::new(
                        SshErrorKind::Conflict,
                        "the terminal session id is already in use",
                    ));
                }
                id
            }
            None => session_id(),
        };
        self.diag.note(
            "open_size",
            &id,
            usize::try_from(cols)
                .unwrap_or(usize::MAX)
                .saturating_mul(usize::try_from(rows).unwrap_or(usize::MAX)),
            &format!("{cols}x{rows}"),
        );
        let (events_tx, events) = mpsc::unbounded_channel();
        let flow = Arc::new(TerminalFlow::new());
        let target = TerminalTarget {
            device,
            address,
            username: username.to_owned(),
            key_path: key_path.to_path_buf(),
        };
        let screen_name = persistent_screen_name(&id);
        // A TCP connection can accept and then stall during the SSH handshake.
        // Without a bound the terminal window would sit on "connecting"
        // forever with no way to tell it apart from a slow link.
        let connection = match self
            .connect_terminal(&target, cols, rows, Some(&screen_name), false)
            .await?
        {
            TerminalAttempt::Connected(connection) => connection,
            TerminalAttempt::SessionGone => {
                return Err(SshError::new(
                    SshErrorKind::Protocol,
                    "the remote session ended during setup",
                ))
            }
        };
        let persistent = connection.persistent;
        let (commands_tx, commands_rx) = mpsc::unbounded_channel();
        self.sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .insert(
                id.clone(),
                TerminalHandle {
                    commands: commands_tx,
                    flow: flow.clone(),
                    target: target.clone(),
                    screen_name: persistent.then(|| screen_name.clone()),
                },
            );
        let _ = events_tx.send(TerminalEvent::Ready { persistent });
        self.diag
            .note("ready", &id, 0, if persistent { "screen" } else { "plain" });
        let sessions = self.sessions.clone();
        let task_id = id.clone();
        let task_flow = flow.clone();
        let diag = self.diag.clone();
        let manager = self.clone();
        tokio::spawn(async move {
            run_terminal_session(
                manager,
                target,
                persistent.then_some(screen_name),
                connection,
                commands_rx,
                events_tx,
                task_flow.clone(),
                TerminalTrace {
                    id: task_id.clone(),
                    diag,
                },
                cols,
                rows,
            )
            .await;
            task_flow.close();
            sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .remove(&task_id);
        });
        Ok(TerminalSession { id, events, flow })
    }

    pub fn write(&self, session: &str, data: Vec<u8>) -> Result<(), SshError> {
        self.diag.note("input_received", session, data.len(), "");
        self.command(session, TerminalCommand::Write(data))
    }

    pub fn resize(&self, session: &str, cols: u32, rows: u32) -> Result<(), SshError> {
        self.diag.note(
            "resize",
            session,
            usize::try_from(cols)
                .unwrap_or(usize::MAX)
                .saturating_mul(usize::try_from(rows).unwrap_or(usize::MAX)),
            &format!("{cols}x{rows}"),
        );
        self.command(session, TerminalCommand::Resize { cols, rows })
    }

    pub fn close(&self, session: &str) -> Result<(), SshError> {
        self.command(session, TerminalCommand::Close)
    }

    /// Acknowledge bytes that xterm has parsed. This releases the reader's
    /// output credit; see `TerminalFlow`.
    /// Record a frontend-reported failure (parser/render error). The message
    /// is control-character stripped and length bounded; it never carries
    /// terminal output.
    pub fn diag_note(&self, session: &str, message: &str) -> Result<(), SshError> {
        let sanitized: String = message
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(400)
            .collect();
        self.diag.note("frontend_error", session, 0, &sanitized);
        Ok(())
    }

    /// Record a content-free frontend observation (fitted size, focus,
    /// composition, keys that produced no terminal data). The event name is
    /// allowlisted and the detail is control-stripped so the diagnostic
    /// taxonomy cannot carry keystroke values, commands or terminal content.
    pub fn diag_event(
        &self,
        session: &str,
        event: &str,
        value: u64,
        detail: &str,
    ) -> Result<(), SshError> {
        const ALLOWED: &[&str] = &[
            "frontend_ready",
            "frontend_resize",
            "frontend_focus",
            "frontend_blur",
            "frontend_key_gap",
            "frontend_composition_start",
            "frontend_composition_end",
        ];
        if !ALLOWED.contains(&event) {
            return Err(SshError::new(
                SshErrorKind::Protocol,
                "invalid terminal diagnostic event",
            ));
        }
        let sanitized: String = detail
            .chars()
            .map(|c| if c.is_control() { ' ' } else { c })
            .take(200)
            .collect();
        self.diag.note(
            event,
            session,
            usize::try_from(value).unwrap_or(usize::MAX),
            &sanitized,
        );
        Ok(())
    }

    pub fn ack(&self, session: &str, bytes: usize, stage: &str) -> Result<(), SshError> {
        let sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let handle = sessions.get(session).ok_or_else(|| {
            SshError::new(SshErrorKind::Protocol, "the terminal session is not open")
        })?;
        match stage {
            "received" => self.diag.note("frontend_received", session, bytes, ""),
            "parsed" => {
                self.diag.note("frontend_parsed", session, bytes, "");
                handle.flow.ack(bytes);
            }
            _ => {
                return Err(SshError::new(
                    SshErrorKind::Protocol,
                    "invalid terminal acknowledgement stage",
                ))
            }
        }
        Ok(())
    }

    fn command(&self, session: &str, command: TerminalCommand) -> Result<(), SshError> {
        let sessions = self
            .sessions
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let handle = sessions.get(session).ok_or_else(|| {
            SshError::new(SshErrorKind::Protocol, "the terminal session is not open")
        })?;
        handle
            .commands
            .send(command)
            .map_err(|_| SshError::new(SshErrorKind::Protocol, "the terminal session has ended"))
    }

    pub(crate) async fn open_connection(
        &self,
        device: DeviceId,
        address: std::net::IpAddr,
        username: &str,
        password: Option<String>,
    ) -> Result<Handle<ClientHandler>, SshError> {
        if !valid_username(username) {
            return Err(SshError::new(
                SshErrorKind::PermissionDenied,
                "invalid SSH username",
            ));
        }
        let password = password.map(Zeroizing::new);
        self.connect_for_sftp(device, address, username, password.as_ref())
            .await
    }
}

pub fn install_key_script(device: DeviceId, public_line: &str) -> String {
    let marker = key_marker(device);
    let line = public_line.trim();
    format!(
        "set -eu\n\
         umask 077\n\
         mkdir -p \"$HOME/.ssh\"\n\
         chmod 700 \"$HOME/.ssh\"\n\
         file=\"$HOME/.ssh/authorized_keys\"\n\
         tmp=\"$HOME/.ssh/.authorized_keys.meshvia.$$\"\n\
         if [ -f \"$file\" ]; then\n\
         \x20 awk '!/ {marker}$/ && !/^# meshvia-managed:/' \"$file\" > \"$tmp\"\n\
         else\n\
         \x20 : > \"$tmp\"\n\
         fi\n\
         printf '%s\\n' '{line}' >> \"$tmp\"\n\
         chmod 600 \"$tmp\"\n\
         mv \"$tmp\" \"$file\"\n\
         printf 'MESHVIA_AUTHORIZED_KEY_OK\\n'\n"
    )
}

pub fn remove_key_script(device: DeviceId) -> String {
    let marker = key_marker(device);
    format!(
        "set -eu\n\
         file=\"$HOME/.ssh/authorized_keys\"\n\
         [ -f \"$file\" ] || exit 0\n\
         tmp=\"$HOME/.ssh/.authorized_keys.meshvia.$$\"\n\
         awk '!/ {marker}$/ && !/^# meshvia-managed:/' \"$file\" > \"$tmp\"\n\
         chmod 600 \"$tmp\"\n\
         mv \"$tmp\" \"$file\"\n\
         printf 'MESHVIA_AUTHORIZED_KEY_REMOVED\\n'\n"
    )
}

/// The window stops acknowledging output above this many unparsed bytes.
/// The reader then pauses, which propagates backpressure to the SSH channel
/// instead of buffering without bound at the cost of a frozen terminal.
const OUTPUT_HIGH_WATER_MARK: u64 = 4 * 1024 * 1024;
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(30);
const RESIZE_TIMEOUT: Duration = Duration::from_secs(10);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// Reconnection is bounded: 1 s, 2 s, 4 s, 8 s, 16 s, 30 s, 30 s, 30 s
/// (with bounded jitter). After the last attempt the terminal reports an
/// explicit disconnected state instead of retrying forever.
const RECONNECT_MIN: Duration = Duration::from_secs(1);
const RECONNECT_MAX: Duration = Duration::from_secs(30);
const RECONNECT_ATTEMPTS: u32 = 8;

struct TerminalConnection {
    handle: Handle<ClientHandler>,
    read: ChannelReadHalf,
    write: ChannelWriteHalf<russh::client::Msg>,
    persistent: bool,
}

enum TerminalAttempt {
    Connected(TerminalConnection),
    /// The remote screen session that owned the PTY no longer exists, so this
    /// was a real remote exit rather than a transport loss.
    SessionGone,
}

enum TerminalEnd {
    Lost { reason: String },
    Exited { code: u32 },
    UserClosed,
}

/// The screen name is derived from the validated terminal session id, so the
/// same local tab attaches the same remote PTY after every reconnect (and
/// after a manual reconnect from the same tab).
fn persistent_screen_name(id: &str) -> String {
    format!("meshvia-{id}")
}

fn screen_command(name: &str) -> String {
    // `-D -R` detaches a stale client and attaches (or creates) the named
    // session. The MeshVia-owned config avoids reading or changing the
    // user's `.screenrc`.
    format!("exec /usr/bin/screen -c /dev/null -h 10000 -S '{name}' -D -R")
}

fn reconnect_base(attempt: u32) -> Duration {
    let shift = attempt.saturating_sub(1).min(5);
    RECONNECT_MIN
        .saturating_mul(1u32 << shift)
        .min(RECONNECT_MAX)
}

fn reconnect_delay(attempt: u32) -> Duration {
    let base = reconnect_base(attempt);
    // Jitter is scheduling hygiene, not a security boundary.
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.subsec_nanos())
        .unwrap_or(0);
    let jitter = (base.as_millis() as u64).saturating_mul(u64::from(nanos % 26)) / 100;
    base + Duration::from_millis(jitter)
}

/// A transport failure is retryable; an authorization or trust failure is
/// not. Retrying a rejected key or a changed host key would delay the honest
/// error the user needs to see.
fn terminal_error_retryable(error: &SshError) -> bool {
    matches!(
        error.kind,
        SshErrorKind::ConnectionFailed
            | SshErrorKind::Io
            | SshErrorKind::Protocol
            | SshErrorKind::RemoteServiceUnavailable
    )
}

impl SshManager {
    async fn exec_capture_on(
        &self,
        handle: &Handle<ClientHandler>,
        command: &str,
    ) -> Result<(u32, String), SshError> {
        let mut channel = handle.channel_open_session().await.map_err(|error| {
            SshError::new(
                SshErrorKind::Protocol,
                format!("opening SSH channel failed: {error}"),
            )
        })?;
        channel.exec(true, command).await.map_err(|error| {
            SshError::new(
                SshErrorKind::Protocol,
                format!("starting the remote command failed: {error}"),
            )
        })?;
        let mut output = Vec::new();
        let mut code = None;
        let collect = async {
            while let Some(message) = channel.wait().await {
                match message {
                    ChannelMsg::Data { data } => output.extend_from_slice(&data),
                    ChannelMsg::ExtendedData { data, .. } => output.extend_from_slice(&data),
                    ChannelMsg::ExitStatus { exit_status } => code = Some(exit_status),
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
        };
        tokio::time::timeout(SCRIPT_TIMEOUT, collect)
            .await
            .map_err(|_| SshError::new(SshErrorKind::Protocol, "the remote command timed out"))?;
        Ok((
            code.unwrap_or(1),
            String::from_utf8_lossy(&output).trim().to_owned(),
        ))
    }

    /// Detects the built-in macOS `screen` binary. Persistence is optional:
    /// when the remote user cannot run screen the terminal still works, but
    /// the UI is told that a reconnect would create a new shell.
    async fn screen_available(&self, handle: &Handle<ClientHandler>) -> bool {
        matches!(
            self.exec_capture_on(handle, "[ -x /usr/bin/screen ]").await,
            Ok((0, _))
        )
    }

    async fn screen_session_exists(&self, handle: &Handle<ClientHandler>, name: &str) -> bool {
        matches!(
            self.exec_capture_on(
                handle,
                &format!("/usr/bin/screen -ls 2>/dev/null | grep -F '.{name}' >/dev/null 2>&1")
            )
            .await,
            Ok((0, _))
        )
    }

    /// Connect, authenticate, and start either a screen-owned PTY or a plain
    /// shell. `expect_existing` is used on reconnect: if the screen session
    /// that owned the PTY is gone, this returns `SessionGone` instead of
    /// silently starting a fresh shell and calling it a restore.
    async fn connect_terminal(
        &self,
        target: &TerminalTarget,
        cols: u32,
        rows: u32,
        screen_name: Option<&str>,
        expect_existing: bool,
    ) -> Result<TerminalAttempt, SshError> {
        let handle = tokio::time::timeout(
            CONNECT_TIMEOUT,
            self.connect_with_identity(
                target.device,
                target.address,
                &target.username,
                &target.key_path,
            ),
        )
        .await
        .map_err(|_| {
            SshError::new(
                SshErrorKind::ConnectionFailed,
                "SSH connection timed out after 20s",
            )
        })??;
        let mut persistent = false;
        if let Some(name) = screen_name {
            if self.screen_available(&handle).await {
                if expect_existing && !self.screen_session_exists(&handle, name).await {
                    let _ = handle
                        .disconnect(russh::Disconnect::ByApplication, "session ended", "")
                        .await;
                    return Ok(TerminalAttempt::SessionGone);
                }
                persistent = true;
            }
        }
        let channel = handle.channel_open_session().await.map_err(|error| {
            SshError::new(
                SshErrorKind::Protocol,
                format!("opening SSH channel failed: {error}"),
            )
        })?;
        channel
            .request_pty(true, "xterm-256color", cols, rows, 0, 0, &[])
            .await
            .map_err(|error| {
                SshError::new(
                    SshErrorKind::Protocol,
                    format!("requesting PTY failed: {error}"),
                )
            })?;
        if persistent {
            channel
                .exec(true, screen_command(screen_name.expect("checked above")))
                .await
                .map_err(|error| {
                    SshError::new(
                        SshErrorKind::Protocol,
                        format!("starting the persistent session failed: {error}"),
                    )
                })?;
        } else {
            channel.request_shell(true).await.map_err(|error| {
                SshError::new(
                    SshErrorKind::Protocol,
                    format!("requesting shell failed: {error}"),
                )
            })?;
        }
        // russh buffers incoming channel messages in a bounded queue for
        // `Channel::wait()`. The callback-only design never consumed it, so
        // the SSH session loop blocked after ~100 output packets, freezing
        // input while the UI still claimed to be connected. Splitting the
        // channel and draining the read half is the fix; it is preserved
        // across every reconnect.
        let (read, write) = channel.split();
        Ok(TerminalAttempt::Connected(TerminalConnection {
            handle,
            read,
            write,
            persistent,
        }))
    }

    /// Explicitly end the remote screen session owned by a terminal. Closing
    /// the window detaches and keeps the session; this is the destructive
    /// action the UI asks the user to confirm.
    pub async fn end_remote_session(&self, session: &str) -> Result<(), SshError> {
        let (target, screen_name) = {
            let sessions = self
                .sessions
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            let handle = sessions.get(session).ok_or_else(|| {
                SshError::new(SshErrorKind::Protocol, "the terminal session is not open")
            })?;
            (handle.target.clone(), handle.screen_name.clone())
        };
        let Some(screen_name) = screen_name else {
            return Err(SshError::new(
                SshErrorKind::Protocol,
                "this terminal does not own a persistent remote session",
            ));
        };
        let Some(id) = screen_name.strip_prefix("meshvia-") else {
            return Err(SshError::new(
                SshErrorKind::Protocol,
                "invalid persistent session name",
            ));
        };
        self.end_remote_session_by_id(
            target.device,
            target.address,
            &target.username,
            &target.key_path,
            id,
        )
        .await
    }

    async fn connect_target(
        &self,
        target: &TerminalTarget,
    ) -> Result<Handle<ClientHandler>, SshError> {
        let result = tokio::time::timeout(
            CONNECT_TIMEOUT,
            self.connect_with_identity(
                target.device,
                target.address,
                &target.username,
                &target.key_path,
            ),
        )
        .await
        .map_err(|_| {
            SshError::new(
                SshErrorKind::ConnectionFailed,
                "SSH connection timed out after 20s",
            )
        })?;
        result
    }

    /// Lists the persistent screen sessions that MeshVia owns on this device.
    /// A session that is attached to another client is reported as such; the
    /// UI can still take it over explicitly.
    pub async fn list_remote_sessions(
        &self,
        device: DeviceId,
        address: std::net::IpAddr,
        username: &str,
        key_path: &Path,
    ) -> Result<Vec<RemoteTerminalSession>, SshError> {
        let target = TerminalTarget {
            device,
            address,
            username: username.to_owned(),
            key_path: key_path.to_path_buf(),
        };
        let handle = self.connect_target(&target).await?;
        let result = self
            .exec_capture_on(&handle, "/usr/bin/screen -ls 2>/dev/null")
            .await;
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            handle.disconnect(russh::Disconnect::ByApplication, "sessions listed", ""),
        )
        .await;
        let (_code, output) = result?;
        Ok(parse_screen_list(&output))
    }

    /// Ends a named MeshVia screen session even when no local terminal handle
    /// exists (for example a detached session listed in the main window).
    pub async fn end_remote_session_by_id(
        &self,
        device: DeviceId,
        address: std::net::IpAddr,
        username: &str,
        key_path: &Path,
        session_id: &str,
    ) -> Result<(), SshError> {
        if !valid_session_id(session_id) {
            return Err(SshError::new(
                SshErrorKind::Protocol,
                "invalid terminal session id",
            ));
        }
        let screen_name = persistent_screen_name(session_id);
        let target = TerminalTarget {
            device,
            address,
            username: username.to_owned(),
            key_path: key_path.to_path_buf(),
        };
        let handle = self.connect_target(&target).await?;
        let command = format!(
            "/usr/bin/screen -ls 2>/dev/null | grep -F '.{screen_name}' >/dev/null 2>&1 && /usr/bin/screen -S '{screen_name}' -X quit >/dev/null 2>&1 || true"
        );
        let _ = self.exec_capture_on(&handle, &command).await;
        let _ = tokio::time::timeout(
            Duration::from_secs(2),
            handle.disconnect(russh::Disconnect::ByApplication, "session ended", ""),
        )
        .await;
        Ok(())
    }
}

/// One terminal tab: owns the command stream and reconnects it independently
/// of every other tab and of the desktop mesh session.
#[allow(clippy::too_many_arguments)]
async fn run_terminal_session(
    manager: SshManager,
    target: TerminalTarget,
    screen_name: Option<String>,
    connection: TerminalConnection,
    mut commands: mpsc::UnboundedReceiver<TerminalCommand>,
    events: mpsc::UnboundedSender<TerminalEvent>,
    flow: Arc<TerminalFlow>,
    trace: TerminalTrace,
    mut cols: u32,
    mut rows: u32,
) {
    let mut connection = Some(connection);
    loop {
        let Some(current) = connection.take() else {
            break;
        };
        let persistent_expected = current.persistent && screen_name.is_some();
        let end = run_terminal_connection(
            current,
            &mut commands,
            &events,
            &flow,
            &trace,
            &mut cols,
            &mut rows,
        )
        .await;
        match end {
            TerminalEnd::UserClosed => {
                let _ = events.send(TerminalEvent::Closed {
                    reason: "terminal closed".to_owned(),
                });
                break;
            }
            TerminalEnd::Exited { code } => {
                let _ = events.send(TerminalEvent::Exit { code });
                break;
            }
            TerminalEnd::Lost { reason } => {
                let mut last_reason = reason;
                let mut restored = false;
                for attempt in 1..=RECONNECT_ATTEMPTS {
                    let delay = reconnect_delay(attempt);
                    let _ = events.send(TerminalEvent::Reconnecting {
                        attempt,
                        delay_ms: u64::try_from(delay.as_millis()).unwrap_or(u64::MAX),
                        reason: last_reason.clone(),
                    });
                    trace.note(
                        "reconnecting",
                        0,
                        &format!("attempt={attempt} delay_ms={}", delay.as_millis()),
                    );
                    if !wait_reconnect(delay, &mut commands, &events, &mut cols, &mut rows).await {
                        let _ = events.send(TerminalEvent::Closed {
                            reason: "terminal closed".to_owned(),
                        });
                        return;
                    }
                    let name = if persistent_expected {
                        screen_name.as_deref()
                    } else {
                        None
                    };
                    match manager
                        .connect_terminal(&target, cols, rows, name, persistent_expected)
                        .await
                    {
                        Ok(TerminalAttempt::Connected(next)) => {
                            let persistent = next.persistent;
                            connection = Some(next);
                            let _ = events.send(TerminalEvent::Restored {
                                attempt,
                                persistent,
                            });
                            trace.note(
                                "restored",
                                0,
                                &format!("attempt={attempt} persistent={persistent}"),
                            );
                            restored = true;
                            break;
                        }
                        Ok(TerminalAttempt::SessionGone) => {
                            let _ = events.send(TerminalEvent::Closed {
                                reason: "远端持久会话已结束".to_owned(),
                            });
                            trace.note("session_gone", 0, &format!("attempt={attempt}"));
                            return;
                        }
                        Err(error) => {
                            trace.note(
                                "reconnect_failed",
                                0,
                                &format!("attempt={attempt} kind={:?}", error.kind),
                            );
                            if !terminal_error_retryable(&error) {
                                let _ = events.send(TerminalEvent::Error {
                                    message: error.message,
                                });
                                return;
                            }
                            last_reason = error.message;
                            if attempt == RECONNECT_ATTEMPTS {
                                let _ = events.send(TerminalEvent::Closed {
                                    reason: format!("自动重连已停止：{last_reason}"),
                                });
                                return;
                            }
                        }
                    }
                }
                if !restored {
                    break;
                }
            }
        }
    }
    flow.close();
}

#[allow(clippy::too_many_arguments)]
async fn run_terminal_connection(
    connection: TerminalConnection,
    commands: &mut mpsc::UnboundedReceiver<TerminalCommand>,
    events: &mpsc::UnboundedSender<TerminalEvent>,
    flow: &Arc<TerminalFlow>,
    trace: &TerminalTrace,
    cols: &mut u32,
    rows: &mut u32,
) -> TerminalEnd {
    let TerminalConnection {
        handle,
        mut read,
        write,
        ..
    } = connection;
    let cancel = CancellationToken::new();
    let failure: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));
    let (conn_tx, conn_rx) = mpsc::unbounded_channel();
    let writer = tokio::spawn(run_terminal_writer(
        write,
        conn_rx,
        events.clone(),
        cancel.clone(),
        failure.clone(),
        TerminalTrace {
            id: trace.id.clone(),
            diag: trace.diag.clone(),
        },
    ));
    let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    heartbeat.tick().await;
    let mut exit_status: Option<u32> = None;
    let end = loop {
        tokio::select! {
            _ = cancel.cancelled() => {
                let reason = failure
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner())
                    .take()
                    .unwrap_or_else(|| "terminal writer stopped".to_owned());
                break TerminalEnd::Lost { reason };
            }
            _ = heartbeat.tick() => {
                if handle.is_closed() {
                    if let Some(code) = exit_status {
                        break TerminalEnd::Exited { code };
                    }
                    break TerminalEnd::Lost { reason: "SSH connection closed".to_owned() };
                }
                trace.note(
                    "heartbeat",
                    flow.pending() as usize,
                    "pending_output_bytes",
                );
                if events
                    .send(TerminalEvent::Heartbeat { at_ms: now_ms() })
                    .is_err()
                {
                    break TerminalEnd::UserClosed;
                }
            }
            _ = wait_for_output_credit(flow), if flow.pending() > OUTPUT_HIGH_WATER_MARK => {
                // The window is behind; wait for acknowledgements. Heartbeats
                // keep running above so a dead consumer is still observable.
            }
            message = read.wait() => {
                match message {
                    Some(ChannelMsg::Data { data }) => {
                        flow.produced(data.len());
                        if events
                            .send(TerminalEvent::Data {
                                stream: 0,
                                data: base64::engine::general_purpose::STANDARD.encode(&data),
                            })
                            .is_err()
                        {
                            break TerminalEnd::UserClosed;
                        }
                    }
                    Some(ChannelMsg::ExtendedData { data, ext }) => {
                        flow.produced(data.len());
                        if events
                            .send(TerminalEvent::Data {
                                stream: u8::try_from(ext).unwrap_or(1),
                                data: base64::engine::general_purpose::STANDARD.encode(&data),
                            })
                            .is_err()
                        {
                            break TerminalEnd::UserClosed;
                        }
                    }
                    Some(ChannelMsg::ExitStatus { exit_status: code }) => {
                        exit_status = Some(code);
                        trace.note("exit_status", 0, &format!("{code}"));
                    }
                    Some(ChannelMsg::Close) | None => {
                        if let Some(code) = exit_status {
                            break TerminalEnd::Exited { code };
                        }
                        trace.note("closed", 0, "remote_channel_closed");
                        break TerminalEnd::Lost {
                            reason: "remote channel closed".to_owned(),
                        };
                    }
                    _ => {}
                }
            }
            command = commands.recv() => {
                match command {
                    Some(TerminalCommand::Write(data)) => {
                        if conn_tx.send(TerminalCommand::Write(data)).is_err() {
                            break TerminalEnd::Lost {
                                reason: "terminal writer stopped".to_owned(),
                            };
                        }
                    }
                    Some(TerminalCommand::Resize { cols: new_cols, rows: new_rows }) => {
                        *cols = new_cols;
                        *rows = new_rows;
                        let _ = conn_tx.send(TerminalCommand::Resize {
                            cols: new_cols,
                            rows: new_rows,
                        });
                    }
                    Some(TerminalCommand::Close) | None => break TerminalEnd::UserClosed,
                }
            }
        }
    };
    cancel.cancel();
    writer.abort();
    let _ = tokio::time::timeout(
        Duration::from_secs(2),
        handle.disconnect(russh::Disconnect::ByApplication, "terminal closed", ""),
    )
    .await;
    let detail = match &end {
        TerminalEnd::Lost { reason } => format!("lost:{reason}"),
        TerminalEnd::Exited { code } => format!("exited:{code}"),
        TerminalEnd::UserClosed => "user_closed".to_owned(),
    };
    trace.note("connection_end", 0, &detail);
    end
}

/// Waits for the next attempt while keeping the liveness signal and the user
/// command stream live. Input is dropped and reported; it is never buffered
/// for replay after the transport returns.
async fn wait_reconnect(
    delay: Duration,
    commands: &mut mpsc::UnboundedReceiver<TerminalCommand>,
    events: &mpsc::UnboundedSender<TerminalEvent>,
    cols: &mut u32,
    rows: &mut u32,
) -> bool {
    let deadline = tokio::time::Instant::now() + delay;
    let mut heartbeat = tokio::time::interval(HEARTBEAT_INTERVAL);
    heartbeat.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    heartbeat.tick().await;
    loop {
        tokio::select! {
            _ = tokio::time::sleep_until(deadline) => return true,
            _ = heartbeat.tick() => {
                if events
                    .send(TerminalEvent::Heartbeat { at_ms: now_ms() })
                    .is_err()
                {
                    return false;
                }
            }
            command = commands.recv() => {
                match command {
                    Some(TerminalCommand::Write(data)) => {
                        let _ = events.send(TerminalEvent::InputDropped {
                            bytes: data.len() as u64,
                        });
                    }
                    Some(TerminalCommand::Resize { cols: new_cols, rows: new_rows }) => {
                        *cols = new_cols;
                        *rows = new_rows;
                    }
                    Some(TerminalCommand::Close) | None => return false,
                }
            }
        }
    }
}

async fn run_terminal_writer(
    write: ChannelWriteHalf<russh::client::Msg>,
    mut commands: mpsc::UnboundedReceiver<TerminalCommand>,
    events: mpsc::UnboundedSender<TerminalEvent>,
    cancel: CancellationToken,
    failure: Arc<Mutex<Option<String>>>,
    trace: TerminalTrace,
) {
    loop {
        tokio::select! {
            _ = cancel.cancelled() => break,
            command = commands.recv() => {
                match command {
                    Some(TerminalCommand::Write(data)) => {
                        let bytes = data.len() as u64;
                        let started = std::time::Instant::now();
                        match tokio::time::timeout(WRITE_TIMEOUT, write.data_bytes(data)).await {
                            Ok(Ok(())) => {
                                trace.note(
                                    "input_sent",
                                    usize::try_from(bytes).unwrap_or(usize::MAX),
                                    &format!("{}us", started.elapsed().as_micros()),
                                );
                            }
                            Ok(Err(error)) => {
                                let _ = events.send(TerminalEvent::InputUncertain { bytes });
                                *failure
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                    Some(format!("sending terminal input failed: {error}"));
                                cancel.cancel();
                                break;
                            }
                            Err(_) => {
                                let _ = events.send(TerminalEvent::InputUncertain { bytes });
                                *failure
                                    .lock()
                                    .unwrap_or_else(|poisoned| poisoned.into_inner()) =
                                    Some("terminal input stalled for 30s".to_owned());
                                cancel.cancel();
                                break;
                            }
                        }
                    }
                    Some(TerminalCommand::Resize { cols, rows }) => {
                        let _ = tokio::time::timeout(
                            RESIZE_TIMEOUT,
                            write.window_change(cols, rows, 0, 0),
                        )
                        .await;
                    }
                    Some(TerminalCommand::Close) | None => {
                        cancel.cancel();
                        break;
                    }
                }
            }
        }
    }
    let _ = tokio::time::timeout(Duration::from_secs(5), write.eof()).await;
    let _ = tokio::time::timeout(Duration::from_secs(5), write.close()).await;
}

async fn wait_for_output_credit(flow: &TerminalFlow) {
    loop {
        let notified = flow.notify.notified();
        if flow.closed.load(Ordering::Relaxed) || flow.pending() <= OUTPUT_HIGH_WATER_MARK {
            return;
        }
        notified.await;
    }
}

fn session_id() -> String {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    format!(
        "{:x}{:x}{:x}",
        std::process::id(),
        nanos,
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use meshvia_connect::identity::DeviceIdentity;

    fn test_manager(tag: &str) -> (SshManager, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "meshvia-ssh-test-{tag}-{}-{}",
            std::process::id(),
            now_ms()
        ));
        let manager = SshManager::new(&dir).expect("manager");
        (manager, dir)
    }

    fn key(openssh: &str) -> PublicKey {
        PublicKey::from_openssh(openssh).expect("test key")
    }

    fn ed25519_key() -> PublicKey {
        key("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIMWY1yNI/xUGJSilAy70aVrVoycaJz4wx6KYaWRQrMTG meshvia-test")
    }

    fn pending(manager: &SshManager, device: DeviceId, key: PublicKey, changed: bool) -> String {
        let handler = ClientHandler {
            device_id_label: host_label(device),
            device_id_hex: device.to_hex(),
            known_hosts: manager.known_hosts.clone(),
            port: manager.port,
            pending: manager.pending.clone(),
            outcome: Arc::new(Mutex::new(None)),
        };
        let fingerprint = key.fingerprint(HashAlg::Sha256).to_string();
        handler.remember(
            HostKeyPrompt {
                device_id: handler.device_id_hex.clone(),
                fingerprint: fingerprint.clone(),
                algorithm: key.algorithm().to_string(),
                changed,
            },
            key,
        );
        fingerprint
    }

    #[test]
    fn pending_host_key_is_looked_up_by_the_known_hosts_label() {
        let (manager, dir) = test_manager("pending");
        let device = DeviceIdentity::generate().device_id();
        let key = ed25519_key();
        let fingerprint = pending(&manager, device, key, false);
        manager
            .trust_host_key(device, &fingerprint, false)
            .expect("the key recorded by check_server_key must be trustable");
        let recorded =
            known_host_keys_path(&host_label(device), SSH_PORT, &manager.known_hosts).unwrap();
        assert_eq!(recorded.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn changed_host_key_requires_explicit_confirmation_and_replaces_only_that_algorithm() {
        let (manager, dir) = test_manager("changed");
        let device = DeviceIdentity::generate().device_id();
        let old = ed25519_key();
        let old_fingerprint = pending(&manager, device, old, false);
        manager
            .trust_host_key(device, &old_fingerprint, false)
            .unwrap();

        let new = key("ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAINnxMFYL7gJM6DSb+hoj1LtIMqgbMDMtbXT0leozP7sv meshvia-new");
        let new_fingerprint = pending(&manager, device, new, true);
        let error = manager
            .trust_host_key(device, &new_fingerprint, false)
            .expect_err("a changed key must not be accepted silently");
        assert_eq!(error.kind, SshErrorKind::HostKeyChanged);

        manager
            .trust_host_key(device, &new_fingerprint, true)
            .expect("explicit confirmation replaces the key");
        let recorded =
            known_host_keys_path(&host_label(device), SSH_PORT, &manager.known_hosts).unwrap();
        assert_eq!(recorded.len(), 1);
        assert_eq!(
            recorded[0].1.fingerprint(HashAlg::Sha256).to_string(),
            new_fingerprint
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn forget_host_key_removes_only_the_device_label() {
        let (manager, dir) = test_manager("forget");
        let device = DeviceIdentity::generate().device_id();
        let other = DeviceIdentity::generate().device_id();
        let fingerprint = pending(&manager, device, ed25519_key(), false);
        manager.trust_host_key(device, &fingerprint, false).unwrap();
        let other_fingerprint = pending(&manager, other, ed25519_key(), false);
        manager
            .trust_host_key(other, &other_fingerprint, false)
            .unwrap();
        manager.forget_host_key(device).unwrap();
        assert!(!manager.host_key_trusted(device));
        assert!(manager.host_key_trusted(other));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn install_script_preserves_other_keys_and_uses_the_device_marker() {
        let device = DeviceIdentity::generate().device_id();
        let marker = key_marker(device);
        let script = install_key_script(device, "ssh-ed25519 AAAATEST meshvia");
        assert!(script.contains(&format!("!/ {marker}$/")));
        assert!(script.contains("printf '%s\\n' 'ssh-ed25519 AAAATEST meshvia'"));
        assert!(script.contains("chmod 600 \"$tmp\""));
        assert!(!script.contains("> \"$file\""));
        let remove = remove_key_script(device);
        assert!(remove.contains(&format!("!/ {marker}$/")));
        assert!(remove.contains("mv \"$tmp\" \"$file\""));
    }

    #[test]
    fn managed_key_path_is_device_scoped_and_owner_only() {
        let (manager, dir) = test_manager("managed");
        let device = DeviceIdentity::generate().device_id();
        let path = manager.managed_key_path(device);
        assert!(path.starts_with(dir.join("ssh")));
        assert!(path
            .file_name()
            .unwrap()
            .to_string_lossy()
            .contains(&device.to_hex()[..16]));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn managed_key_is_created_reused_and_openssh_compatible() {
        let (manager, dir) = test_manager("keygen");
        let device = DeviceIdentity::generate().device_id();
        let key = manager.ensure_managed_key(device).expect("key generation");
        assert!(key.path.is_file());
        assert!(key.public_line.starts_with("ssh-ed25519 "));
        assert!(key.public_line.ends_with(&key_marker(device)));
        assert_eq!(
            key.public_line.split_whitespace().count(),
            3,
            "the public line must not accumulate duplicate comments"
        );
        let reused = manager.ensure_managed_key(device).expect("key reuse");
        assert_eq!(key.path, reused.path);
        assert_eq!(key.public_line, reused.public_line);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&key.path).unwrap().permissions().mode() & 0o777;
            assert_eq!(mode, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn window_session_ids_are_bounded_and_opaque() {
        assert!(valid_session_id("tab-1_AbC"));
        assert!(valid_session_id(&format!("t{}", "a".repeat(63))));
        assert!(!valid_session_id(""));
        assert!(!valid_session_id(&"a".repeat(65)));
        assert!(!valid_session_id("../escape"));
        assert!(!valid_session_id("tab 1"));
        assert!(!valid_session_id("tab/1"));
    }

    #[test]
    fn reconnect_backoff_is_bounded_and_jitter_stays_inside_one_step() {
        let mut previous = Duration::ZERO;
        for attempt in 1..=RECONNECT_ATTEMPTS {
            let base = reconnect_base(attempt);
            assert!(base >= RECONNECT_MIN, "attempt {attempt}");
            assert!(base <= RECONNECT_MAX, "attempt {attempt}");
            if attempt >= 2 {
                assert!(base >= previous, "attempt {attempt} must not shrink");
            }
            previous = base;
            for _ in 0..20 {
                let delay = reconnect_delay(attempt);
                assert!(delay >= base, "jitter must not be negative");
                assert!(
                    delay <= base + base.mul_f32(0.25) + Duration::from_millis(1),
                    "jitter must stay bounded for attempt {attempt}"
                );
            }
        }
        assert_eq!(reconnect_base(6), RECONNECT_MAX);
        assert_eq!(reconnect_base(8), RECONNECT_MAX);
    }

    #[test]
    fn persistent_screen_name_is_stable_and_shell_safe() {
        let id = "t9f8e7d6c5b4a3210";
        assert!(valid_session_id(id));
        let name = persistent_screen_name(id);
        assert_eq!(name, format!("meshvia-{id}"));
        assert!(name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_'));
        let command = screen_command(&name);
        assert!(command.contains("/usr/bin/screen"));
        assert!(command.contains("-S 'meshvia-t9f8e7d6c5b4a3210'"));
        assert!(command.contains("-D -R"));
        assert!(!command.contains(".screenrc"));
    }

    #[test]
    fn screen_list_parses_only_meshvia_owned_sessions() {
        let output = "There is a screen on:\n\t72188.meshvia-abc123\t(Attached)\n\t99.meshvia-def_456 (Detached)\n\t42.user-shell\t(Detached)\n1 Socket in /tmp/.screen.";
        let sessions = parse_screen_list(output);
        assert_eq!(sessions.len(), 2, "{sessions:?}");
        assert_eq!(sessions[0].id, "abc123");
        assert!(sessions[0].attached);
        assert_eq!(sessions[1].id, "def_456");
        assert!(!sessions[1].attached);
        assert_eq!(sessions[0].name, "meshvia-abc123");
        assert!(parse_screen_list("No Sockets found in /tmp/.screen.").is_empty());
        assert!(parse_screen_list("12345.meshvia-../escape (Detached)").is_empty());
    }

    #[test]
    fn trust_and_auth_failures_are_not_retried() {
        for kind in [
            SshErrorKind::AuthFailed,
            SshErrorKind::AuthRequired,
            SshErrorKind::HostKeyChanged,
            SshErrorKind::UnknownHostKey,
            SshErrorKind::SetupRequired,
            SshErrorKind::PermissionDenied,
            SshErrorKind::Conflict,
            SshErrorKind::Cancelled,
        ] {
            assert!(
                !terminal_error_retryable(&SshError::new(kind, "x")),
                "{kind:?} must stop automatic reconnection"
            );
        }
        for kind in [
            SshErrorKind::ConnectionFailed,
            SshErrorKind::Io,
            SshErrorKind::Protocol,
            SshErrorKind::RemoteServiceUnavailable,
        ] {
            assert!(
                terminal_error_retryable(&SshError::new(kind, "x")),
                "{kind:?} is a transport failure"
            );
        }
    }
}
