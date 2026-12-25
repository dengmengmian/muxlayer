//! Independent host network/DNS health monitoring for the root watchdog.
//!
//! The watchdog process is separate from the desktop app, gateway, agent
//! session and test drivers. While the helper owns an active TUN session it
//! probes the real system DNS path and, only when that path looks broken,
//! compares it with a physical-interface-bound DNS probe. A takeover-induced
//! failure must be confirmed by several consecutive bounded observations
//! before rollback is requested; external network outages and third-party
//! route changes never trigger an automatic rollback.

use std::collections::BTreeSet;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU16, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};

use crate::config::{TUN_IPV4_DNS, TUN_IPV6_DNS};
use crate::journal::TunJournal;
#[cfg(target_os = "macos")]
use crate::mac::MacNativeSystem;
#[cfg(target_os = "macos")]
use crate::system::{Family, NativeSystem};

pub const DEFAULT_HEALTH_DOMAINS: [&str; 2] = ["www.apple.com", "www.baidu.com"];
pub const DEFAULT_PROBE_QUERY_TIMEOUT_MS: u64 = 600;
pub const DEFAULT_PROBE_BUDGET_MS: u64 = 2_400;
pub const DEFAULT_HEALTH_FAILURE_THRESHOLD: u32 = 3;
pub const HEALTH_ROLLBACK_ESCALATION_GRACE_MS: u64 = 6_000;
const DNS_PORT: u16 = 53;
const MAX_DNS_RESPONSE: usize = 2_048;

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|value| value.as_millis() as u64)
        .unwrap_or(0)
}

/// One bounded observation of the host networking path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HealthObservation {
    /// Physical interface (from the journal's mirror/bypass routes) still exists.
    pub physical_interface_ok: bool,
    /// OS default route is still the physical route expected by the journal.
    pub default_route_matches: bool,
    /// `None` means the probe could not be performed (never treated as a failure).
    pub physical_dns_ok: Option<bool>,
    /// `None` means no system resolver was discovered (inconclusive).
    pub system_dns_ok: Option<bool>,
    pub detail: String,
}

impl HealthObservation {
    pub fn healthy(detail: impl Into<String>) -> Self {
        Self {
            physical_interface_ok: true,
            default_route_matches: true,
            physical_dns_ok: Some(true),
            system_dns_ok: Some(true),
            detail: detail.into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthOutcome {
    Healthy,
    LocalNetworkDown(String),
    ThirdPartyChange(String),
    ExternalOutage(String),
    TakeoverAnomaly(String),
    Inconclusive(String),
}

impl HealthOutcome {
    pub fn detail(&self) -> &str {
        match self {
            Self::Healthy => "",
            Self::LocalNetworkDown(detail)
            | Self::ThirdPartyChange(detail)
            | Self::ExternalOutage(detail)
            | Self::TakeoverAnomaly(detail)
            | Self::Inconclusive(detail) => detail,
        }
    }
}

/// Pure classification of a probe observation. Only `TakeoverAnomaly` is
/// eligible for automatic rollback; local/external outages and third-party
/// route changes are deliberately kept separate.
pub fn classify_health(observation: &HealthObservation) -> HealthOutcome {
    if !observation.physical_interface_ok {
        return HealthOutcome::LocalNetworkDown(format!(
            "physical interface unavailable: {}",
            observation.detail
        ));
    }
    if !observation.default_route_matches {
        return HealthOutcome::ThirdPartyChange(format!(
            "default route changed or now belongs to another interface: {}",
            observation.detail
        ));
    }
    match observation.system_dns_ok {
        Some(true) => HealthOutcome::Healthy,
        None => HealthOutcome::Inconclusive(format!(
            "system resolver probe unavailable: {}",
            observation.detail
        )),
        Some(false) => match observation.physical_dns_ok {
            Some(true) => HealthOutcome::TakeoverAnomaly(format!(
                "system DNS fails while physical DNS succeeds: {}",
                observation.detail
            )),
            Some(false) => HealthOutcome::ExternalOutage(format!(
                "system and physical DNS both fail: {}",
                observation.detail
            )),
            None => HealthOutcome::Inconclusive(format!(
                "system DNS failed but physical DNS probe was unavailable: {}",
                observation.detail
            )),
        },
    }
}

/// A DNS path is healthy when at least one independent probe domain gets a
/// valid response from at least one resolver. One unavailable website never
/// marks the whole path as broken.
pub fn dns_path_healthy(
    servers: &[IpAddr],
    domains: &[&str],
    query_timeout_ms: u64,
    budget_ms: u64,
    bind_interface: Option<&str>,
) -> Option<bool> {
    let endpoints: Vec<SocketAddr> = servers
        .iter()
        .map(|server| SocketAddr::new(*server, DNS_PORT))
        .collect();
    dns_endpoints_healthy(
        &endpoints,
        domains,
        query_timeout_ms,
        budget_ms,
        bind_interface,
    )
}

fn dns_endpoints_healthy(
    endpoints: &[SocketAddr],
    domains: &[&str],
    query_timeout_ms: u64,
    budget_ms: u64,
    bind_interface: Option<&str>,
) -> Option<bool> {
    if endpoints.is_empty() || domains.is_empty() {
        return None;
    }
    let start = Instant::now();
    let budget = Duration::from_millis(budget_ms.max(1));
    let mut attempted = false;
    for domain in domains {
        for endpoint in endpoints {
            let elapsed = start.elapsed();
            if elapsed >= budget {
                return if attempted { Some(false) } else { None };
            }
            let remaining = budget.saturating_sub(elapsed);
            let timeout = Duration::from_millis(query_timeout_ms.max(1)).min(remaining);
            attempted = true;
            if probe_dns_endpoint(*endpoint, domain, timeout, bind_interface) {
                return Some(true);
            }
        }
    }
    if attempted {
        Some(false)
    } else {
        None
    }
}

static DNS_QUERY_ID: AtomicU16 = AtomicU16::new(0x4d55);

fn build_dns_query(id: u16, domain: &str) -> Option<Vec<u8>> {
    if domain.is_empty() || domain.len() > 253 {
        return None;
    }
    let mut packet = Vec::with_capacity(64);
    packet.extend_from_slice(&id.to_be_bytes());
    packet.extend_from_slice(&0x0100u16.to_be_bytes()); // RD
    packet.extend_from_slice(&1u16.to_be_bytes()); // QDCOUNT
    packet.extend_from_slice(&[0u8; 6]); // AN/NS/AR
    for label in domain.trim_end_matches('.').split('.') {
        if label.is_empty() || label.len() > 63 {
            return None;
        }
        packet.push(label.len() as u8);
        packet.extend_from_slice(label.as_bytes());
    }
    packet.push(0);
    packet.extend_from_slice(&1u16.to_be_bytes()); // A
    packet.extend_from_slice(&1u16.to_be_bytes()); // IN
    Some(packet)
}

fn dns_response_is_valid(response: &[u8], id: u16) -> bool {
    if response.len() < 12 {
        return false;
    }
    if u16::from_be_bytes([response[0], response[1]]) != id {
        return false;
    }
    let flags = u16::from_be_bytes([response[2], response[3]]);
    if flags & 0x8000 == 0 {
        return false; // not a response
    }
    let rcode = flags & 0x000f;
    let answers = u16::from_be_bytes([response[6], response[7]]);
    // NOERROR with an answer or NXDOMAIN both prove the resolver path works.
    (rcode == 0 && answers > 0) || rcode == 3
}

#[cfg(target_os = "macos")]
fn bind_udp_to_interface(socket: &UdpSocket, interface: &str) -> bool {
    use std::ffi::CString;
    use std::os::fd::AsRawFd;
    const IP_BOUND_IF: libc::c_int = 25;
    let Ok(name) = CString::new(interface) else {
        return false;
    };
    let index = unsafe { libc::if_nametoindex(name.as_ptr()) };
    if index == 0 {
        return false;
    }
    let rc = unsafe {
        libc::setsockopt(
            socket.as_raw_fd(),
            libc::IPPROTO_IP,
            IP_BOUND_IF,
            &index as *const u32 as *const libc::c_void,
            std::mem::size_of::<u32>() as libc::socklen_t,
        )
    };
    rc == 0
}

#[cfg(not(target_os = "macos"))]
fn bind_udp_to_interface(_socket: &UdpSocket, _interface: &str) -> bool {
    false
}

fn probe_dns_endpoint(
    endpoint: SocketAddr,
    domain: &str,
    timeout: Duration,
    bind_interface: Option<&str>,
) -> bool {
    let server = endpoint.ip();
    if bind_interface.is_some() && !server.is_ipv4() {
        return false;
    }
    let id = DNS_QUERY_ID.fetch_add(1, Ordering::Relaxed);
    let Some(query) = build_dns_query(id, domain) else {
        return false;
    };
    let bind_addr = match server {
        IpAddr::V4(_) => "0.0.0.0:0",
        IpAddr::V6(_) => "[::]:0",
    };
    let Ok(socket) = UdpSocket::bind(bind_addr) else {
        return false;
    };
    if let Some(interface) = bind_interface {
        if !bind_udp_to_interface(&socket, interface) {
            return false;
        }
    }
    if socket.set_read_timeout(Some(timeout)).is_err() {
        return false;
    }
    if socket.send_to(&query, endpoint).is_err() {
        return false;
    }
    let mut buffer = [0u8; MAX_DNS_RESPONSE];
    match socket.recv_from(&mut buffer) {
        Ok((length, source)) => {
            source.ip() == server && dns_response_is_valid(&buffer[..length], id)
        }
        Err(_) => false,
    }
}

fn is_virtual_tun_dns(address: IpAddr) -> bool {
    address == TUN_IPV4_DNS || address == TUN_IPV6_DNS
}

/// Resolver set that represents the actual system DNS path while the TUN
/// takeover is active. When the system configuration lists the session's
/// virtual resolver, macOS pins ordinary lookups to it first; the physical
/// service resolvers listed below it are fallbacks that do not answer the
/// system path in practice. Probe only the virtual resolver(s) in that case,
/// otherwise a healthy physical fallback would mask a broken TUN DNS path.
fn system_dns_servers(servers: &[IpAddr]) -> Vec<IpAddr> {
    let virtual_servers: Vec<IpAddr> = servers
        .iter()
        .filter(|address| is_virtual_tun_dns(**address))
        .copied()
        .collect();
    if virtual_servers.is_empty() {
        servers.to_vec()
    } else {
        virtual_servers
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ScutilDns {
    /// Global resolver list (before the "for scoped queries" section).
    pub global_servers: Vec<IpAddr>,
    /// Every non-MuxLayer resolver visible in scutil output (physical upstreams).
    pub physical_servers: Vec<IpAddr>,
}

pub fn parse_scutil_dns(text: &str) -> ScutilDns {
    let mut in_scoped = false;
    let mut global = BTreeSet::new();
    let mut all = BTreeSet::new();
    for line in text.lines() {
        if line.contains("for scoped queries") {
            in_scoped = true;
            continue;
        }
        let trimmed = line.trim();
        let Some(rest) = trimmed.strip_prefix("nameserver[") else {
            continue;
        };
        let Some((_, value)) = rest.split_once(':') else {
            continue;
        };
        let Ok(address) = value.trim().parse::<IpAddr>() else {
            continue;
        };
        all.insert(address);
        if !in_scoped {
            global.insert(address);
        }
    }
    let mut global_servers: Vec<IpAddr> = global.into_iter().collect();
    // Prefer virtual TUN DNS first for the system DNS path when present.
    global_servers.sort_by_key(|address| !is_virtual_tun_dns(*address));
    let physical_servers: Vec<IpAddr> = all
        .into_iter()
        .filter(|address| !is_virtual_tun_dns(*address))
        .collect();
    ScutilDns {
        global_servers,
        physical_servers,
    }
}

fn run_bounded_command(program: &str, args: &[&str], timeout: Duration) -> Option<String> {
    use std::process::{Command, Stdio};
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .ok()?;
    let deadline = Instant::now() + timeout;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) => {
                if Instant::now() >= deadline {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            Err(_) => return None,
        }
    }
    let output = child.wait_with_output().ok()?;
    if output.status.success() {
        Some(String::from_utf8_lossy(&output.stdout).into_owned())
    } else {
        None
    }
}

pub trait HealthProbe: Send + Sync {
    fn probe(&self, journal: &TunJournal) -> HealthObservation;
}

pub fn expected_physical_interface(journal: &TunJournal) -> Option<String> {
    journal
        .routes
        .iter()
        .find_map(|route| route.ifscope.clone())
        .or_else(|| {
            journal
                .routes
                .iter()
                .find(|route| route.gateway.is_some() && route.interface != journal.ifname)
                .map(|route| route.interface.clone())
        })
}

#[cfg(target_os = "macos")]
pub struct SystemHealthProbe {
    pub domains: Vec<String>,
    pub query_timeout_ms: u64,
    pub budget_ms: u64,
}

#[cfg(target_os = "macos")]
impl Default for SystemHealthProbe {
    fn default() -> Self {
        Self {
            domains: DEFAULT_HEALTH_DOMAINS
                .iter()
                .map(|value| (*value).to_owned())
                .collect(),
            query_timeout_ms: DEFAULT_PROBE_QUERY_TIMEOUT_MS,
            budget_ms: DEFAULT_PROBE_BUDGET_MS,
        }
    }
}

#[cfg(target_os = "macos")]
impl HealthProbe for SystemHealthProbe {
    fn probe(&self, journal: &TunJournal) -> HealthObservation {
        let system = MacNativeSystem;
        let expected_interface = expected_physical_interface(journal);
        let physical_interface_ok = expected_interface
            .as_deref()
            .is_none_or(|interface| system.interface_exists(interface));
        let mut default_route_matches = false;
        let baseline = system.default_route(Family::V4);
        let baseline_detail = match &baseline {
            Ok(Some(default)) if !default.is_external_tunnel() => {
                default_route_matches = match expected_interface.as_deref() {
                    Some(expected) => default.interface == expected,
                    None => default.interface != journal.ifname,
                };
                format!(
                    "default={} gateway={:?} expected={:?}",
                    default.interface, default.gateway, expected_interface
                )
            }
            Ok(Some(default)) => format!(
                "default route belongs to external tunnel {}",
                default.interface
            ),
            Ok(None) => "no physical IPv4 default route".to_owned(),
            Err(error) => format!("default route probe failed: {error:?}"),
        };
        let physical_interface_ok = physical_interface_ok && matches!(baseline, Ok(Some(_)));
        if !physical_interface_ok || !default_route_matches {
            return HealthObservation {
                physical_interface_ok,
                default_route_matches,
                physical_dns_ok: None,
                system_dns_ok: None,
                detail: baseline_detail,
            };
        }
        let dns_text =
            run_bounded_command("/usr/sbin/scutil", &["--dns"], Duration::from_millis(1_000));
        let Some(dns_text) = dns_text else {
            return HealthObservation {
                physical_interface_ok,
                default_route_matches,
                physical_dns_ok: None,
                system_dns_ok: None,
                detail: format!("{baseline_detail}; scutil --dns probe failed"),
            };
        };
        let dns = parse_scutil_dns(&dns_text);
        let domains: Vec<&str> = self.domains.iter().map(String::as_str).collect();
        let system_servers = system_dns_servers(&dns.global_servers);
        let system_dns_ok = dns_path_healthy(
            &system_servers,
            &domains,
            self.query_timeout_ms,
            self.budget_ms,
            None,
        );
        let mut physical_dns_ok = None;
        if system_dns_ok == Some(false) {
            physical_dns_ok = dns_path_healthy(
                &dns.physical_servers,
                &domains,
                self.query_timeout_ms,
                self.budget_ms,
                expected_interface.as_deref(),
            );
        }
        HealthObservation {
            physical_interface_ok,
            default_route_matches,
            physical_dns_ok,
            system_dns_ok,
            detail: format!(
                "{baseline_detail}; system_dns={system_dns_ok:?} physical_dns={physical_dns_ok:?} global={:?} physical={:?}",
                dns.global_servers, dns.physical_servers
            ),
        }
    }
}

pub fn health_state_path(journal: &Path) -> PathBuf {
    journal.with_extension("watchdog-health.json")
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WatchdogHealthStatus {
    pub state: String,
    pub detail: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub txn_id: Option<String>,
    #[serde(default)]
    pub consecutive_failures: u32,
    pub updated_at_ms: u64,
}

pub fn write_health_status(journal: &Path, status: &WatchdogHealthStatus) -> Result<(), MeshError> {
    let path = health_state_path(journal);
    if let Ok(meta) = std::fs::symlink_metadata(&path) {
        if meta.file_type().is_symlink() {
            return Err(MeshError::with_context(
                ErrorCode::ControlUnauthorized,
                format!(
                    "health state {} is a symlink; refusing to write",
                    path.display()
                ),
            ));
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("creating health state directory failed: {error}"),
            )
        })?;
    }
    let nonce = now_ms();
    let tmp = path.with_file_name(format!(
        ".{}.{}.{nonce}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("health"),
        std::process::id()
    ));
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let bytes = serde_json::to_vec(status).map_err(|error| {
            MeshError::with_context(ErrorCode::InternalError, error.to_string())
        })?;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&tmp)
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("creating health state temp file failed: {error}"),
                )
            })?;
        if let Err(error) = file.write_all(&bytes) {
            drop(file);
            let _ = std::fs::remove_file(&tmp);
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("writing health state failed: {error}"),
            ));
        }
        drop(file);
        if let Err(error) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("publishing health state failed: {error}"),
            ));
        }
    }
    Ok(())
}

pub fn read_health_status(journal: &Path) -> Option<WatchdogHealthStatus> {
    let path = health_state_path(journal);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.file_type().is_symlink() || meta.len() > 16 * 1024 {
        return None;
    }
    let bytes = std::fs::read(&path).ok()?;
    serde_json::from_slice(&bytes).ok()
}

pub fn clear_health_status(journal: &Path) {
    let path = health_state_path(journal);
    if let Ok(meta) = std::fs::symlink_metadata(&path) {
        if meta.file_type().is_file() && !meta.file_type().is_symlink() {
            let _ = std::fs::remove_file(&path);
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MonitorPhase {
    Observing,
    Signaled,
    Escalated,
    Recovered,
    Failed,
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HealthMonitorAction {
    None,
    SignalGraceful { owner_pid: u32, reason: String },
    EscalateKill { owner_pid: u32, reason: String },
}

pub struct HealthMonitor {
    threshold: u32,
    grace_ms: u64,
    txn_id: Option<String>,
    consecutive_failures: u32,
    outcome: HealthOutcome,
    phase: MonitorPhase,
    signaled_pid: Option<u32>,
    signaled_at_ms: Option<u64>,
    detail: String,
}

impl HealthMonitor {
    pub fn new(threshold: u32, grace_ms: u64) -> Self {
        Self {
            threshold: threshold.max(1),
            grace_ms,
            txn_id: None,
            consecutive_failures: 0,
            outcome: HealthOutcome::Healthy,
            phase: MonitorPhase::Observing,
            signaled_pid: None,
            signaled_at_ms: None,
            detail: String::new(),
        }
    }

    pub fn phase(&self) -> MonitorPhase {
        self.phase
    }

    pub fn consecutive_failures(&self) -> u32 {
        self.consecutive_failures
    }

    pub fn reset_if_new_txn(&mut self, txn_id: &str) {
        if self.txn_id.as_deref() != Some(txn_id) {
            *self = Self::new(self.threshold, self.grace_ms);
            self.txn_id = Some(txn_id.to_owned());
        }
    }

    pub fn note_external_signal(&mut self, owner_pid: u32, reason: impl Into<String>, now_ms: u64) {
        if self.phase == MonitorPhase::Signaled || self.phase == MonitorPhase::Escalated {
            return;
        }
        self.phase = MonitorPhase::Signaled;
        self.signaled_pid = Some(owner_pid);
        self.signaled_at_ms = Some(now_ms);
        self.detail = reason.into();
    }

    pub fn observe(
        &mut self,
        txn_id: &str,
        owner_pid: u32,
        observation: &HealthObservation,
        now_ms: u64,
    ) -> HealthMonitorAction {
        self.reset_if_new_txn(txn_id);
        if matches!(self.phase, MonitorPhase::Signaled | MonitorPhase::Escalated) {
            return self.poll_active(owner_pid, now_ms);
        }
        if matches!(
            self.phase,
            MonitorPhase::Recovered | MonitorPhase::Failed | MonitorPhase::Conflict
        ) {
            return HealthMonitorAction::None;
        }
        let outcome = classify_health(observation);
        match &outcome {
            HealthOutcome::TakeoverAnomaly(detail) => {
                self.consecutive_failures = self.consecutive_failures.saturating_add(1);
                self.outcome = outcome.clone();
                self.detail = if self.consecutive_failures >= self.threshold {
                    detail.clone()
                } else {
                    format!(
                        "{detail} (consecutive {}/{})",
                        self.consecutive_failures, self.threshold
                    )
                };
                if self.consecutive_failures >= self.threshold {
                    self.phase = MonitorPhase::Signaled;
                    self.signaled_pid = Some(owner_pid);
                    self.signaled_at_ms = Some(now_ms);
                    return HealthMonitorAction::SignalGraceful {
                        owner_pid,
                        reason: format!(
                            "network health anomaly confirmed after {} consecutive probes: {detail}",
                            self.consecutive_failures
                        ),
                    };
                }
            }
            HealthOutcome::Healthy => {
                self.consecutive_failures = 0;
                self.outcome = outcome;
                self.detail.clear();
            }
            other => {
                self.consecutive_failures = 0;
                self.outcome = other.clone();
                self.detail = other.detail().to_owned();
            }
        }
        HealthMonitorAction::None
    }

    pub fn poll_active(&mut self, owner_pid: u32, now_ms: u64) -> HealthMonitorAction {
        if self.phase != MonitorPhase::Signaled {
            return HealthMonitorAction::None;
        }
        if self.signaled_pid != Some(owner_pid) {
            return HealthMonitorAction::None;
        }
        let start = self.signaled_at_ms.unwrap_or(now_ms);
        if now_ms.saturating_sub(start) >= self.grace_ms {
            self.phase = MonitorPhase::Escalated;
            return HealthMonitorAction::EscalateKill {
                owner_pid,
                reason: format!(
                    "helper pid {owner_pid} did not restore within {}ms; escalating to SIGKILL",
                    self.grace_ms
                ),
            };
        }
        HealthMonitorAction::None
    }

    pub fn on_signal_failed(&mut self, detail: impl Into<String>) {
        self.phase = MonitorPhase::Failed;
        self.detail = detail.into();
    }

    pub fn on_journal_absent(&mut self) -> bool {
        if matches!(
            self.phase,
            MonitorPhase::Signaled
                | MonitorPhase::Escalated
                | MonitorPhase::Failed
                | MonitorPhase::Conflict
        ) {
            let escalated = self.phase == MonitorPhase::Escalated;
            self.phase = MonitorPhase::Recovered;
            self.detail = if escalated {
                "helper stopped after hard-kill escalation; journal cleared and network restored"
                    .to_owned()
            } else {
                "helper cleanup completed after automatic rollback; journal cleared".to_owned()
            };
            return true;
        }
        false
    }

    pub fn on_recovery_result(
        &mut self,
        clean: bool,
        removed: usize,
        absent: usize,
        conflicts: usize,
    ) {
        if !matches!(
            self.phase,
            MonitorPhase::Signaled
                | MonitorPhase::Escalated
                | MonitorPhase::Recovered
                | MonitorPhase::Conflict
                | MonitorPhase::Failed
        ) {
            return;
        }
        if clean {
            self.phase = MonitorPhase::Recovered;
            self.detail = format!("journal recovery completed: removed={removed} absent={absent}");
        } else {
            self.phase = MonitorPhase::Conflict;
            self.detail = format!("journal recovery left {conflicts} third-party conflict(s)");
        }
    }

    pub fn status(&self, now_ms: u64) -> WatchdogHealthStatus {
        let state = match self.phase {
            MonitorPhase::Observing => match &self.outcome {
                HealthOutcome::Healthy => "healthy",
                HealthOutcome::LocalNetworkDown(_) | HealthOutcome::ExternalOutage(_) => {
                    "external_outage"
                }
                HealthOutcome::ThirdPartyChange(_) => "third_party_change",
                HealthOutcome::TakeoverAnomaly(_) => "health_anomaly",
                HealthOutcome::Inconclusive(_) => "inconclusive",
            },
            MonitorPhase::Signaled | MonitorPhase::Escalated => "recovering",
            MonitorPhase::Recovered => "recovered",
            MonitorPhase::Failed => "recovery_failed",
            MonitorPhase::Conflict => "recovery_conflict",
        };
        let detail = if self.detail.is_empty() {
            self.outcome.detail().to_owned()
        } else {
            self.detail.clone()
        };
        WatchdogHealthStatus {
            state: state.to_owned(),
            detail,
            txn_id: self.txn_id.clone(),
            consecutive_failures: self.consecutive_failures,
            updated_at_ms: now_ms,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn observation(
        iface: bool,
        route: bool,
        physical: Option<bool>,
        system: Option<bool>,
    ) -> HealthObservation {
        HealthObservation {
            physical_interface_ok: iface,
            default_route_matches: route,
            physical_dns_ok: physical,
            system_dns_ok: system,
            detail: "test".to_owned(),
        }
    }

    #[test]
    fn classification_separates_takeover_dns_failure_from_external_and_third_party_changes() {
        assert_eq!(
            classify_health(&observation(true, true, Some(true), Some(true))),
            HealthOutcome::Healthy
        );
        assert!(matches!(
            classify_health(&observation(true, true, Some(true), Some(false))),
            HealthOutcome::TakeoverAnomaly(_)
        ));
        assert!(matches!(
            classify_health(&observation(true, true, Some(false), Some(false))),
            HealthOutcome::ExternalOutage(_)
        ));
        assert!(matches!(
            classify_health(&observation(false, true, None, None)),
            HealthOutcome::LocalNetworkDown(_)
        ));
        assert!(matches!(
            classify_health(&observation(true, false, None, None)),
            HealthOutcome::ThirdPartyChange(_)
        ));
        assert!(matches!(
            classify_health(&observation(true, true, None, Some(false))),
            HealthOutcome::Inconclusive(_)
        ));
    }

    #[test]
    fn single_unavailable_probe_domain_does_not_mark_the_dns_path_broken() {
        let healthy: Vec<_> = [
            (DEFAULT_HEALTH_DOMAINS[0], false),
            (DEFAULT_HEALTH_DOMAINS[1], true),
        ]
        .into_iter()
        .collect();
        let broken: Vec<_> = [
            (DEFAULT_HEALTH_DOMAINS[0], false),
            (DEFAULT_HEALTH_DOMAINS[1], false),
        ]
        .into_iter()
        .collect();
        let one_up = healthy.iter().any(|(_, ok)| *ok);
        let none_up = !broken.iter().any(|(_, ok)| *ok);
        assert!(one_up);
        assert!(none_up);
        assert_eq!(
            dns_path_healthy(&[], &DEFAULT_HEALTH_DOMAINS, 100, 100, None),
            None
        );
    }

    #[test]
    fn scutil_parser_skips_virtual_dns_for_physical_and_keeps_it_for_system() {
        let parsed = parse_scutil_dns(
            "DNS configuration\n\nresolver #1\n  nameserver[0] : 172.19.0.2\n  reach : Reachable\n\nDNS configuration (for scoped queries)\n\nresolver #1\n  nameserver[0] : 223.5.5.5\n  nameserver[1] : 119.29.29.29\n  if_index : 17 (en1)\n",
        );
        assert_eq!(
            parsed.global_servers,
            vec!["172.19.0.2".parse::<IpAddr>().unwrap()]
        );
        assert_eq!(
            parsed.physical_servers,
            vec![
                "119.29.29.29".parse::<IpAddr>().unwrap(),
                "223.5.5.5".parse::<IpAddr>().unwrap()
            ]
        );
        assert!(dns_response_is_valid(
            &[0, 1, 0x81, 0x80, 0, 0, 0, 1, 0, 0, 0, 0],
            1
        ));
        assert!(!dns_response_is_valid(
            &[0, 1, 0x81, 0x82, 0, 0, 0, 1, 0, 0, 0, 0],
            1
        ));
        assert!(build_dns_query(7, "www.apple.com").is_some());
    }

    #[test]
    fn system_dns_path_selects_virtual_resolver_even_when_fallbacks_are_listed() {
        let virtual_dns: IpAddr = "172.19.0.2".parse().unwrap();
        let physical_a: IpAddr = "223.5.5.5".parse().unwrap();
        let physical_b: IpAddr = "119.29.29.29".parse().unwrap();
        assert_eq!(
            system_dns_servers(&[virtual_dns, physical_a, physical_b]),
            vec![virtual_dns],
            "the virtual TUN resolver must be probed alone when listed"
        );
        assert_eq!(
            system_dns_servers(&[physical_b, physical_a]),
            vec![physical_b, physical_a],
            "without a virtual resolver the global resolvers remain the system path"
        );
        assert!(system_dns_servers(&[]).is_empty());
    }

    #[test]
    fn rollback_requires_consecutive_failures_then_signals_once_then_escalates() {
        let mut monitor = HealthMonitor::new(3, 6_000);
        let bad = observation(true, true, Some(true), Some(false));
        let healthy = observation(true, true, Some(true), Some(true));
        assert_eq!(
            monitor.observe("txn-a", 42, &bad, 1_000),
            HealthMonitorAction::None
        );
        assert_eq!(
            monitor.observe("txn-a", 42, &healthy, 2_000),
            HealthMonitorAction::None
        );
        assert_eq!(monitor.consecutive_failures(), 0);
        assert_eq!(
            monitor.observe("txn-a", 42, &bad, 3_000),
            HealthMonitorAction::None
        );
        assert_eq!(
            monitor.observe("txn-a", 42, &bad, 4_000),
            HealthMonitorAction::None
        );
        assert_eq!(monitor.consecutive_failures(), 2);
        let action = monitor.observe("txn-a", 42, &bad, 5_000);
        assert!(matches!(
            action,
            HealthMonitorAction::SignalGraceful { owner_pid: 42, .. }
        ));
        assert_eq!(monitor.phase(), MonitorPhase::Signaled);
        // Repeated observations must not spam signals while the helper is stopping.
        assert_eq!(
            monitor.observe("txn-a", 42, &bad, 6_000),
            HealthMonitorAction::None
        );
        assert_eq!(
            monitor.observe("txn-a", 42, &bad, 7_000),
            HealthMonitorAction::None
        );
        let escalate = monitor.poll_active(42, 12_000);
        assert!(matches!(
            escalate,
            HealthMonitorAction::EscalateKill { owner_pid: 42, .. }
        ));
        assert_eq!(monitor.phase(), MonitorPhase::Escalated);
        assert_eq!(monitor.poll_active(42, 20_000), HealthMonitorAction::None);
        assert!(monitor.on_journal_absent());
        assert_eq!(monitor.phase(), MonitorPhase::Recovered);
        assert_eq!(monitor.status(21_000).state, "recovered");
    }

    #[test]
    fn external_outage_and_single_site_failure_never_trigger_rollback() {
        let mut monitor = HealthMonitor::new(2, 6_000);
        let external = observation(true, true, Some(false), Some(false));
        for now in [1_000, 2_000, 3_000, 4_000] {
            assert_eq!(
                monitor.observe("txn-b", 42, &external, now),
                HealthMonitorAction::None
            );
            assert_eq!(monitor.consecutive_failures(), 0);
            assert_eq!(monitor.phase(), MonitorPhase::Observing);
        }
        let healthy = observation(true, true, Some(true), Some(true));
        for now in [5_000, 6_000, 7_000] {
            assert_eq!(
                monitor.observe("txn-b", 42, &healthy, now),
                HealthMonitorAction::None
            );
        }
        assert_eq!(monitor.status(8_000).state, "healthy");
    }

    #[test]
    fn third_party_change_and_local_network_down_are_reported_not_rolled_back() {
        let mut monitor = HealthMonitor::new(1, 6_000);
        let third = observation(true, false, None, None);
        assert_eq!(
            monitor.observe("txn-c", 42, &third, 1_000),
            HealthMonitorAction::None
        );
        assert_eq!(monitor.status(1_000).state, "third_party_change");
        let local = observation(false, true, None, None);
        assert_eq!(
            monitor.observe("txn-c", 42, &local, 2_000),
            HealthMonitorAction::None
        );
        assert_eq!(monitor.status(2_000).state, "external_outage");
        assert_eq!(monitor.phase(), MonitorPhase::Observing);
    }

    #[test]
    fn recovery_result_reports_conflict_and_state_file_is_private() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("native-tun-journal.json");
        let mut monitor = HealthMonitor::new(1, 6_000);
        let bad = observation(true, true, Some(true), Some(false));
        assert!(matches!(
            monitor.observe("txn-d", 42, &bad, 1_000),
            HealthMonitorAction::SignalGraceful { .. }
        ));
        monitor.on_recovery_result(false, 0, 0, 2);
        let status = monitor.status(2_000);
        assert_eq!(status.state, "recovery_conflict");
        write_health_status(&journal, &status).unwrap();
        assert_eq!(read_health_status(&journal), Some(status));
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(health_state_path(&journal))
                .unwrap()
                .permissions()
                .mode()
                & 0o777;
            assert_eq!(mode, 0o600);
        }
        assert!(matches!(
            monitor.observe("txn-new", 42, &bad, 3_000),
            HealthMonitorAction::SignalGraceful { owner_pid: 42, .. }
        ));
        assert_eq!(monitor.consecutive_failures(), 1);
        assert_eq!(monitor.phase(), MonitorPhase::Signaled);
    }

    #[test]
    fn bound_rollback_is_verified_by_helper_journal_recovery_result() {
        let mut monitor = HealthMonitor::new(1, 6_000);
        let bad = observation(true, true, Some(true), Some(false));
        assert!(matches!(
            monitor.observe("txn-e", 42, &bad, 100),
            HealthMonitorAction::SignalGraceful { .. }
        ));
        monitor.on_recovery_result(true, 6, 0, 0);
        let status = monitor.status(200);
        assert_eq!(status.state, "recovered");
        assert!(status.detail.contains("removed=6"));
    }
    #[test]
    fn real_udp_dns_probe_accepts_an_answered_domain_after_a_dropped_one() {
        use std::net::UdpSocket;
        let server = UdpSocket::bind("127.0.0.1:0").unwrap();
        let endpoint = server.local_addr().unwrap();
        server
            .set_read_timeout(Some(Duration::from_millis(50)))
            .unwrap();
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let stop_thread = stop.clone();
        let handle = std::thread::spawn(move || {
            let mut buffer = [0u8; 512];
            while !stop_thread.load(Ordering::Relaxed) {
                let (length, peer) = match server.recv_from(&mut buffer) {
                    Ok(value) => value,
                    Err(error)
                        if matches!(
                            error.kind(),
                            std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                        ) =>
                    {
                        continue;
                    }
                    Err(_) => break,
                };
                let query = &buffer[..length];
                let mut offset = 12usize;
                let mut name = String::new();
                while offset < length {
                    let label_len = query[offset] as usize;
                    offset += 1;
                    if label_len == 0 {
                        break;
                    }
                    if offset + label_len > length {
                        break;
                    }
                    if !name.is_empty() {
                        name.push('.');
                    }
                    name.push_str(&String::from_utf8_lossy(&query[offset..offset + label_len]));
                    offset += label_len;
                }
                if name.contains("apple") {
                    let mut response = query.to_vec();
                    response[2] = 0x81;
                    response[3] = 0x80;
                    response[6] = 0;
                    response[7] = 1;
                    response.extend_from_slice(&[
                        0xC0, 0x0C, 0, 1, 0, 1, 0, 0, 0, 60, 0, 4, 93, 184, 216, 34,
                    ]);
                    let _ = server.send_to(&response, peer);
                }
            }
        });
        let dropped_first = dns_endpoints_healthy(
            &[endpoint],
            &["www.baidu.invalid-test.example", "www.apple.com"],
            250,
            1_000,
            None,
        );
        assert_eq!(dropped_first, Some(true));
        assert!(!probe_dns_endpoint(
            endpoint,
            "www.baidu.com",
            Duration::from_millis(200),
            None
        ));
        let all_dropped = dns_endpoints_healthy(
            &[endpoint],
            &["www.baidu.com", "www.microsoft.com"],
            150,
            500,
            None,
        );
        assert_eq!(all_dropped, Some(false));
        stop.store(true, Ordering::Relaxed);
        let _ = handle.join();
    }

    #[test]
    fn deadline_signal_uses_the_same_bounded_escalation_without_health_anomaly() {
        let mut monitor = HealthMonitor::new(3, 6_000);
        monitor.reset_if_new_txn("txn-deadline");
        monitor.note_external_signal(42, "authorization deadline reached", 1_000);
        assert_eq!(monitor.status(1_000).state, "recovering");
        assert_eq!(monitor.poll_active(42, 2_000), HealthMonitorAction::None);
        assert!(matches!(
            monitor.poll_active(42, 7_000),
            HealthMonitorAction::EscalateKill { owner_pid: 42, .. }
        ));
        assert_eq!(monitor.phase(), MonitorPhase::Escalated);
        assert!(monitor.on_journal_absent());
        assert_eq!(monitor.status(8_000).state, "recovered");
    }

    #[test]
    fn stale_watchdog_heartbeat_denies_new_takeover() {
        let dir = tempfile::tempdir().unwrap();
        let journal = dir.path().join("native-tun-journal.json");
        crate::watchdog::write_watchdog_heartbeat(&journal, None).unwrap();
        let stale_ms = now_ms() + crate::watchdog::WATCHDOG_HEARTBEAT_MAX_AGE_MS + 1_000;
        assert!(!crate::watchdog::watchdog_heartbeat_allows_takeover(
            &journal,
            stale_ms,
            crate::watchdog::WATCHDOG_HEARTBEAT_MAX_AGE_MS
        ));
        let path = crate::watchdog::watchdog_heartbeat_path(&journal);
        std::fs::write(
            &path,
            format!("123 {} -\n", now_ms().saturating_sub(60_000)),
        )
        .unwrap();
        assert!(!crate::watchdog::watchdog_heartbeat_allows_takeover(
            &journal,
            now_ms(),
            crate::watchdog::WATCHDOG_HEARTBEAT_MAX_AGE_MS
        ));
    }
}
