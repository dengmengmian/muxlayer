//! Privileged Exit Node system-resource management.
//!
//! This module owns the macOS resources that make an authorized Exit Node
//! forwarding path real: IPv4 forwarding, a private PF anchor that performs
//! NAT/SNAT with an optional `route-to`, and the consumer's managed test
//! routes.
//!
//! Everything is driven by a typed request carrying a controller-signed
//! grant. The helper verifies that grant with its configured controller key;
//! it never trusts the desktop's word that something is authorized. Packet
//! level authorization (authenticated peer, source address, protocol,
//! destination scope, revocation) remains in the session bridge.
//!
//! Ownership rules:
//! - The helper is the only owner of the resources it creates.
//! - Resources live for the lifetime of the activation (the control socket)
//!   and at most until the grant expires.
//! - A journal is written before any system change; startup recovery removes
//!   leftovers before serving requests.

use std::fmt::Write as _;
use std::net::{IpAddr, Ipv4Addr};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use meshvia_connect::wire::SignedByController;
use meshvia_gateway::exit_node::{
    ExitNodeGrantBody, RoutePrefix, RouteScope, EXIT_NODE_GRANT_KIND,
};
use meshvia_types::{ErrorCode, MeshError};

pub use meshvia_gateway::exit_platform::{
    ExitActivateRequest, ExitCapabilitiesView, ExitDiagnosticsView, ExitReleaseMode,
    ExitRenewRequest, ExitRole, ExitStatusView, PhysicalEgressView,
    EXIT_PLATFORM_IPC_VERSION as EXIT_IPC_VERSION,
};

const EXIT_ANCHOR: &str = "com.apple/250.meshvia-exit";
const EXIT_JOURNAL_VERSION: u16 = 2;
/// A full-tunnel activation must have at least this much dead-man time left.
/// The check closes the arm-before-enable race where the deadline expires
/// while the user is still confirming the activation.
const FULL_TUNNEL_MIN_DEADMAN_MS: u64 = 120_000;
const EXIT_DEADMAN_DEADLINE: &str = "/var/run/meshvia/exit-deadman.deadline";
const PERSISTENT_EXIT_JOURNAL: &str = "/Library/Application Support/MeshVia/exit-state.json";
const HELPER_SERVICE_LABEL: &str = "com.meshvia.utun-helper";
const HELPER_SERVICE_PLIST: &str = "/Library/LaunchDaemons/com.meshvia.utun-helper.plist";
const HELPER_SERVICE_SOCKET: &str = "/var/run/meshvia/utun.sock";

/// The legacy timer guard for a helper without verified managed recovery.
/// Daily use instead proves the installed KeepAlive service owns this process
/// and the persistent journal; the full-tunnel policy selects the safe mode.
pub fn require_armed_deadman(now_ms: u64, deadline_ms: Option<u64>) -> Result<(), MeshError> {
    match deadline_ms {
        Some(deadline) if deadline >= now_ms.saturating_add(FULL_TUNNEL_MIN_DEADMAN_MS) => Ok(()),
        _ => Err(MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            "full tunnel requires an armed local dead-man; run `sudo meshvia-exit-recover --arm SECONDS` first",
        )),
    }
}

/// Managed daily use needs verified crash recovery, not an external timer
/// that could later restore direct traffic behind a still-active intent.
fn full_tunnel_recovery_guard(
    now_ms: u64,
    managed: bool,
    deadline_text: Option<&str>,
    journal: &Path,
) -> Result<(), MeshError> {
    if journal != Path::new(PERSISTENT_EXIT_JOURNAL) {
        return Err(MeshError::with_context(ErrorCode::InvalidConfiguration,
            "full tunnel requires the installed persistent journal; the global recovery command cannot restore an isolated journal"));
    }
    if managed {
        return if deadline_text.is_none() {
            Ok(())
        } else {
            Err(MeshError::with_context(ErrorCode::InvalidConfiguration,
                "an external recovery timer is still present; disarm it before managed full-tunnel use so it cannot silently restore direct traffic"))
        };
    }
    full_tunnel_guard_at(now_ms, deadline_text)
}

fn managed_recovery_matches(
    journal: &Path,
    executable: &Path,
    service: &serde_json::Value,
    service_pid: Option<u32>,
    current_pid: u32,
) -> bool {
    let Some(arguments) = service
        .get("ProgramArguments")
        .and_then(serde_json::Value::as_array)
    else {
        return false;
    };
    let last_value = |key: &str| {
        arguments
            .windows(2)
            .rfind(|pair| pair[0].as_str() == Some(key))
            .and_then(|pair| pair[1].as_str())
    };
    journal == Path::new(PERSISTENT_EXIT_JOURNAL)
        && current_pid > 1
        && service_pid == Some(current_pid)
        && service.get("Label").and_then(serde_json::Value::as_str) == Some(HELPER_SERVICE_LABEL)
        && service
            .get("KeepAlive")
            .and_then(serde_json::Value::as_bool)
            == Some(true)
        && arguments.first().and_then(serde_json::Value::as_str) == executable.to_str()
        && executable.to_str().is_some()
        && last_value("--socket") == Some(HELPER_SERVICE_SOCKET)
        && last_value("--exit-journal") == Some(PERSISTENT_EXIT_JOURNAL)
}

/// Refuse an already-owned split default before changing PF, DNS or routes.
/// A physical `default` does not prove the public route is unclaimed: other
/// VPNs can own the two more-specific /1 routes at the same time.
fn reject_existing_full_tunnel_routes(route_table: &str) -> Result<(), MeshError> {
    for line in route_table.lines() {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() < 4 || fields[2].contains('I') {
            continue;
        }
        if matches!(fields[0], "0/1" | "0.0.0.0/1" | "128.0/1" | "128.0.0.0/1") {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("public route {} is already owned by {}; another VPN may be active. MeshVia did not change routes, DNS or proxy settings", fields[0], fields[3]),
            ));
        }
    }
    Ok(())
}

/// The deadline file uses epoch seconds; Helper clocks use milliseconds.
fn full_tunnel_guard_at(now_ms: u64, deadline_text: Option<&str>) -> Result<(), MeshError> {
    let deadline_ms = deadline_text
        .and_then(|text| text.trim().parse::<u64>().ok())
        .map(|seconds| seconds.saturating_mul(1000));
    require_armed_deadman(now_ms, deadline_ms)
}

impl Default for ExitJournal {
    fn default() -> Self {
        Self {
            version: EXIT_JOURNAL_VERSION,
            role: ExitRole::Consumer,
            network_id: String::new(),
            grant_id: String::new(),
            tunnel_ifname: String::new(),
            overlay_ipv4: Ipv4Addr::UNSPECIFIED,
            egress_interface: None,
            egress_gateway: None,
            anchor: EXIT_ANCHOR.to_owned(),
            routes: Vec::new(),
            forwarding_initial: false,
            forwarding_changed: false,
            pf_token: None,
            grant_generation: 0,
            expires_at_ms: 0,
            full_tunnel: false,
            block_ipv6: false,
            exclude_routes: Vec::new(),
            original_default_gateway: None,
            original_default_interface: None,
            dns_service: None,
            dns_initial: Vec::new(),
            dns_applied: Vec::new(),
            pf_recovery_token: None,
        }
    }
}

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct ExitJournal {
    pub version: u16,
    pub role: ExitRole,
    pub network_id: String,
    pub grant_id: String,
    pub tunnel_ifname: String,
    pub overlay_ipv4: Ipv4Addr,
    pub egress_interface: Option<String>,
    pub egress_gateway: Option<Ipv4Addr>,
    pub anchor: String,
    pub routes: Vec<RoutePrefix>,
    pub forwarding_initial: bool,
    pub forwarding_changed: bool,
    pub pf_token: Option<u64>,
    #[serde(default)]
    pub grant_generation: u64,
    pub expires_at_ms: u64,
    /// Full-tunnel resource record. Defaults keep version-1 journals readable.
    #[serde(default)]
    pub full_tunnel: bool,
    #[serde(default)]
    pub block_ipv6: bool,
    #[serde(default)]
    pub exclude_routes: Vec<RoutePrefix>,
    #[serde(default)]
    pub original_default_gateway: Option<Ipv4Addr>,
    #[serde(default)]
    pub original_default_interface: Option<String>,
    #[serde(default)]
    pub dns_service: Option<String>,
    #[serde(default)]
    pub dns_initial: Vec<String>,
    #[serde(default)]
    pub dns_applied: Vec<String>,
    /// A recovery instance may acquire one extra PF enable reference when it
    /// finds a full-tunnel journal after a crash.
    #[serde(default)]
    pub pf_recovery_token: Option<u64>,
}

/// A physical egress candidate discovered from the live system.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PhysicalEgress {
    pub name: String,
    pub kind: String,
    pub ipv4: Option<Ipv4Addr>,
    pub gateway: Option<Ipv4Addr>,
    pub primary: bool,
}

/// The default route observed before a full-tunnel activation. It is the
/// physical path that exceptions and rollback must keep using.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DefaultRoute {
    pub gateway: Ipv4Addr,
    pub interface: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DnsConfig {
    pub service: String,
    /// Explicitly configured servers. Empty means the service inherits DHCP
    /// DNS; rollback must restore that state, not a copied resolver list.
    pub servers: Vec<String>,
    /// The resolver list the system actually uses (DHCP or explicit). This is
    /// what a provider can advertise as its exit DNS.
    pub effective: Vec<String>,
}

impl PhysicalEgress {
    pub fn view(&self) -> PhysicalEgressView {
        PhysicalEgressView {
            name: self.name.clone(),
            kind: self.kind.clone(),
            ipv4: self.ipv4,
            gateway: self.gateway,
            primary: self.primary,
        }
    }
}

/// Injectable system boundary. The production implementation runs absolute
/// macOS tools; tests use a fake that records every call.
pub trait ExitSystem: Send + Sync {
    fn now_ms(&self) -> u64;
    fn forwarding(&self) -> Result<bool, MeshError>;
    fn set_forwarding(&self, enabled: bool) -> Result<(), MeshError>;
    fn physical_egresses(&self) -> Result<Vec<PhysicalEgress>, MeshError>;
    fn pf_available(&self) -> bool;
    fn pf_enable(&self) -> Result<u64, MeshError>;
    fn pf_disable(&self, token: u64) -> Result<(), MeshError>;
    fn pf_load(&self, anchor: &str, rules: &str) -> Result<(), MeshError>;
    fn pf_flush(&self, anchor: &str) -> Result<(), MeshError>;
    fn add_route(&self, ifname: &str, route: &RoutePrefix) -> Result<(), MeshError>;
    fn remove_route(&self, ifname: &str, route: &RoutePrefix) -> Result<(), MeshError>;
    fn route_points_to(&self, ifname: &str, route: &RoutePrefix) -> Result<bool, MeshError>;
    fn read_journal(&self) -> Result<Option<ExitJournal>, MeshError>;
    fn write_journal(&self, journal: &ExitJournal) -> Result<(), MeshError>;
    fn remove_journal(&self) -> Result<(), MeshError>;
    fn log_event(&self, event: &serde_json::Value);

    /// Default IPv4 route observed before a full-tunnel takeover.
    fn default_route(&self) -> Result<Option<DefaultRoute>, MeshError> {
        Ok(None)
    }
    /// Verify the local recovery owner before taking over or rebuilding a
    /// full tunnel. The real adapter checks its managed service or an explicit
    /// legacy timer; deterministic test adapters may supply their own guard.
    fn full_tunnel_guard(&self) -> Result<(), MeshError> {
        Ok(())
    }
    /// Install an exception route through the original physical gateway.
    fn add_route_via(
        &self,
        _ifname: &str,
        _gateway: Ipv4Addr,
        _route: &RoutePrefix,
    ) -> Result<(), MeshError> {
        Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "full-tunnel exception routes are not implemented by this system",
        ))
    }
    /// Remove an exception route installed by `add_route_via`. The gateway is
    /// part of the ownership check: a more-specific route owned by another
    /// VPN or the connected LAN must not be deleted.
    fn remove_route_via(
        &self,
        _ifname: &str,
        _gateway: Ipv4Addr,
        _route: &RoutePrefix,
    ) -> Result<(), MeshError> {
        Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "full-tunnel exception routes are not implemented by this system",
        ))
    }
    /// Install an unscoped route through the tunnel interface. Used for the
    /// 0.0.0.0/1 + 128.0.0.0/1 full-tunnel takeover.
    fn add_global_route(&self, _ifname: &str, _route: &RoutePrefix) -> Result<(), MeshError> {
        Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "full-tunnel routes are not implemented by this system",
        ))
    }
    fn remove_global_route(&self, _ifname: &str, _route: &RoutePrefix) -> Result<(), MeshError> {
        Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "full-tunnel routes are not implemented by this system",
        ))
    }
    /// Explicit IPv6 blackhole when the exit is IPv4-only. Two /1 routes make
    /// every IPv6 destination unreachable without touching a real IPv6
    /// default route.
    fn add_blackhole_v6(&self, _prefix: &RoutePrefix) -> Result<(), MeshError> {
        Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "IPv6 blocking is not implemented by this system",
        ))
    }
    fn remove_blackhole_v6(&self, _prefix: &RoutePrefix) -> Result<(), MeshError> {
        Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "IPv6 blocking is not implemented by this system",
        ))
    }
    /// DNS service and servers currently configured for a physical interface.
    fn dns_config(&self, _ifname: &str) -> Result<Option<DnsConfig>, MeshError> {
        Ok(None)
    }
    /// Apply or restore the system DNS servers for a network service. An empty
    /// slice restores the "empty" state.
    fn set_dns(&self, _service: &str, _servers: &[String]) -> Result<(), MeshError> {
        Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "system DNS takeover is not implemented by this system",
        ))
    }

    /// Read-only observability. Implementations must use fixed commands and
    /// never accept a caller-supplied path, filter or command line.
    fn forwarding_v6(&self) -> Option<bool> {
        None
    }
    fn pf_diagnostics(&self, _anchor: &str) -> (String, String, String, String) {
        (String::new(), String::new(), String::new(), String::new())
    }
    fn route_table(&self) -> String {
        String::new()
    }
    fn interface_dump(&self, _ifname: &str) -> String {
        String::new()
    }
}

/// The identity of the tunnel the helper currently owns. Exit activation is
/// bound to this exact interface; a different name is rejected.
#[derive(Debug, Clone)]
pub struct TunnelBinding {
    pub ifname: String,
    pub ipv4: Ipv4Addr,
}

struct ActiveExit {
    status: ExitStatusView,
    journal: ExitJournal,
    /// The signed grant body that authorized this activation. Renewals must
    /// keep every authorization-relevant field identical; only the issuance
    /// counter and time window may advance.
    grant: ExitNodeGrantBody,
}

/// A full-tunnel activation that ended without an explicit user stop. Routes
/// through the old tunnel are gone, but the kill switch, IPv6 blackhole and
/// exit DNS stay in place so managed public traffic cannot silently fall back
/// to the local default route.
#[derive(Clone)]
struct BlockedExit {
    journal: ExitJournal,
    reason: String,
}

/// The fields every grant-bearing request must carry. Activation and renewal
/// use the same verification; only the resource application differs.
struct GrantRequest<'a> {
    version: u16,
    role: ExitRole,
    grant: &'a str,
    network_id: &'a str,
    exit_node_device_id: &'a str,
    consumer_device_id: &'a str,
    tunnel_ifname: &'a str,
}

impl<'a> From<&'a ExitActivateRequest> for GrantRequest<'a> {
    fn from(request: &'a ExitActivateRequest) -> Self {
        Self {
            version: request.version,
            role: request.role,
            grant: &request.grant,
            network_id: &request.network_id,
            exit_node_device_id: &request.exit_node_device_id,
            consumer_device_id: &request.consumer_device_id,
            tunnel_ifname: &request.tunnel_ifname,
        }
    }
}

impl<'a> From<&'a ExitRenewRequest> for GrantRequest<'a> {
    fn from(request: &'a ExitRenewRequest) -> Self {
        Self {
            version: request.version,
            role: request.role,
            grant: &request.grant,
            network_id: &request.network_id,
            exit_node_device_id: &request.exit_node_device_id,
            consumer_device_id: &request.consumer_device_id,
            tunnel_ifname: &request.tunnel_ifname,
        }
    }
}

pub struct ExitManager {
    system: Arc<dyn ExitSystem>,
    controller_public: Option<[u8; 32]>,
    state: Mutex<Option<ActiveExit>>,
    blocked: Mutex<Option<BlockedExit>>,
    operation: Mutex<()>,
    /// Activation identity handed to every status and deactivate request.
    /// A control connection that retires late carries the id it owned, so it
    /// cannot tear down a replacement activation that reused the same grant.
    next_activation: AtomicU64,
}

impl ExitManager {
    pub fn new(system: Arc<dyn ExitSystem>, controller_public: Option<[u8; 32]>) -> Self {
        Self {
            system,
            controller_public,
            state: Mutex::new(None),
            blocked: Mutex::new(None),
            operation: Mutex::new(()),
            next_activation: AtomicU64::new(0),
        }
    }

    /// Remove leftovers recorded by a previous helper instance before serving
    /// any request. Failing this is a hard startup error: continuing would
    /// leave forwarding or PF state whose owner is unknown.
    pub fn recover(&self) -> Result<(), MeshError> {
        let Some(journal) = self.system.read_journal()? else {
            return Ok(());
        };
        let _guard = self
            .operation
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if journal.full_tunnel {
            self.recover_blocked_full_tunnel(journal)?;
            return Ok(());
        }
        self.rollback(&journal).map_err(|error| {
            MeshError::with_context(
                ErrorCode::RouteRevertFailed,
                format!(
                    "could not clean the previous exit activation {}: {}",
                    journal.grant_id,
                    error.context.unwrap_or_default()
                ),
            )
        })?;
        self.system.log_event(&serde_json::json!({
            "event": "recovered",
            "at_ms": self.system.now_ms(),
            "grant_id": journal.grant_id,
            "role": journal.role,
        }));
        Ok(())
    }

    /// Recovery of a full-tunnel activation that was never explicitly
    /// stopped. Removing the tunnel routes is not enough: the local default
    /// route would silently start carrying public traffic. Keep (or reload)
    /// the kill switch and record the blocked state so only an explicit stop
    /// restores the original path.
    fn recover_blocked_full_tunnel(&self, mut journal: ExitJournal) -> Result<(), MeshError> {
        for route in journal.routes.clone() {
            let _ = self
                .system
                .remove_global_route(&journal.tunnel_ifname, &route);
        }
        journal.routes.clear();
        // A reboot resets PF's enable references. Re-acquire a reference and
        // replace the old token; disabling it first is safe when another PF
        // user still holds its own reference.
        if let Some(old_token) = journal.pf_token {
            let _ = self.system.pf_disable(old_token);
        }
        journal.pf_token = Some(self.system.pf_enable()?);
        journal.pf_recovery_token = None;
        let rules = render_blocked_rules(&journal);
        self.system.pf_load(EXIT_ANCHOR, &rules).map_err(|error| {
            MeshError::with_context(
                ErrorCode::RouteRevertFailed,
                format!(
                    "could not keep the full-tunnel kill switch after a restart: {}",
                    error.context.unwrap_or_default()
                ),
            )
        })?;
        if journal.block_ipv6 {
            for prefix in full_tunnel_ipv6_blackholes() {
                let _ = self.system.add_blackhole_v6(&prefix);
            }
        }
        // Routes are not persistent across a reboot. Re-install the exception
        // routes best-effort; if the physical network changed, the block (and
        // the user's explicit stop) still remain available.
        if let (Some(interface), Some(gateway)) = (
            journal.original_default_interface.clone(),
            journal.original_default_gateway,
        ) {
            for route in &journal.exclude_routes {
                let _ = self.system.add_route_via(&interface, gateway, route);
            }
        }
        if let Some(service) = &journal.dns_service {
            if !journal.dns_applied.is_empty() {
                let _ = self.system.set_dns(service, &journal.dns_applied);
            }
        }
        self.system.write_journal(&journal)?;
        self.system.log_event(&serde_json::json!({
            "event": "blocked_recovered",
            "at_ms": self.system.now_ms(),
            "grant_id": journal.grant_id,
            "reason": "helper restarted while a full tunnel was active",
        }));
        *self
            .blocked
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(BlockedExit {
            journal,
            reason: "helper restarted while a full tunnel was active".to_owned(),
        });
        Ok(())
    }

    pub fn capabilities(&self) -> ExitCapabilitiesView {
        let egresses = self.system.physical_egresses().unwrap_or_default();
        let mut limitations = Vec::new();
        if self.controller_public.is_none() {
            limitations.push(
                "no Controller trust anchor is configured for the helper; exit activation is disabled"
                    .to_owned(),
            );
        }
        if egresses.is_empty() {
            limitations.push("no physical egress interface was discovered".to_owned());
        }
        if !self.system.pf_available() {
            limitations.push("PF is not available to the helper".to_owned());
        }
        limitations.push(
            "IPv6 full forwarding is not enabled; full IPv4 tunnels block public IPv6".to_owned(),
        );
        let dns_interface = egresses
            .iter()
            .find(|egress| egress.primary && egress.ipv4.is_some())
            .or_else(|| {
                egresses
                    .iter()
                    .find(|egress| egress.ipv4.is_some() && egress.gateway.is_some())
            })
            .or_else(|| egresses.iter().find(|egress| egress.ipv4.is_some()))
            .or_else(|| egresses.first());
        let dns_servers = dns_interface
            .and_then(|egress| self.system.dns_config(&egress.name).ok().flatten())
            .map(|config| {
                config
                    .effective
                    .iter()
                    .filter_map(|server| server.parse::<Ipv4Addr>().ok())
                    .collect()
            })
            .unwrap_or_default();
        let blocked = self
            .blocked
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|blocked| (blocked.reason.clone(), blocked.journal.grant_id.clone()));
        ExitCapabilitiesView {
            ipc_version: EXIT_IPC_VERSION,
            exit_supported: self.controller_public.is_some() && self.system.pf_available(),
            controller_trust_configured: self.controller_public.is_some(),
            forwarding_enabled: self.system.forwarding().unwrap_or(false),
            pf_available: self.system.pf_available(),
            physical_interfaces: egresses.iter().map(PhysicalEgress::view).collect(),
            limitations,
            dns_servers,
            blocked: blocked.is_some(),
            blocked_reason: blocked.map(|(reason, grant)| format!("{reason} (grant {grant})")),
        }
    }

    pub fn status(&self) -> Option<ExitStatusView> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .as_ref()
            .map(|active| active.status.clone())
    }

    /// A read-only snapshot of what the helper currently owns and observes.
    /// This does not authorize anything and is safe to call at any time.
    pub fn diagnostics(&self) -> ExitDiagnosticsView {
        let active = self.status();
        let anchor = active
            .as_ref()
            .map(|status| status.anchor.clone())
            .unwrap_or_else(|| EXIT_ANCHOR.to_owned());
        let tunnel_interface = active.as_ref().map(|status| status.tunnel_ifname.clone());
        let (pf_info, pf_rules, pf_nat_rules, pf_states) = self.system.pf_diagnostics(&anchor);
        ExitDiagnosticsView {
            captured_at_ms: self.system.now_ms(),
            forwarding_v4: self.system.forwarding().ok(),
            forwarding_v6: self.system.forwarding_v6(),
            active_exit: active.is_some(),
            tunnel_interface_dump: tunnel_interface
                .as_deref()
                .map(|ifname| self.system.interface_dump(ifname))
                .unwrap_or_default(),
            tunnel_interface,
            pf_info,
            pf_rules,
            pf_nat_rules,
            pf_states,
            route_table: self.system.route_table(),
        }
    }

    /// Activate a provider or consumer data plane. The caller must keep the
    /// control socket open; the caller's guard invokes `deactivate` on EOF.
    pub fn activate(
        &self,
        request: &ExitActivateRequest,
        tunnel: &TunnelBinding,
    ) -> Result<ExitStatusView, MeshError> {
        let _guard = self
            .operation
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let grant = self.verify_grant(&GrantRequest::from(request), tunnel)?;
        if self.status().is_some() {
            return Err(MeshError::new(ErrorCode::AlreadyRunning));
        }
        if request.role == ExitRole::Consumer
            && request.full_tunnel
            && grant.body.route_scope.full_ipv4
        {
            // Check before taking the blocked journal: rejection must preserve
            // its kill switch and ownership for a later explicit stop/retry.
            self.system.full_tunnel_guard()?;
        }
        // Keep the original rollback owner until the replacement commits.
        // Preparation can fail before activate_from_blocked updates its copy.
        let blocked = self
            .blocked
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .clone();
        let activation_id = self
            .next_activation
            .fetch_add(1, Ordering::SeqCst)
            .saturating_add(1);
        if let Some(blocked) = blocked {
            if request.role != ExitRole::Consumer
                || !request.full_tunnel
                || !grant.body.route_scope.full_ipv4
            {
                *self
                    .blocked
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(blocked);
                return Err(MeshError::with_context(
                    ErrorCode::AlreadyRunning,
                    "the previous full tunnel is blocked; stop it explicitly before starting another Exit",
                ));
            }
            let result = self.activate_from_blocked(request, tunnel, grant, activation_id, blocked);
            if result.is_ok() {
                *self
                    .blocked
                    .lock()
                    .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
            }
            return result;
        }
        match request.role {
            ExitRole::Provider => self.activate_provider(request, tunnel, grant, activation_id),
            ExitRole::Consumer => self.activate_consumer(request, tunnel, grant, activation_id),
        }
    }

    /// Extend an active activation with a newer signed grant. This never
    /// touches system resources: it only advances the expiry/issuance counter
    /// after proving the new grant is the same authorization with a strictly
    /// newer generation and a non-shortening window.
    pub fn renew(
        &self,
        request: &ExitRenewRequest,
        tunnel: &TunnelBinding,
    ) -> Result<ExitStatusView, MeshError> {
        let _guard = self
            .operation
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let grant = self.verify_grant(&GrantRequest::from(request), tunnel)?;
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let active = state.as_mut().ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::NotRunning,
                "no exit activation is active for this helper",
            )
        })?;
        if active.status.role != request.role {
            return Err(MeshError::with_context(
                ErrorCode::ControlUnauthorized,
                "renewal role does not match the active activation",
            ));
        }
        if active.status.grant_id != grant.body.grant_id {
            return Err(MeshError::with_context(
                ErrorCode::ControlUnauthorized,
                "renewal belongs to another grant id",
            ));
        }
        if grant.body.grant_generation <= active.status.grant_generation {
            return Err(MeshError::with_context(
                ErrorCode::StaleGeneration,
                format!(
                    "renewal generation {} does not advance active generation {}",
                    grant.body.grant_generation, active.status.grant_generation
                ),
            ));
        }
        if !same_authorization(&active.grant, &grant.body) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidSignature,
                "renewal changes the authorized binding; only its generation and time window may advance",
            ));
        }
        if grant.expires_at_ms < active.status.expires_at_ms {
            return Err(MeshError::with_context(
                ErrorCode::InvalidSignature,
                "renewal shortens the active grant window",
            ));
        }
        let mut journal = active.journal.clone();
        journal.grant_generation = grant.body.grant_generation;
        journal.expires_at_ms = grant.expires_at_ms;
        // Persist before reporting success so a crash cannot leave an
        // in-memory extension with an older journal.
        self.system.write_journal(&journal)?;
        active.journal = journal;
        active.status.grant_generation = grant.body.grant_generation;
        active.status.expires_at_ms = grant.expires_at_ms;
        active.grant = grant.body;
        let status = active.status.clone();
        drop(state);
        self.system.log_event(&serde_json::json!({
            "event": "renewed",
            "at_ms": status.expires_at_ms,
            "grant_id": status.grant_id,
            "grant_generation": status.grant_generation,
            "expires_at_ms": status.expires_at_ms,
        }));
        Ok(status)
    }

    fn verify_grant(
        &self,
        request: &GrantRequest<'_>,
        tunnel: &TunnelBinding,
    ) -> Result<SignedByController<ExitNodeGrantBody>, MeshError> {
        if request.version != EXIT_IPC_VERSION {
            return Err(MeshError::with_context(
                ErrorCode::ProtocolVersionMismatch,
                "unsupported helper exit IPC version",
            ));
        }
        if request.tunnel_ifname != tunnel.ifname {
            return Err(MeshError::with_context(
                ErrorCode::ControlUnauthorized,
                "the requested tunnel is not owned by this helper",
            ));
        }
        let public = self.controller_public.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                "the helper has no Controller trust anchor; exit activation is unavailable",
            )
        })?;
        let grant: SignedByController<ExitNodeGrantBody> = serde_json::from_str(request.grant)
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::InvalidSignature,
                    format!("grant JSON is invalid: {error}"),
                )
            })?;
        grant.verify(Some(&public), EXIT_NODE_GRANT_KIND)?;
        if grant.body.network_id.to_hex() != request.network_id {
            return Err(MeshError::with_context(
                ErrorCode::NetworkUnauthorized,
                "grant belongs to another network",
            ));
        }
        if grant.body.exit_node_device_id.to_hex() != request.exit_node_device_id {
            return Err(MeshError::with_context(
                ErrorCode::InvalidSignature,
                "grant is not bound to the requested exit node",
            ));
        }
        if grant.body.grantee_device_id.to_hex() != request.consumer_device_id {
            return Err(MeshError::with_context(
                ErrorCode::InvalidSignature,
                "grant is not bound to the requested consumer",
            ));
        }
        if grant.body.generation == 0 || grant.body.grant_id.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidSignature,
                "grant has no stable identity",
            ));
        }
        if self.system.now_ms() > grant.expires_at_ms {
            return Err(MeshError::with_context(
                ErrorCode::PlatformTimeout,
                "grant is already expired",
            ));
        }
        grant.body.route_scope.validate()?;
        if grant.body.consumer_ipv4.is_none() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "this build requires the grant's IPv4 consumer address",
            ));
        }
        if request.role == ExitRole::Consumer {
            match grant.body.consumer_ipv4 {
                Some(address) if address == tunnel.ipv4 => {}
                Some(address) => {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidSignature,
                        format!(
                            "grant consumer address {address} is not this tunnel's address {}",
                            tunnel.ipv4
                        ),
                    ))
                }
                None => {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        "this build requires an IPv4 consumer address in the grant",
                    ))
                }
            }
        }
        Ok(grant)
    }

    fn activate_provider(
        &self,
        request: &ExitActivateRequest,
        tunnel: &TunnelBinding,
        grant: SignedByController<ExitNodeGrantBody>,
        activation_id: u64,
    ) -> Result<ExitStatusView, MeshError> {
        if !scope_has_ipv4(&grant.body.route_scope) {
            return Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                "P1-C only forwards IPv4; the grant has no IPv4 scope",
            ));
        }
        let egresses = self.system.physical_egresses()?;
        let primary = egresses.iter().find(|egress| egress.primary);
        let selected = match &request.egress_interface {
            Some(name) => egresses
                .iter()
                .find(|egress| &egress.name == name)
                .cloned()
                .ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidConfiguration,
                        format!(
                            "egress interface {name} is not a physical interface discovered by the helper"
                        ),
                    )
                })?,
            None => primary.cloned().ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::NativeHostUnavailable,
                    "no primary physical egress interface was discovered",
                )
            })?,
        };
        if selected.gateway.is_none() {
            return Err(MeshError::with_context(
                ErrorCode::NativeHostUnavailable,
                format!(
                    "physical egress {} has no discoverable IPv4 gateway; this build refuses to guess the next hop",
                    selected.name
                ),
            ));
        }
        if selected.ipv4.is_none() {
            return Err(MeshError::with_context(
                ErrorCode::NativeHostUnavailable,
                format!(
                    "physical egress {} has no IPv4 address; NAT would be fabricated",
                    selected.name
                ),
            ));
        }

        let forwarding_initial = self.system.forwarding()?;
        let mut journal = ExitJournal {
            version: EXIT_JOURNAL_VERSION,
            role: ExitRole::Provider,
            network_id: request.network_id.clone(),
            grant_id: grant.body.grant_id.clone(),
            tunnel_ifname: tunnel.ifname.clone(),
            overlay_ipv4: tunnel.ipv4,
            egress_interface: Some(selected.name.clone()),
            egress_gateway: selected.gateway,
            anchor: EXIT_ANCHOR.to_owned(),
            routes: Vec::new(),
            forwarding_initial,
            forwarding_changed: !forwarding_initial,
            pf_token: None,
            grant_generation: grant.body.grant_generation,
            expires_at_ms: grant.expires_at_ms,
            ..ExitJournal::default()
        };
        self.system.write_journal(&journal)?;
        if let Err(error) = self.apply_provider(&mut journal, &grant) {
            let _ = self.rollback(&journal);
            return Err(error);
        }
        let status = ExitStatusView {
            role: ExitRole::Provider,
            activation_id,
            network_id: request.network_id.clone(),
            exit_node_device_id: request.exit_node_device_id.clone(),
            grantee_device_id: request.consumer_device_id.clone(),
            grant_id: grant.body.grant_id.clone(),
            generation: grant.body.generation,
            grant_generation: grant.body.grant_generation,
            expires_at_ms: grant.expires_at_ms,
            tunnel_ifname: tunnel.ifname.clone(),
            overlay_ipv4: tunnel.ipv4,
            egress_interface: Some(selected.name.clone()),
            egress_gateway: selected.gateway,
            anchor: EXIT_ANCHOR.to_owned(),
            routes: Vec::new(),
            activated_at_ms: self.system.now_ms(),
            forwarding_initial,
            forwarding_changed: !forwarding_initial,
            full_tunnel: false,
            ipv6_blocked: false,
            dns_servers: Vec::new(),
            exclude_routes: Vec::new(),
            default_route_interface: None,
        };
        self.system.log_event(&serde_json::json!({
            "event": "provider_activated",
            "at_ms": status.activated_at_ms,
            "grant_id": status.grant_id,
            "egress": status.egress_interface,
            "gateway": status.egress_gateway,
            "overlay": status.overlay_ipv4,
            "anchor": status.anchor,
        }));
        *self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ActiveExit {
            status: status.clone(),
            journal,
            grant: grant.body.clone(),
        });
        Ok(status)
    }

    /// Apply forwarding + PF. The journal is updated and persisted after each
    /// step so a crash can still release the exact PF reference.
    fn apply_provider(
        &self,
        journal: &mut ExitJournal,
        grant: &SignedByController<ExitNodeGrantBody>,
    ) -> Result<(), MeshError> {
        if !self.system.forwarding()? {
            self.system.set_forwarding(true)?;
        }
        let token = self.system.pf_enable()?;
        journal.pf_token = Some(token);
        self.system.write_journal(journal)?;
        let rules = render_provider_rules(journal, grant);
        self.system.pf_load(EXIT_ANCHOR, &rules)?;
        Ok(())
    }

    fn activate_consumer(
        &self,
        request: &ExitActivateRequest,
        tunnel: &TunnelBinding,
        grant: SignedByController<ExitNodeGrantBody>,
        activation_id: u64,
    ) -> Result<ExitStatusView, MeshError> {
        if grant.body.route_scope.full_ipv4 {
            return self.activate_consumer_full_tunnel(request, tunnel, grant, activation_id);
        }
        if request.full_tunnel {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "the activation requests a full tunnel but the signed grant is not full IPv4",
            ));
        }
        let routes = self.consumer_routes(request, &grant.body.route_scope)?;
        if routes.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidRoute,
                "the grant contains no explicit test prefix; refusing to install the default route",
            ));
        }
        let journal = ExitJournal {
            version: EXIT_JOURNAL_VERSION,
            role: ExitRole::Consumer,
            network_id: request.network_id.clone(),
            grant_id: grant.body.grant_id.clone(),
            tunnel_ifname: tunnel.ifname.clone(),
            overlay_ipv4: tunnel.ipv4,
            egress_interface: None,
            egress_gateway: None,
            anchor: EXIT_ANCHOR.to_owned(),
            routes: routes.clone(),
            forwarding_initial: self.system.forwarding().unwrap_or(false),
            forwarding_changed: false,
            pf_token: None,
            grant_generation: grant.body.grant_generation,
            expires_at_ms: grant.expires_at_ms,
            ..ExitJournal::default()
        };
        self.system.write_journal(&journal)?;
        let mut added = Vec::new();
        for route in &routes {
            match self.system.add_route(&tunnel.ifname, route) {
                Ok(()) => added.push(route.clone()),
                Err(error) => {
                    for route in added.iter().rev() {
                        let _ = self.system.remove_route(&tunnel.ifname, route);
                    }
                    let _ = self.system.remove_journal();
                    return Err(error);
                }
            }
        }
        let status = ExitStatusView {
            role: ExitRole::Consumer,
            activation_id,
            network_id: request.network_id.clone(),
            exit_node_device_id: request.exit_node_device_id.clone(),
            grantee_device_id: request.consumer_device_id.clone(),
            grant_id: grant.body.grant_id.clone(),
            generation: grant.body.generation,
            grant_generation: grant.body.grant_generation,
            expires_at_ms: grant.expires_at_ms,
            tunnel_ifname: tunnel.ifname.clone(),
            overlay_ipv4: tunnel.ipv4,
            egress_interface: None,
            egress_gateway: None,
            anchor: EXIT_ANCHOR.to_owned(),
            routes: routes.clone(),
            activated_at_ms: self.system.now_ms(),
            forwarding_initial: journal.forwarding_initial,
            forwarding_changed: false,
            full_tunnel: false,
            ipv6_blocked: false,
            dns_servers: Vec::new(),
            exclude_routes: Vec::new(),
            default_route_interface: None,
        };
        self.system.log_event(&serde_json::json!({
            "event": "consumer_activated",
            "at_ms": status.activated_at_ms,
            "grant_id": status.grant_id,
            "tunnel": status.tunnel_ifname,
            "routes": status.routes,
        }));
        *self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ActiveExit {
            status: status.clone(),
            journal,
            grant: grant.body.clone(),
        });
        Ok(status)
    }

    /// Full IPv4 takeover for an ordinary application. This is the only
    /// consumer path that changes the system default path, DNS and PF.
    fn activate_consumer_full_tunnel(
        &self,
        request: &ExitActivateRequest,
        tunnel: &TunnelBinding,
        grant: SignedByController<ExitNodeGrantBody>,
        activation_id: u64,
    ) -> Result<ExitStatusView, MeshError> {
        if !request.full_tunnel || !grant.body.route_scope.full_ipv4 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "a full IPv4 grant requires an explicit full-tunnel activation",
            ));
        }
        if grant.body.route_scope.full_ipv6 {
            return Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                "IPv6 forwarding is not supported by this helper; the grant must be IPv4-only",
            ));
        }
        if !request.block_ipv6 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "an IPv4-only full tunnel must block public IPv6 to prevent a bypass",
            ));
        }
        let default = self.system.default_route()?.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::NativeHostUnavailable,
                "no IPv4 default route exists; refusing to invent a full-tunnel path",
            )
        })?;
        if default.interface == tunnel.ifname {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "the current default route already belongs to the MeshVia tunnel",
            ));
        }
        if default.interface.starts_with("utun") {
            return Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                format!(
                    "the current default route is held by {}, not a physical interface; refusing to take it over",
                    default.interface
                ),
            ));
        }
        let dns = self.system.dns_config(&default.interface)?.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::SystemDnsUnsupported,
                format!("no DNS service maps to {}", default.interface),
            )
        })?;
        let dns_servers: Vec<Ipv4Addr> = grant
            .body
            .dns_servers
            .iter()
            .filter_map(|address| match address {
                IpAddr::V4(address) => Some(*address),
                IpAddr::V6(_) => None,
            })
            .collect();
        if dns_servers.is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::SystemDnsUnsupported,
                "the full-tunnel grant carries no IPv4 exit DNS resolver",
            ));
        }
        let exclusions = full_tunnel_exclusions(&request.exclude_routes)?;
        let mut routes = full_tunnel_routes();
        routes.extend(
            dns_servers
                .iter()
                .map(|address| RoutePrefix {
                    address: IpAddr::V4(*address),
                    prefix_len: 32,
                })
                .collect::<Vec<_>>(),
        );
        let mut journal = ExitJournal {
            version: EXIT_JOURNAL_VERSION,
            role: ExitRole::Consumer,
            network_id: request.network_id.clone(),
            grant_id: grant.body.grant_id.clone(),
            tunnel_ifname: tunnel.ifname.clone(),
            overlay_ipv4: tunnel.ipv4,
            egress_interface: Some(default.interface.clone()),
            egress_gateway: Some(default.gateway),
            anchor: EXIT_ANCHOR.to_owned(),
            routes: routes.clone(),
            forwarding_initial: self.system.forwarding().unwrap_or(false),
            forwarding_changed: false,
            pf_token: None,
            grant_generation: grant.body.grant_generation,
            expires_at_ms: grant.expires_at_ms,
            full_tunnel: true,
            block_ipv6: true,
            exclude_routes: exclusions.clone(),
            original_default_gateway: Some(default.gateway),
            original_default_interface: Some(default.interface.clone()),
            dns_service: Some(dns.service.clone()),
            dns_initial: dns.servers.clone(),
            dns_applied: Vec::new(),
            pf_recovery_token: None,
        };
        self.system.write_journal(&journal)?;
        if let Err(error) = self.apply_consumer_full_tunnel(&mut journal, &default, &dns_servers) {
            let rollback = self.rollback(&journal);
            if let Err(rollback_error) = rollback {
                return Err(MeshError::with_context(
                    ErrorCode::RouteRevertFailed,
                    format!(
                        "full-tunnel activation failed ({}) and rollback failed ({}); journal retained",
                        error.context.unwrap_or_default(),
                        rollback_error.context.unwrap_or_default()
                    ),
                ));
            }
            return Err(error);
        }
        let status = ExitStatusView {
            role: ExitRole::Consumer,
            activation_id,
            network_id: request.network_id.clone(),
            exit_node_device_id: request.exit_node_device_id.clone(),
            grantee_device_id: request.consumer_device_id.clone(),
            grant_id: grant.body.grant_id.clone(),
            generation: grant.body.generation,
            grant_generation: grant.body.grant_generation,
            expires_at_ms: grant.expires_at_ms,
            tunnel_ifname: tunnel.ifname.clone(),
            overlay_ipv4: tunnel.ipv4,
            egress_interface: None,
            egress_gateway: None,
            anchor: EXIT_ANCHOR.to_owned(),
            routes,
            activated_at_ms: self.system.now_ms(),
            forwarding_initial: journal.forwarding_initial,
            forwarding_changed: false,
            full_tunnel: true,
            ipv6_blocked: true,
            dns_servers: dns_servers
                .iter()
                .map(|address| IpAddr::V4(*address))
                .collect(),
            exclude_routes: exclusions,
            default_route_interface: Some(default.interface),
        };
        self.system.log_event(&serde_json::json!({
            "event": "consumer_full_tunnel_activated",
            "at_ms": status.activated_at_ms,
            "grant_id": status.grant_id,
            "tunnel": status.tunnel_ifname,
            "egress": status.egress_interface,
            "dns": status.dns_servers,
            "ipv6_blocked": true,
            "exclude_routes": status.exclude_routes,
        }));
        *self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ActiveExit {
            status: status.clone(),
            journal,
            grant: grant.body.clone(),
        });
        Ok(status)
    }

    fn apply_consumer_full_tunnel(
        &self,
        journal: &mut ExitJournal,
        default: &DefaultRoute,
        dns_servers: &[Ipv4Addr],
    ) -> Result<(), MeshError> {
        // Exception routes are installed before the tunnel routes so the
        // controller, relay and peer underlay keep their physical path.
        for route in &journal.exclude_routes {
            self.system
                .add_route_via(&default.interface, default.gateway, route)?;
        }
        let token = self.system.pf_enable()?;
        journal.pf_token = Some(token);
        self.system.write_journal(journal)?;
        let rules = render_full_tunnel_rules(journal);
        self.system.pf_load(EXIT_ANCHOR, &rules)?;
        for prefix in full_tunnel_ipv6_blackholes() {
            self.system.add_blackhole_v6(&prefix)?;
        }
        for route in &journal.routes {
            self.system
                .add_global_route(&journal.tunnel_ifname, route)?;
        }
        let service = journal.dns_service.clone().ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::SystemDnsUnsupported,
                "no DNS service is recorded",
            )
        })?;
        let applied: Vec<String> = dns_servers
            .iter()
            .map(|server| server.to_string())
            .collect();
        self.system.set_dns(&service, &applied)?;
        journal.dns_applied = applied;
        self.system.write_journal(journal)?;
        Ok(())
    }
    fn consumer_routes(
        &self,
        request: &ExitActivateRequest,
        scope: &RouteScope,
    ) -> Result<Vec<RoutePrefix>, MeshError> {
        let candidates = if request.routes.is_empty() {
            scope
                .prefixes
                .iter()
                .filter(|prefix| prefix.address.is_ipv4() && prefix.prefix_len > 0)
                .cloned()
                .collect()
        } else {
            request.routes.clone()
        };
        let mut routes: Vec<RoutePrefix> = Vec::new();
        for prefix in candidates {
            if !scope_contains_prefix(scope, &prefix) {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    format!(
                        "route {}/{} is outside the signed grant scope",
                        prefix.address, prefix.prefix_len
                    ),
                ));
            }
            validate_managed_route(&prefix)?;
            if !routes.contains(&prefix) {
                routes.push(prefix);
            }
        }
        if routes.len() > 64 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidRoute,
                "too many managed consumer routes",
            ));
        }
        Ok(routes)
    }

    /// Stop the current activation. Idempotent. When `activation_id` is set,
    /// only that exact activation may be released: an older control
    /// connection retiring after a replacement must not tear down the new
    /// data plane. If cleanup fails the active record and its journal are
    /// intentionally kept so a later call or the next startup can retry;
    /// callers must not report a clean stop.
    pub fn deactivate(
        &self,
        activation_id: Option<u64>,
        mode: ExitReleaseMode,
        reason: &str,
    ) -> Result<(), MeshError> {
        let _guard = self
            .operation
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let active = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            match state.as_ref() {
                Some(active)
                    if activation_id
                        .map(|expected| active.status.activation_id == expected)
                        .unwrap_or(true) =>
                {
                    state.take()
                }
                _ => None,
            }
        };
        if let Some(active) = active {
            self.system.log_event(&serde_json::json!({
                "event": "deactivate",
                "at_ms": self.system.now_ms(),
                "grant_id": active.status.grant_id,
                "reason": reason,
                "mode": mode,
            }));
            if active.journal.full_tunnel && mode == ExitReleaseMode::Block {
                return self.block_active(active, reason);
            }
            return match self.rollback(&active.journal) {
                Ok(()) => Ok(()),
                Err(error) => {
                    *self
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(active);
                    Err(MeshError::with_context(
                        ErrorCode::RouteRevertFailed,
                        format!(
                            "exit resources could not be fully removed: {}",
                            error.context.unwrap_or_default()
                        ),
                    ))
                }
            };
        }
        // An explicit user stop is also the only way out of a blocked state.
        if mode == ExitReleaseMode::Stop {
            let blocked = self
                .blocked
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .take();
            if let Some(blocked) = blocked {
                self.system.log_event(&serde_json::json!({
                    "event": "blocked_cleared",
                    "at_ms": self.system.now_ms(),
                    "grant_id": blocked.journal.grant_id,
                    "reason": reason,
                }));
                if let Err(error) = self.rollback(&blocked.journal) {
                    *self
                        .blocked
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(blocked);
                    return Err(MeshError::with_context(
                        ErrorCode::RouteRevertFailed,
                        format!(
                            "blocked full-tunnel resources could not be removed: {}",
                            error.context.unwrap_or_default()
                        ),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Local out-of-band recovery for a machine whose desktop, Controller or
    /// Mesh session can no longer deliver an explicit stop. It reads the
    /// persistent journal and restores only the resources that journal proves
    /// MeshVia owns: tunnel routes, exception routes, IPv6 blackholes, the PF
    /// anchor/token and the original DNS servers. It never guesses a default
    /// gateway and never touches a route it did not record.
    ///
    /// Idempotent: no journal means nothing to do. This is intentionally a
    /// separate entry point from `recover()`, which keeps a full tunnel
    /// blocked after a helper restart; the emergency path is the user's
    /// explicit way back to the original network.
    pub fn emergency_release(&self, reason: &str) -> Result<Option<ExitJournal>, MeshError> {
        let _guard = self
            .operation
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(journal) = self.system.read_journal()? else {
            return Ok(None);
        };
        self.system.log_event(&serde_json::json!({
            "event": "emergency_release_start",
            "at_ms": self.system.now_ms(),
            "grant_id": journal.grant_id,
            "role": journal.role,
            "full_tunnel": journal.full_tunnel,
            "reason": reason,
        }));
        self.rollback(&journal)?;
        // A live helper clears its in-memory state through the control socket.
        // This clears the one-shot process's view; doing it here also keeps a
        // test/diagnostic call consistent if it shares the manager.
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        self.blocked
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        self.system.log_event(&serde_json::json!({
            "event": "emergency_release_done",
            "at_ms": self.system.now_ms(),
            "grant_id": journal.grant_id,
            "role": journal.role,
            "full_tunnel": journal.full_tunnel,
            "reason": reason,
        }));
        Ok(Some(journal))
    }

    /// Turn an active full tunnel into a fail-closed state: remove the tunnel
    /// routes so nothing enters a dead utun, keep the kill switch and IPv6
    /// blackhole, and retain the signed expiry/DNS record until the user
    /// explicitly stops.
    fn block_active(&self, active: ActiveExit, reason: &str) -> Result<(), MeshError> {
        let mut journal = active.journal;
        let mut first_error: Option<MeshError> = None;
        let mut record = |error: MeshError| {
            if first_error.is_none() {
                first_error = Some(error);
            }
        };
        for route in journal.routes.iter().rev() {
            if let Err(error) = self
                .system
                .remove_global_route(&journal.tunnel_ifname, route)
            {
                record(error);
            }
        }
        journal.routes.clear();
        let rules = render_blocked_rules(&journal);
        if let Err(error) = self.system.pf_load(EXIT_ANCHOR, &rules) {
            record(error);
        }
        if let Err(error) = self.system.write_journal(&journal) {
            record(error);
        }
        *self
            .blocked
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(BlockedExit {
            journal,
            reason: reason.to_owned(),
        });
        match first_error {
            Some(error) => Err(MeshError::with_context(
                ErrorCode::RouteRevertFailed,
                format!(
                    "full tunnel is blocked but cleanup was incomplete: {}",
                    error.context.unwrap_or_default()
                ),
            )),
            None => Ok(()),
        }
    }

    /// Rebuild a full tunnel while a previous one is blocked. The kill switch,
    /// IPv6 blackhole, DNS snapshot and original default path are reused, so
    /// there is no window in which public traffic falls back to the local
    /// default route.
    fn activate_from_blocked(
        &self,
        request: &ExitActivateRequest,
        tunnel: &TunnelBinding,
        grant: SignedByController<ExitNodeGrantBody>,
        activation_id: u64,
        blocked: BlockedExit,
    ) -> Result<ExitStatusView, MeshError> {
        let BlockedExit {
            mut journal,
            reason: blocked_reason,
        } = blocked;
        let gateway = journal.egress_gateway.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "the blocked full tunnel has no original gateway",
            )
        })?;
        let interface = journal.original_default_interface.clone().ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "the blocked full tunnel has no original interface",
            )
        })?;
        let dns_servers: Vec<Ipv4Addr> = grant
            .body
            .dns_servers
            .iter()
            .filter_map(|address| match address {
                IpAddr::V4(address) => Some(*address),
                IpAddr::V6(_) => None,
            })
            .collect();
        if dns_servers.is_empty() {
            *self
                .blocked
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(BlockedExit {
                journal,
                reason: blocked_reason,
            });
            return Err(MeshError::with_context(
                ErrorCode::SystemDnsUnsupported,
                "the new full-tunnel grant carries no IPv4 exit DNS resolver",
            ));
        }
        let new_exclusions = full_tunnel_exclusions(&request.exclude_routes)?;
        let mut exclusions = journal.exclude_routes.clone();
        for prefix in new_exclusions {
            if !exclusions.contains(&prefix) {
                exclusions.push(prefix);
            }
        }
        let mut routes = full_tunnel_routes();
        routes.extend(dns_servers.iter().map(|address| RoutePrefix {
            address: IpAddr::V4(*address),
            prefix_len: 32,
        }));
        journal.tunnel_ifname = tunnel.ifname.clone();
        journal.overlay_ipv4 = tunnel.ipv4;
        journal.grant_id = grant.body.grant_id.clone();
        journal.grant_generation = grant.body.grant_generation;
        journal.expires_at_ms = grant.expires_at_ms;
        journal.routes = routes.clone();
        journal.exclude_routes = exclusions.clone();
        journal.dns_applied = dns_servers
            .iter()
            .map(|server| server.to_string())
            .collect();
        if journal.pf_token.is_none() {
            journal.pf_token = Some(self.system.pf_enable()?);
        }
        self.system.write_journal(&journal)?;
        let mut applied = Vec::new();
        let result = (|| -> Result<(), MeshError> {
            for route in &journal.exclude_routes {
                self.system.add_route_via(&interface, gateway, route)?;
            }
            self.system
                .pf_load(EXIT_ANCHOR, &render_full_tunnel_rules(&journal))?;
            for route in &journal.routes {
                self.system
                    .add_global_route(&journal.tunnel_ifname, route)?;
                applied.push(route.clone());
            }
            let service = journal.dns_service.clone().ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::SystemDnsUnsupported,
                    "no DNS service is recorded",
                )
            })?;
            self.system.set_dns(&service, &journal.dns_applied)?;
            Ok(())
        })();
        if let Err(error) = result {
            for route in applied.iter().rev() {
                let _ = self
                    .system
                    .remove_global_route(&journal.tunnel_ifname, route);
            }
            journal.routes.clear();
            let _ = self
                .system
                .pf_load(EXIT_ANCHOR, &render_blocked_rules(&journal));
            let _ = self.system.write_journal(&journal);
            *self
                .blocked
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(BlockedExit {
                journal,
                reason: format!("rebuild failed: {}", error.code.name()),
            });
            return Err(error);
        }
        self.system.write_journal(&journal)?;
        let status = ExitStatusView {
            role: ExitRole::Consumer,
            activation_id,
            network_id: request.network_id.clone(),
            exit_node_device_id: request.exit_node_device_id.clone(),
            grantee_device_id: request.consumer_device_id.clone(),
            grant_id: grant.body.grant_id.clone(),
            generation: grant.body.generation,
            grant_generation: grant.body.grant_generation,
            expires_at_ms: grant.expires_at_ms,
            tunnel_ifname: tunnel.ifname.clone(),
            overlay_ipv4: tunnel.ipv4,
            egress_interface: None,
            egress_gateway: None,
            anchor: EXIT_ANCHOR.to_owned(),
            routes,
            activated_at_ms: self.system.now_ms(),
            forwarding_initial: journal.forwarding_initial,
            forwarding_changed: journal.forwarding_changed,
            full_tunnel: true,
            ipv6_blocked: journal.block_ipv6,
            dns_servers: dns_servers
                .iter()
                .map(|address| IpAddr::V4(*address))
                .collect(),
            exclude_routes: exclusions,
            default_route_interface: Some(interface),
        };
        self.system.log_event(&serde_json::json!({
            "event": "consumer_full_tunnel_rebuilt",
            "at_ms": status.activated_at_ms,
            "grant_id": status.grant_id,
            "tunnel": status.tunnel_ifname,
            "previous_block_reason": blocked_reason,
        }));
        *self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = Some(ActiveExit {
            status: status.clone(),
            journal,
            grant: grant.body.clone(),
        });
        Ok(status)
    }

    fn rollback(&self, journal: &ExitJournal) -> Result<(), MeshError> {
        let mut first_error: Option<MeshError> = None;
        let mut record = |error: MeshError| {
            if first_error.is_none() {
                first_error = Some(error);
            }
        };
        if journal.full_tunnel {
            for route in journal.routes.iter().rev() {
                if let Err(error) = self
                    .system
                    .remove_global_route(&journal.tunnel_ifname, route)
                {
                    record(error);
                }
            }
            if journal.block_ipv6 {
                for prefix in full_tunnel_ipv6_blackholes().iter().rev() {
                    if let Err(error) = self.system.remove_blackhole_v6(prefix) {
                        record(error);
                    }
                }
            }
            for route in journal.exclude_routes.iter().rev() {
                let ifname = journal
                    .original_default_interface
                    .as_deref()
                    .unwrap_or_default();
                if !ifname.is_empty() {
                    if let Some(gateway) = journal.original_default_gateway {
                        if let Err(error) = self.system.remove_route_via(ifname, gateway, route) {
                            record(error);
                        }
                    }
                }
            }
            if let Err(error) = self.system.pf_flush(&journal.anchor) {
                record(error);
            }
            if let Some(token) = journal.pf_token {
                if let Err(error) = self.system.pf_disable(token) {
                    record(error);
                }
            }
            if let Some(token) = journal.pf_recovery_token {
                if let Err(error) = self.system.pf_disable(token) {
                    record(error);
                }
            }
            if !journal.dns_applied.is_empty() {
                if let Some(service) = &journal.dns_service {
                    if let Err(error) = self.system.set_dns(service, &journal.dns_initial) {
                        record(error);
                    }
                }
            }
        } else {
            match journal.role {
                ExitRole::Provider => {
                    if let Err(error) = self.system.pf_flush(&journal.anchor) {
                        record(error);
                    }
                    if let Some(token) = journal.pf_token {
                        if let Err(error) = self.system.pf_disable(token) {
                            record(error);
                        }
                    }
                }
                ExitRole::Consumer => {
                    for route in journal.routes.iter().rev() {
                        match self.system.route_points_to(&journal.tunnel_ifname, route) {
                            Ok(true) => {
                                if let Err(error) =
                                    self.system.remove_route(&journal.tunnel_ifname, route)
                                {
                                    record(error);
                                }
                            }
                            Ok(false) => {}
                            Err(error) => record(error),
                        }
                    }
                }
            }
        }
        // Restore forwarding only when MeshVia changed it. If another process
        // enabled forwarding before us, leave it enabled.
        if journal.forwarding_changed {
            match self.system.forwarding() {
                Ok(true) => {
                    if let Err(error) = self.system.set_forwarding(false) {
                        record(error);
                    }
                }
                Ok(false) => {}
                Err(error) => record(error),
            }
        }
        match first_error {
            Some(error) => Err(error),
            None => self.system.remove_journal(),
        }
    }
}

/// Validate a managed consumer route. The default route, multicast,
/// loopback, link-local and unspecified prefixes are never installed.
pub fn validate_managed_route(prefix: &RoutePrefix) -> Result<(), MeshError> {
    match prefix.address {
        IpAddr::V4(address) => {
            if prefix.prefix_len == 0 || prefix.prefix_len > 32 {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    "managed routes may not be the default route",
                ));
            }
            if address.is_unspecified()
                || address.is_loopback()
                || address.is_multicast()
                || address.is_link_local()
                || address.is_broadcast()
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    format!(
                        "refusing a managed route to {address}/{}",
                        prefix.prefix_len
                    ),
                ));
            }
            // A /31 or /32 may legitimately address a host; broader prefixes
            // whose destination is the network address are not usable test
            // targets.
            if (1..=30).contains(&prefix.prefix_len) {
                let mask = u32::MAX << (32 - prefix.prefix_len);
                if u32::from(address) & mask == u32::from(address) {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidRoute,
                        format!(
                            "refusing a managed route whose destination is a network address: {address}/{}",
                            prefix.prefix_len
                        ),
                    ));
                }
            }
        }
        IpAddr::V6(_) => {
            return Err(MeshError::with_context(
                ErrorCode::PlatformUnsupported,
                "P1-C installs IPv4 test routes only",
            ));
        }
    }
    Ok(())
}

/// A renewal may advance only the issuance counter and the signing window.
/// Every field that changes what is authorized must stay byte-for-byte equal.
fn same_authorization(left: &ExitNodeGrantBody, right: &ExitNodeGrantBody) -> bool {
    left.network_id == right.network_id
        && left.exit_node_device_id == right.exit_node_device_id
        && left.grantee_device_id == right.grantee_device_id
        && left.grant_id == right.grant_id
        && left.application_id == right.application_id
        && left.generation == right.generation
        && left.route_scope == right.route_scope
        && left.egress == right.egress
        && left.dns_servers == right.dns_servers
        && left.consumer_ipv4 == right.consumer_ipv4
        && left.consumer_ipv6 == right.consumer_ipv6
        && left.allow_tcp == right.allow_tcp
        && left.allow_udp == right.allow_udp
        && left.allow_icmp == right.allow_icmp
}

pub fn scope_has_ipv4(scope: &RouteScope) -> bool {
    scope.full_ipv4
        || scope
            .prefixes
            .iter()
            .any(|prefix| prefix.address.is_ipv4() && prefix.prefix_len > 0)
}

pub fn scope_contains_prefix(scope: &RouteScope, prefix: &RoutePrefix) -> bool {
    if prefix.address.is_ipv4() && scope.full_ipv4 {
        return true;
    }
    if prefix.address.is_ipv6() && scope.full_ipv6 {
        return true;
    }
    scope
        .prefixes
        .iter()
        .any(|allowed| match (allowed.address, prefix.address) {
            (IpAddr::V4(allowed_address), IpAddr::V4(address)) => {
                allowed.prefix_len <= prefix.prefix_len
                    && prefix_within_v4(
                        allowed_address,
                        allowed.prefix_len,
                        address,
                        prefix.prefix_len,
                    )
            }
            (IpAddr::V6(allowed_address), IpAddr::V6(address)) => {
                allowed.prefix_len <= prefix.prefix_len
                    && prefix_within_v6(
                        allowed_address,
                        allowed.prefix_len,
                        address,
                        prefix.prefix_len,
                    )
            }
            _ => false,
        })
}

fn prefix_within_v4(
    network: Ipv4Addr,
    network_len: u8,
    candidate: Ipv4Addr,
    candidate_len: u8,
) -> bool {
    if network_len == 0 {
        return true;
    }
    let mask = u32::MAX << (32 - network_len);
    (u32::from(network) & mask) == (u32::from(candidate) & mask) && candidate_len >= network_len
}

fn prefix_within_v6(
    network: std::net::Ipv6Addr,
    network_len: u8,
    candidate: std::net::Ipv6Addr,
    candidate_len: u8,
) -> bool {
    if network_len == 0 {
        return true;
    }
    let mask = u128::MAX << (128 - network_len);
    (u128::from(network) & mask) == (u128::from(candidate) & mask) && candidate_len >= network_len
}

pub fn render_provider_rules(
    journal: &ExitJournal,
    grant: &SignedByController<ExitNodeGrantBody>,
) -> String {
    let Some(interface) = &journal.egress_interface else {
        return String::new();
    };
    // The forwarded packets carry the *consumer's* overlay source address;
    // the exit's own utun address never sources forwarded traffic.
    let Some(consumer) = grant.body.consumer_ipv4 else {
        return String::new();
    };
    let scope = scope_targets(&grant.body.route_scope);
    let mut rules = String::new();
    // Clamp the MSS on the return path so a peer that advertises a 1500-byte
    // path MTU cannot make the consumer emit a full segment plus TCP options
    // above the 1280-byte tunnel MTU. Without this, a TLS ClientHello or a
    // large upload is dropped by the tunnel's explicit MTU check.
    let _ = writeln!(
        rules,
        "scrub out on {} inet from {scope} to {consumer}/32 max-mss 1200",
        journal.tunnel_ifname
    );
    let _ = writeln!(
        rules,
        "nat on {interface} inet from {consumer}/32 to {scope} -> ({interface})"
    );
    // Match on the provider's tunnel *input*, not the physical egress. A
    // `pass out on en1` rule only matches packets the system routing table
    // already sends to en1; when another VPN owns the default route, the
    // packet never reaches that rule and route-to never applies. The inbound
    // rule forces the physical interface before the outbound route decision.
    let tunnel = &journal.tunnel_ifname;
    if let Some(gateway) = journal.egress_gateway {
        let _ = writeln!(
            rules,
            "pass in quick on {tunnel} route-to ({interface} {gateway}) inet from {consumer}/32 to {scope} keep state"
        );
    } else {
        let _ = writeln!(
            rules,
            "pass in quick on {tunnel} inet from {consumer}/32 to {scope} keep state"
        );
    }
    rules
}

/// PF target expression from the signed scope. A full IPv4 scope becomes
/// `any`; explicit prefixes are listed so an over-broad grant cannot be
/// widened by the helper.
/// The two /1 routes cover every IPv4 destination while leaving the original
/// default route in place as a fallback for the exceptions and for rollback.
fn full_tunnel_routes() -> Vec<RoutePrefix> {
    vec![
        RoutePrefix {
            address: IpAddr::V4(Ipv4Addr::new(0, 0, 0, 0)),
            prefix_len: 1,
        },
        RoutePrefix {
            address: IpAddr::V4(Ipv4Addr::new(128, 0, 0, 0)),
            prefix_len: 1,
        },
    ]
}

fn full_tunnel_ipv6_blackholes() -> Vec<RoutePrefix> {
    vec![
        RoutePrefix {
            address: "::".parse().unwrap(),
            prefix_len: 1,
        },
        RoutePrefix {
            address: "8000::".parse().unwrap(),
            prefix_len: 1,
        },
    ]
}

/// Destinations that stay on the local physical path. RFC1918, link-local and
/// the operator-provided underlay/management prefixes are explicit; loopback,
/// multicast and broadcast never leave the host and are handled by PF.
fn full_tunnel_exclusions(requested: &[RoutePrefix]) -> Result<Vec<RoutePrefix>, MeshError> {
    let mut exclusions = vec![
        RoutePrefix {
            address: IpAddr::V4(Ipv4Addr::new(10, 0, 0, 0)),
            prefix_len: 8,
        },
        RoutePrefix {
            address: IpAddr::V4(Ipv4Addr::new(172, 16, 0, 0)),
            prefix_len: 12,
        },
        RoutePrefix {
            address: IpAddr::V4(Ipv4Addr::new(192, 168, 0, 0)),
            prefix_len: 16,
        },
        RoutePrefix {
            address: IpAddr::V4(Ipv4Addr::new(169, 254, 0, 0)),
            prefix_len: 16,
        },
        // CGNAT is the Tailscale/management underlay on the acceptance Macs.
        // Keeping it direct preserves the independent orchestration path.
        RoutePrefix {
            address: IpAddr::V4(Ipv4Addr::new(100, 64, 0, 0)),
            prefix_len: 10,
        },
    ];
    for prefix in requested {
        if prefix.prefix_len == 0 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidRoute,
                "a full-tunnel exclusion may not be the default route",
            ));
        }
        match prefix.address {
            IpAddr::V4(address)
                if address.is_unspecified()
                    || address.is_loopback()
                    || address.is_multicast()
                    || address.is_broadcast() =>
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    format!("refusing a full-tunnel exclusion for {address}"),
                ))
            }
            IpAddr::V6(_) => {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    "the IPv4 full tunnel only accepts IPv4 exclusions",
                ))
            }
            IpAddr::V4(_) => {}
        }
        if !exclusions.contains(prefix) {
            exclusions.push(prefix.clone());
        }
    }
    if exclusions.len() > 64 {
        return Err(MeshError::with_context(
            ErrorCode::InvalidRoute,
            "too many full-tunnel exclusions",
        ));
    }
    Ok(exclusions)
}

fn pf_prefixes(prefixes: impl Iterator<Item = RoutePrefix>) -> String {
    let values: Vec<String> = prefixes
        .map(|prefix| format!("{}/{}", prefix.address, prefix.prefix_len))
        .collect();
    if values.is_empty() {
        "0.0.0.0/0".to_owned()
    } else {
        format!("{{ {} }}", values.join(", "))
    }
}

/// PF rules for an active full tunnel. Traffic through the tunnel is allowed;
/// direct traffic is limited to the explicit exceptions and the local private
/// ranges. The final rules drop every other outbound IPv4 packet even if a
/// route disappears or another process removes the tunnel routes.
fn render_full_tunnel_rules(journal: &ExitJournal) -> String {
    let mut rules = String::new();
    // Anchor-local rules must allow both loopback directions explicitly.
    // A stateful pass sees local TCP twice and can strand its handshake.
    let _ = writeln!(rules, "pass quick on lo0 all flags any no state");
    let _ = writeln!(
        rules,
        "pass out quick on {} inet from any to any flags any no state",
        journal.tunnel_ifname
    );
    let except = pf_prefixes(journal.exclude_routes.iter().cloned().chain([
        RoutePrefix {
            address: IpAddr::V4(Ipv4Addr::new(127, 0, 0, 0)),
            prefix_len: 8,
        },
        RoutePrefix {
            address: IpAddr::V4(Ipv4Addr::new(224, 0, 0, 0)),
            prefix_len: 4,
        },
        RoutePrefix {
            address: IpAddr::V4(Ipv4Addr::BROADCAST),
            prefix_len: 32,
        },
    ]));
    let _ = writeln!(
        rules,
        "pass out quick inet from any to {except} flags any no state"
    );
    let _ = writeln!(rules, "block drop out quick inet from any to any");
    let _ = writeln!(
        rules,
        "pass out quick inet6 from any to {{ fe80::/10, ff00::/8 }} flags any no state"
    );
    let _ = writeln!(rules, "block drop out quick inet6 from any to any");
    rules
}

/// Fail-closed rules used while no tunnel route is installed. Underlay and
/// LAN exceptions stay reachable so the Mesh session can recover, but public
/// traffic and the previously applied exit DNS are dropped.
fn render_blocked_rules(journal: &ExitJournal) -> String {
    let mut rules = String::new();
    // Anchor-local rules must allow both loopback directions explicitly.
    // A stateful pass sees local TCP twice and can strand its handshake.
    let _ = writeln!(rules, "pass quick on lo0 all flags any no state");
    let dns: Vec<RoutePrefix> = journal
        .dns_applied
        .iter()
        .filter_map(|server| {
            server.parse::<Ipv4Addr>().ok().map(|address| RoutePrefix {
                address: IpAddr::V4(address),
                prefix_len: 32,
            })
        })
        .collect();
    if !dns.is_empty() {
        let _ = writeln!(
            rules,
            "block drop out quick inet from any to {}",
            pf_prefixes(dns.into_iter())
        );
    }
    let except = pf_prefixes(journal.exclude_routes.iter().cloned().chain([
        RoutePrefix {
            address: IpAddr::V4(Ipv4Addr::new(127, 0, 0, 0)),
            prefix_len: 8,
        },
        RoutePrefix {
            address: IpAddr::V4(Ipv4Addr::new(224, 0, 0, 0)),
            prefix_len: 4,
        },
        RoutePrefix {
            address: IpAddr::V4(Ipv4Addr::BROADCAST),
            prefix_len: 32,
        },
    ]));
    let _ = writeln!(
        rules,
        "pass out quick inet from any to {except} flags any no state"
    );
    let _ = writeln!(rules, "block drop out quick inet from any to any");
    let _ = writeln!(
        rules,
        "pass out quick inet6 from any to {{ fe80::/10, ff00::/8 }} flags any no state"
    );
    let _ = writeln!(rules, "block drop out quick inet6 from any to any");
    rules
}

fn scope_targets(scope: &RouteScope) -> String {
    if scope.full_ipv4 {
        return "any".to_owned();
    }
    let prefixes: Vec<String> = scope
        .prefixes
        .iter()
        .filter(|prefix| prefix.address.is_ipv4() && prefix.prefix_len > 0)
        .map(|prefix| format!("{}/{}", prefix.address, prefix.prefix_len))
        .collect();
    match prefixes.len() {
        0 => "any".to_owned(),
        1 => prefixes[0].clone(),
        _ => format!("{{ {} }}", prefixes.join(", ")),
    }
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Run a fixed read-only diagnostic command. Failure is returned as evidence
/// text, never as a reason to fail the caller's request.
fn run_text(program: &str, args: &[&str]) -> String {
    match Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
    {
        Ok(output) => {
            let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
            let stderr = String::from_utf8_lossy(&output.stderr);
            if !stderr.trim().is_empty() {
                if !text.is_empty() && !text.ends_with('\n') {
                    text.push('\n');
                }
                text.push_str(&stderr);
            }
            if output.status.success() {
                text
            } else {
                format!(
                    "BLOCKED: {program} exited {}: {}",
                    output.status.code().unwrap_or(-1),
                    text.trim()
                )
            }
        }
        Err(error) => format!("BLOCKED: {program}: {error}"),
    }
}

fn io_error(error: std::io::Error) -> MeshError {
    MeshError::with_context(ErrorCode::PlatformIo, error.to_string())
}

fn run(program: &str, args: &[String], code: ErrorCode) -> Result<CommandOutput, MeshError> {
    let output = Command::new(program)
        .args(args)
        .env("LC_ALL", "C")
        .stdin(Stdio::null())
        .output()
        .map_err(io_error)?;
    Ok(CommandOutput {
        status: output.status.code().unwrap_or(-1),
        stdout: String::from_utf8_lossy(&output.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&output.stderr).into_owned(),
        code,
    })
}

struct CommandOutput {
    status: i32,
    stdout: String,
    stderr: String,
    code: ErrorCode,
}

impl CommandOutput {
    fn checked(self, context: &str) -> Result<String, MeshError> {
        if self.status != 0 {
            return Err(MeshError::with_context(
                self.code,
                format!("{context} failed ({}): {}", self.status, self.stderr.trim()),
            ));
        }
        Ok(self.stdout)
    }
}

const SYSCTL: &str = "/usr/sbin/sysctl";
const PFCTL: &str = "/sbin/pfctl";
const ROUTE: &str = "/sbin/route";
const NETWORKSETUP: &str = "/usr/sbin/networksetup";
const IFCONFIG: &str = "/sbin/ifconfig";
const SCUTIL: &str = "/usr/sbin/scutil";

/// PF can be disabled outside MeshVia (reboot, another VPN, a manual
/// `pfctl -d`). In that state the helper's old enable token is already
/// satisfied: there is no kill switch to remove. Treating this as a fatal
/// rollback error is what leaves a stale blocked journal after a reboot.
fn pf_already_disabled(stderr: &str) -> bool {
    stderr.contains("pf not enabled")
        || stderr.contains("No ALTQ support")
        || stderr.contains("ALTQ related functions disabled")
}

#[cfg(test)]
type RouteTestRunner =
    Arc<dyn Fn(&[String], ErrorCode) -> Result<CommandOutput, MeshError> + Send + Sync>;

pub struct RealExitSystem {
    #[cfg(test)]
    route_test_runner: Option<RouteTestRunner>,
    journal: PathBuf,
    log: PathBuf,
}

impl RealExitSystem {
    pub fn new(journal: PathBuf, log: PathBuf) -> Self {
        Self {
            journal,
            log,
            #[cfg(test)]
            route_test_runner: None,
        }
    }

    fn run_route(&self, args: &[String], code: ErrorCode) -> Result<CommandOutput, MeshError> {
        #[cfg(test)]
        if let Some(runner) = &self.route_test_runner {
            return runner(args, code);
        }
        run(ROUTE, args, code)
    }

    fn managed_recovery_available(&self) -> Result<bool, MeshError> {
        use std::os::unix::fs::MetadataExt;
        if self.journal != Path::new(PERSISTENT_EXIT_JOURNAL) {
            return Ok(false);
        }
        let metadata = match std::fs::symlink_metadata(HELPER_SERVICE_PLIST) {
            Ok(metadata) => metadata,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(error) => return Err(io_error(error)),
        };
        if !metadata.is_file()
            || metadata.uid() != 0
            || metadata.mode() & 0o022 != 0
            || metadata.len() > 65_536
        {
            return Err(MeshError::with_context(
                ErrorCode::ControlUnauthorized,
                "the local recovery service configuration is not a bounded root-owned regular file",
            ));
        }
        let manifest = run(
            "/usr/bin/plutil",
            &[
                "-convert".into(),
                "json".into(),
                "-o".into(),
                "-".into(),
                HELPER_SERVICE_PLIST.into(),
            ],
            ErrorCode::PlatformIo,
        )?
        .checked("inspect local recovery service configuration")?;
        let service: serde_json::Value = serde_json::from_str(&manifest).map_err(|error| {
            MeshError::with_context(ErrorCode::InvalidConfiguration, error.to_string())
        })?;
        let running = run(
            "/bin/launchctl",
            &["print".into(), format!("system/{HELPER_SERVICE_LABEL}")],
            ErrorCode::PlatformIo,
        )?
        .checked("inspect running local recovery service")?;
        let service_pid = running.lines().find_map(|line| {
            line.trim()
                .strip_prefix("pid = ")
                .and_then(|value| value.parse::<u32>().ok())
        });
        let executable = std::env::current_exe().map_err(io_error)?;
        Ok(managed_recovery_matches(
            &self.journal,
            &executable,
            &service,
            service_pid,
            std::process::id(),
        ))
    }

    fn observe_default_route(&self) -> Result<Option<DefaultRoute>, MeshError> {
        let output = run(
            ROUTE,
            &["-n".into(), "get".into(), "default".into()],
            ErrorCode::PlatformIo,
        )?;
        if output.status != 0 {
            return Ok(None);
        }
        let gateway = parse_route_field(&output.stdout, "gateway:")
            .and_then(|value| value.parse::<Ipv4Addr>().ok());
        let interface = parse_route_field(&output.stdout, "interface:");
        Ok(match (gateway, interface) {
            (Some(gateway), Some(interface)) => Some(DefaultRoute { gateway, interface }),
            _ => None,
        })
    }

    fn route_probe(prefix: &RoutePrefix) -> IpAddr {
        if prefix.prefix_len == 32 {
            return prefix.address;
        }
        match prefix.address {
            IpAddr::V4(address) => {
                let base = u32::from(address);
                let host = base.saturating_add(0x0001_0203);
                IpAddr::V4(Ipv4Addr::from(host))
            }
            IpAddr::V6(_) => prefix.address,
        }
    }

    fn observe_route_interface(&self, address: IpAddr) -> Result<Option<String>, MeshError> {
        let family = if address.is_ipv6() { "-inet6" } else { "-inet" };
        let output = self.run_route(
            &[
                "-n".into(),
                "get".into(),
                family.into(),
                "-host".into(),
                address.to_string(),
            ],
            ErrorCode::PlatformIo,
        )?;
        if output.status != 0 {
            return Ok(None);
        }
        Ok(parse_route_field(&output.stdout, "interface:"))
    }

    fn observe_route_gateway(&self, address: IpAddr) -> Result<Option<String>, MeshError> {
        let family = if address.is_ipv6() { "-inet6" } else { "-inet" };
        let output = self.run_route(
            &[
                "-n".into(),
                "get".into(),
                family.into(),
                "-host".into(),
                address.to_string(),
            ],
            ErrorCode::PlatformIo,
        )?;
        if output.status != 0 {
            return Ok(None);
        }
        Ok(parse_route_field(&output.stdout, "gateway:"))
    }

    fn observe_route_destination(&self, address: IpAddr) -> Result<Option<String>, MeshError> {
        let family = if address.is_ipv6() { "-inet6" } else { "-inet" };
        let output = self.run_route(
            &[
                "-n".into(),
                "get".into(),
                family.into(),
                "-host".into(),
                address.to_string(),
            ],
            ErrorCode::PlatformIo,
        )?;
        if output.status != 0 {
            return Ok(None);
        }
        Ok(parse_route_field(&output.stdout, "destination:"))
    }

    pub fn read_journal_at(path: &Path) -> Result<Option<ExitJournal>, MeshError> {
        match std::fs::read(path) {
            Ok(bytes) => {
                let journal = serde_json::from_slice(&bytes).map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::RouteRevertFailed,
                        format!("exit journal {} is corrupt: {error}", path.display()),
                    )
                })?;
                Ok(Some(journal))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(io_error(error)),
        }
    }

    fn append_event(&self, event: &serde_json::Value) {
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.log)
        {
            let mut line = serde_json::to_vec(event).unwrap_or_default();
            line.push(b'\n');
            let _ = file.write_all(&line);
        }
    }

    fn discover_egresses(&self) -> Result<Vec<PhysicalEgress>, MeshError> {
        let ports = run(
            NETWORKSETUP,
            &["-listallhardwareports".to_owned()],
            ErrorCode::PlatformIo,
        )?
        .checked("networksetup -listallhardwareports")?;
        let kinds = parse_hardware_ports(&ports);
        let primary = run(
            ROUTE,
            &["-n".into(), "get".into(), "default".into()],
            ErrorCode::PlatformIo,
        )
        .ok()
        .and_then(|output| parse_route_field(&output.stdout, "interface:"));
        let mut egresses = Vec::new();
        for (name, kind) in kinds {
            let Ok(ifconfig) = run(IFCONFIG, std::slice::from_ref(&name), ErrorCode::PlatformIo)
            else {
                continue;
            };
            let ipv4 = parse_ifconfig_ipv4(&ifconfig.stdout);
            let gateway = run(
                ROUTE,
                &[
                    "-n".into(),
                    "get".into(),
                    "-ifscope".into(),
                    name.clone(),
                    "default".into(),
                ],
                ErrorCode::PlatformIo,
            )
            .ok()
            .and_then(|output| {
                let interface = parse_route_field(&output.stdout, "interface:")?;
                (interface == name)
                    .then(|| parse_route_field(&output.stdout, "gateway:"))
                    .flatten()
                    .and_then(|value| value.parse::<Ipv4Addr>().ok())
            });
            egresses.push(PhysicalEgress {
                name: name.clone(),
                kind,
                ipv4,
                gateway,
                primary: primary.as_deref() == Some(name.as_str()),
            });
        }
        Ok(egresses)
    }
}

impl ExitSystem for RealExitSystem {
    fn now_ms(&self) -> u64 {
        now_ms()
    }

    fn forwarding(&self) -> Result<bool, MeshError> {
        let output = run(
            SYSCTL,
            &["-n".to_owned(), "net.inet.ip.forwarding".to_owned()],
            ErrorCode::PlatformIo,
        )?
        .checked("sysctl net.inet.ip.forwarding")?;
        Ok(output.trim() == "1")
    }

    fn set_forwarding(&self, enabled: bool) -> Result<(), MeshError> {
        let value = if enabled { "1" } else { "0" };
        run(
            SYSCTL,
            &["-w".to_owned(), format!("net.inet.ip.forwarding={value}")],
            ErrorCode::PlatformIo,
        )?
        .checked("sysctl -w net.inet.ip.forwarding")?;
        Ok(())
    }

    fn physical_egresses(&self) -> Result<Vec<PhysicalEgress>, MeshError> {
        self.discover_egresses()
    }

    fn pf_available(&self) -> bool {
        run(
            PFCTL,
            &["-s".to_owned(), "info".to_owned()],
            ErrorCode::PlatformIo,
        )
        .map(|output| output.status == 0)
        .unwrap_or(false)
    }

    fn pf_enable(&self) -> Result<u64, MeshError> {
        let output = run(PFCTL, &["-E".to_owned()], ErrorCode::PlatformIo)?;
        // macOS writes the enable token to stderr, not stdout. A missing token
        // is a failure: releasing an unknown reference could affect other PF
        // users.
        let combined = format!("{}\n{}", output.stdout, output.stderr);
        let token = combined
            .lines()
            .find_map(|line| {
                let line = line.trim();
                let rest = line.strip_prefix("Token")?;
                rest.trim_start_matches(|c: char| c.is_whitespace() || c == ':')
                    .trim()
                    .parse::<u64>()
                    .ok()
            })
            .ok_or_else(|| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("pfctl -E did not return a token: {}", combined.trim()),
                )
            })?;
        Ok(token)
    }

    fn pf_disable(&self, token: u64) -> Result<(), MeshError> {
        let output = run(
            PFCTL,
            &["-X".to_owned(), token.to_string()],
            ErrorCode::PlatformIo,
        )?;
        if output.status != 0 && pf_already_disabled(&output.stderr) {
            return Ok(());
        }
        output.checked("pfctl -X")?;
        Ok(())
    }

    fn pf_load(&self, anchor: &str, rules: &str) -> Result<(), MeshError> {
        use std::io::Write;
        let mut child = Command::new(PFCTL)
            .args(["-a", anchor, "-f", "-"])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(io_error)?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(rules.as_bytes()).map_err(io_error)?;
        }
        let output = child.wait_with_output().map_err(io_error)?;
        if !output.status.success() {
            return Err(MeshError::with_context(
                ErrorCode::RouteApplyFailed,
                format!(
                    "pfctl anchor {anchor} load failed ({}): {}",
                    output.status.code().unwrap_or(-1),
                    String::from_utf8_lossy(&output.stderr).trim()
                ),
            ));
        }
        Ok(())
    }

    fn pf_flush(&self, anchor: &str) -> Result<(), MeshError> {
        let output = run(
            PFCTL,
            &[
                "-a".to_owned(),
                anchor.to_owned(),
                "-F".to_owned(),
                "all".to_owned(),
            ],
            ErrorCode::RouteRevertFailed,
        )?;
        // Flushing an anchor that was never created, whose PF instance was
        // reset, or whose PF is already disabled is not an ownership
        // violation.
        if output.status != 0
            && !pf_already_disabled(&output.stderr)
            && !output.stderr.contains("does not exist")
            && !output.stderr.contains("No such")
        {
            return Err(MeshError::with_context(
                ErrorCode::RouteRevertFailed,
                format!("pfctl anchor flush failed: {}", output.stderr.trim()),
            ));
        }
        Ok(())
    }

    fn add_route(&self, ifname: &str, route: &RoutePrefix) -> Result<(), MeshError> {
        let destination = format!("{}/{}", route.address, route.prefix_len);
        run(
            ROUTE,
            &[
                "-n".to_owned(),
                "add".to_owned(),
                "-ifscope".to_owned(),
                ifname.to_owned(),
                "-net".to_owned(),
                destination,
                "-interface".to_owned(),
                ifname.to_owned(),
            ],
            ErrorCode::RouteApplyFailed,
        )?
        .checked("route add -ifscope")?;
        if !self.route_points_to(ifname, route)? {
            let _ = run(
                ROUTE,
                &[
                    "-n".to_owned(),
                    "delete".to_owned(),
                    "-net".to_owned(),
                    format!("{}/{}", route.address, route.prefix_len),
                ],
                ErrorCode::RouteRevertFailed,
            );
            return Err(MeshError::with_context(
                ErrorCode::RouteApplyFailed,
                format!("route {} did not resolve to {ifname}", route.address),
            ));
        }
        Ok(())
    }

    fn remove_route(&self, ifname: &str, route: &RoutePrefix) -> Result<(), MeshError> {
        if !self.route_points_to(ifname, route)? {
            return Ok(());
        }
        let destination = format!("{}/{}", route.address, route.prefix_len);
        let output = run(
            ROUTE,
            &[
                "-n".to_owned(),
                "delete".to_owned(),
                "-ifscope".to_owned(),
                ifname.to_owned(),
                "-net".to_owned(),
                destination.clone(),
                "-interface".to_owned(),
                ifname.to_owned(),
            ],
            ErrorCode::RouteRevertFailed,
        )?;
        if output.status == 0 {
            return Ok(());
        }
        // Some macOS versions reject `-interface` on delete. Only fall back
        // when the route still points at our interface; never delete someone
        // else's route.
        if !self.route_points_to(ifname, route)? {
            return Ok(());
        }
        run(
            ROUTE,
            &[
                "-n".to_owned(),
                "delete".to_owned(),
                "-ifscope".to_owned(),
                ifname.to_owned(),
                "-net".to_owned(),
                destination,
            ],
            ErrorCode::RouteRevertFailed,
        )?
        .checked("route delete -ifscope")?;
        Ok(())
    }

    fn route_points_to(&self, ifname: &str, route: &RoutePrefix) -> Result<bool, MeshError> {
        // Scoped test routes are invisible to an unscoped lookup. Query the
        // exact interface scope first, then fall back to the plain lookup.
        for scoped in [true, false] {
            let mut args = vec!["-n".to_owned(), "get".to_owned()];
            if scoped {
                args.push("-ifscope".to_owned());
                args.push(ifname.to_owned());
            }
            args.push("-host".to_owned());
            args.push(route.address.to_string());
            let output = self.run_route(&args, ErrorCode::PlatformIo)?;
            if output.status != 0 {
                continue;
            }
            let matches = parse_route_field(&output.stdout, "interface:")
                .map(|interface| interface == ifname)
                .unwrap_or(false);
            if matches {
                return Ok(true);
            }
            if scoped {
                // The scoped entry exists but belongs to another interface.
                let flags = parse_route_field(&output.stdout, "flags:").unwrap_or_default();
                if flags.contains("IFSCOPE") {
                    return Ok(false);
                }
            }
        }
        Ok(false)
    }

    fn default_route(&self) -> Result<Option<DefaultRoute>, MeshError> {
        self.observe_default_route()
    }

    fn full_tunnel_guard(&self) -> Result<(), MeshError> {
        let table = run(
            "/usr/sbin/netstat",
            &["-rn".to_owned(), "-f".to_owned(), "inet".to_owned()],
            ErrorCode::PlatformIo,
        )?
        .checked("inspect existing full-tunnel routes")?;
        reject_existing_full_tunnel_routes(&table)?;
        if self.journal != Path::new(PERSISTENT_EXIT_JOURNAL) {
            return full_tunnel_recovery_guard(now_ms(), false, None, &self.journal);
        }
        let managed = self.managed_recovery_available()?;
        let deadline = match std::fs::read_to_string(EXIT_DEADMAN_DEADLINE) {
            Ok(text) => Some(text),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
            Err(error) => return Err(io_error(error)),
        };
        full_tunnel_recovery_guard(now_ms(), managed, deadline.as_deref(), &self.journal)
    }

    fn add_route_via(
        &self,
        ifname: &str,
        gateway: Ipv4Addr,
        route: &RoutePrefix,
    ) -> Result<(), MeshError> {
        let probe = RealExitSystem::route_probe(route);
        if let Some(destination) = self.observe_route_destination(probe)? {
            if destination != "default" {
                let family = if probe.is_ipv6() { "-inet6" } else { "-inet" };
                let observed = self.run_route(
                    &[
                        "-n".into(),
                        "get".into(),
                        family.into(),
                        "-host".into(),
                        probe.to_string(),
                    ],
                    ErrorCode::PlatformIo,
                )?;
                let flags = parse_route_field(&observed.stdout, "flags:").unwrap_or_default();
                let interface = parse_route_field(&observed.stdout, "interface:");
                // A cache entry cloned from the physical default is not an
                // independent exception: installing the full tunnel can discard
                // it. Keep explicit routes and other management underlays.
                let inherited_default =
                    flags.contains("WASCLONED") && interface.as_deref() == Some(ifname);
                if observed.status == 0 && !inherited_default {
                    return Ok(());
                }
            }
        }
        let destination = format!("{}/{}", route.address, route.prefix_len);
        let host = route.prefix_len == 32;
        let mut args = vec!["-n".to_owned(), "add".to_owned()];
        args.push(if host { "-host" } else { "-net" }.to_owned());
        args.push(destination);
        args.push(gateway.to_string());
        self.run_route(&args, ErrorCode::RouteApplyFailed)?
            .checked("route add via gateway")?;
        if self.observe_route_gateway(probe)?.as_deref() != Some(&gateway.to_string()) {
            let _ = self.remove_route_via(ifname, gateway, route);
            return Err(MeshError::with_context(
                ErrorCode::RouteApplyFailed,
                format!("route {} did not resolve through {gateway}", route.address),
            ));
        }
        Ok(())
    }

    fn remove_route_via(
        &self,
        _ifname: &str,
        gateway: Ipv4Addr,
        route: &RoutePrefix,
    ) -> Result<(), MeshError> {
        let probe = RealExitSystem::route_probe(route);
        if self.observe_route_gateway(probe)?.as_deref() != Some(&gateway.to_string()) {
            return Ok(());
        }
        let destination = format!("{}/{}", route.address, route.prefix_len);
        let host = route.prefix_len == 32;
        let mut args = vec!["-n".to_owned(), "delete".to_owned()];
        args.push(if host { "-host" } else { "-net" }.to_owned());
        args.push(destination);
        let output = self.run_route(&args, ErrorCode::RouteRevertFailed)?;
        if output.status == 0
            || output.stderr.contains("not in table")
            || output.stderr.contains("No such")
        {
            return Ok(());
        }
        Err(MeshError::with_context(
            ErrorCode::RouteRevertFailed,
            format!("route delete failed: {}", output.stderr.trim()),
        ))
    }

    fn add_global_route(&self, ifname: &str, route: &RoutePrefix) -> Result<(), MeshError> {
        let destination = format!("{}/{}", route.address, route.prefix_len);
        run(
            ROUTE,
            &[
                "-n".to_owned(),
                "add".to_owned(),
                "-net".to_owned(),
                destination.clone(),
                "-interface".to_owned(),
                ifname.to_owned(),
            ],
            ErrorCode::RouteApplyFailed,
        )?
        .checked("route add full tunnel")?;
        let probe = RealExitSystem::route_probe(route);
        if self.observe_route_interface(probe)?.as_deref() != Some(ifname) {
            let _ = run(
                ROUTE,
                &[
                    "-n".to_owned(),
                    "delete".to_owned(),
                    "-net".to_owned(),
                    destination,
                ],
                ErrorCode::RouteRevertFailed,
            );
            return Err(MeshError::with_context(
                ErrorCode::RouteApplyFailed,
                format!(
                    "full-tunnel route {} did not resolve to {ifname}",
                    route.address
                ),
            ));
        }
        Ok(())
    }

    fn remove_global_route(&self, ifname: &str, route: &RoutePrefix) -> Result<(), MeshError> {
        let probe = RealExitSystem::route_probe(route);
        if self.observe_route_interface(probe)?.as_deref() != Some(ifname) {
            return Ok(());
        }
        let destination = format!("{}/{}", route.address, route.prefix_len);
        let output = run(
            ROUTE,
            &[
                "-n".to_owned(),
                "delete".to_owned(),
                "-net".to_owned(),
                destination,
            ],
            ErrorCode::RouteRevertFailed,
        )?;
        if output.status == 0
            || output.stderr.contains("not in table")
            || output.stderr.contains("No such")
        {
            return Ok(());
        }
        Err(MeshError::with_context(
            ErrorCode::RouteRevertFailed,
            format!("full-tunnel route delete failed: {}", output.stderr.trim()),
        ))
    }

    fn add_blackhole_v6(&self, prefix: &RoutePrefix) -> Result<(), MeshError> {
        let destination = format!("{}/{}", prefix.address, prefix.prefix_len);
        let output = run(
            ROUTE,
            &[
                "-n".to_owned(),
                "add".to_owned(),
                "-inet6".to_owned(),
                "-blackhole".to_owned(),
                "-net".to_owned(),
                destination,
                "::1".to_owned(),
            ],
            ErrorCode::RouteApplyFailed,
        )?;
        if output.status == 0 || output.stderr.contains("File exists") {
            return Ok(());
        }
        Err(MeshError::with_context(
            ErrorCode::RouteApplyFailed,
            format!("IPv6 blackhole add failed: {}", output.stderr.trim()),
        ))
    }

    fn remove_blackhole_v6(&self, prefix: &RoutePrefix) -> Result<(), MeshError> {
        let destination = format!("{}/{}", prefix.address, prefix.prefix_len);
        let output = run(
            ROUTE,
            &[
                "-n".to_owned(),
                "delete".to_owned(),
                "-inet6".to_owned(),
                "-net".to_owned(),
                destination,
            ],
            ErrorCode::RouteRevertFailed,
        )?;
        if output.status == 0
            || output.stderr.contains("not in table")
            || output.stderr.contains("No such")
        {
            return Ok(());
        }
        Err(MeshError::with_context(
            ErrorCode::RouteRevertFailed,
            format!("IPv6 blackhole delete failed: {}", output.stderr.trim()),
        ))
    }

    fn dns_config(&self, ifname: &str) -> Result<Option<DnsConfig>, MeshError> {
        let ports = run(
            NETWORKSETUP,
            &["-listnetworkserviceorder".to_owned()],
            ErrorCode::PlatformIo,
        )?
        .checked("networksetup -listnetworkserviceorder")?;
        let service = match parse_network_service(&ports, ifname) {
            Some(service) => service,
            None => return Ok(None),
        };
        let output = run(
            NETWORKSETUP,
            &["-getdnsservers".to_owned(), service.clone()],
            ErrorCode::PlatformIo,
        )?
        .checked("networksetup -getdnsservers")?;
        let servers: Vec<String> = output
            .lines()
            .map(str::trim)
            .filter(|line| {
                !line.is_empty()
                    && !line.starts_with("There aren't any DNS Servers")
                    && line.parse::<IpAddr>().is_ok()
            })
            .map(ToOwned::to_owned)
            .collect();
        let effective = if servers.is_empty() {
            // DHCP-provided DNS does not appear in networksetup. Read the
            // resolver the system actually uses so a provider can advertise
            // the same path.
            let scutil = run(SCUTIL, &["--dns".to_owned()], ErrorCode::PlatformIo)?
                .checked("scutil --dns")?;
            parse_scutil_dns(&scutil, ifname)
        } else {
            servers.clone()
        };
        Ok(Some(DnsConfig {
            service,
            servers,
            effective,
        }))
    }

    fn set_dns(&self, service: &str, servers: &[String]) -> Result<(), MeshError> {
        let mut args = vec!["-setdnsservers".to_owned(), service.to_owned()];
        if servers.is_empty() {
            args.push("Empty".to_owned());
        } else {
            args.extend(servers.iter().cloned());
        }
        run(NETWORKSETUP, &args, ErrorCode::DnsApplyFailed)?
            .checked("networksetup -setdnsservers")?;
        // Best-effort cache flush; a failure here does not invalidate the
        // server setting, which is the state that rollback owns.
        let _ = run(
            "/usr/bin/dscacheutil",
            &["-flushcache".to_owned()],
            ErrorCode::DnsApplyFailed,
        );
        let _ = run(
            "/usr/bin/killall",
            &["-HUP".to_owned(), "mDNSResponder".to_owned()],
            ErrorCode::DnsApplyFailed,
        );
        Ok(())
    }

    fn read_journal(&self) -> Result<Option<ExitJournal>, MeshError> {
        Self::read_journal_at(&self.journal)
    }

    fn write_journal(&self, journal: &ExitJournal) -> Result<(), MeshError> {
        if let Some(parent) = self.journal.parent() {
            std::fs::create_dir_all(parent).map_err(io_error)?;
        }
        let data = serde_json::to_vec(journal).map_err(|error| {
            MeshError::with_context(ErrorCode::InternalError, error.to_string())
        })?;
        let temp = self.journal.with_extension("json.tmp");
        std::fs::write(&temp, &data).map_err(io_error)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temp, std::fs::Permissions::from_mode(0o600))
                .map_err(io_error)?;
        }
        std::fs::rename(&temp, &self.journal).map_err(io_error)?;
        Ok(())
    }

    fn remove_journal(&self) -> Result<(), MeshError> {
        match std::fs::remove_file(&self.journal) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(io_error(error)),
        }
    }

    fn log_event(&self, event: &serde_json::Value) {
        self.append_event(event);
    }
    fn forwarding_v6(&self) -> Option<bool> {
        let output = Command::new(SYSCTL)
            .args(["-n", "net.inet6.ip6.forwarding"])
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()
            .ok()?;
        if !output.status.success() {
            return None;
        }
        match String::from_utf8_lossy(&output.stdout).trim() {
            "0" => Some(false),
            "1" => Some(true),
            _ => None,
        }
    }
    fn pf_diagnostics(&self, anchor: &str) -> (String, String, String, String) {
        (
            run_text(PFCTL, &["-s", "info"]),
            run_text(PFCTL, &["-a", anchor, "-s", "rules"]),
            run_text(PFCTL, &["-a", anchor, "-s", "nat"]),
            run_text(PFCTL, &["-a", anchor, "-s", "state"]),
        )
    }
    fn route_table(&self) -> String {
        run_text("/usr/sbin/netstat", &["-rn", "-f", "inet"])
    }
    fn interface_dump(&self, ifname: &str) -> String {
        // The name comes from the helper's own activation record, but keep a
        // strict shape so a corrupted journal cannot turn this into an
        // arbitrary-argument command.
        let valid = ifname.starts_with("utun")
            && ifname.len() <= 16
            && ifname
                .chars()
                .all(|character| character.is_ascii_alphanumeric());
        if !valid {
            return "BLOCKED: invalid tunnel interface name".to_owned();
        }
        run_text(IFCONFIG, &[ifname])
    }
}

/// Map a device (`en5`) to the network service name used by `networksetup`.
/// The output groups a numbered service line with its `(Hardware Port: ...,
/// Device: ...)` detail; a disabled service still maps its device.
pub fn parse_network_service(text: &str, ifname: &str) -> Option<String> {
    let mut service: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix('(') {
            if let Some(close) = rest.find(')') {
                if rest[..close]
                    .trim()
                    .chars()
                    .all(|character| character.is_ascii_digit())
                {
                    service = Some(rest[close + 1..].trim().to_owned());
                    continue;
                }
            }
        }
        if let Some(device) = trimmed
            .strip_prefix('(')
            .and_then(|value| value.strip_suffix(')'))
            .and_then(|value| value.split(", Device: ").nth(1))
        {
            if device.trim() == ifname {
                return service.filter(|name| !name.is_empty());
            }
        }
    }
    None
}

/// Extract the effective resolver list for one interface from `scutil --dns`.
/// Loopback and Tailscale MagicDNS are excluded: forwarding them to a consumer
/// would point that consumer at its own loopback or an unrelated overlay.
pub fn parse_scutil_dns(text: &str, ifname: &str) -> Vec<String> {
    let mut result: Option<Vec<String>> = None;
    let mut servers: Vec<String> = Vec::new();
    let mut interface: Option<String> = None;
    let flush = |servers: &mut Vec<String>,
                 interface: &mut Option<String>,
                 result: &mut Option<Vec<String>>| {
        if result.is_none() && interface.as_deref() == Some(ifname) && !servers.is_empty() {
            *result = Some(servers.clone());
        }
        servers.clear();
        *interface = None;
    };
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("resolver #") {
            flush(&mut servers, &mut interface, &mut result);
            continue;
        }
        if trimmed.is_empty() {
            flush(&mut servers, &mut interface, &mut result);
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("nameserver[") {
            if let Some(value) = rest.split(':').nth(1) {
                let value = value.trim();
                if let Ok(address) = value.parse::<IpAddr>() {
                    let excluded = address.is_loopback()
                        || address.is_unspecified()
                        || address.is_multicast()
                        || matches!(address, IpAddr::V4(v4) if v4 == Ipv4Addr::new(100, 100, 100, 100));
                    if !excluded && !servers.iter().any(|server| server == value) {
                        servers.push(value.to_owned());
                    }
                }
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("if_index") {
            if let Some(open) = rest.find('(') {
                if let Some(close) = rest[open + 1..].find(')') {
                    interface = Some(rest[open + 1..open + 1 + close].trim().to_owned());
                }
            }
        }
    }
    flush(&mut servers, &mut interface, &mut result);
    result.unwrap_or_default()
}

pub fn parse_hardware_ports(text: &str) -> Vec<(String, String)> {
    let mut result = Vec::new();
    let mut port: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(value) = trimmed.strip_prefix("Hardware Port:") {
            port = Some(value.trim().to_owned());
        } else if let Some(value) = trimmed.strip_prefix("Device:") {
            if let Some(port) = port.take() {
                let name = value.trim().to_owned();
                if is_physical_interface_name(&name) {
                    result.push((name, port));
                }
            }
        }
    }
    result
}

fn is_physical_interface_name(name: &str) -> bool {
    !(name.starts_with("utun")
        || name.starts_with("lo")
        || name.starts_with("gif")
        || name.starts_with("stf")
        || name.starts_with("bridge")
        || name.starts_with("ap")
        || name.starts_with("awdl")
        || name.starts_with("llw")
        || name.starts_with("anpi")
        || name.starts_with("pktap"))
}

fn parse_ifconfig_ipv4(text: &str) -> Option<Ipv4Addr> {
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("inet ") {
            let value = rest.split_whitespace().next()?;
            if let Ok(address) = value.parse::<Ipv4Addr>() {
                return Some(address);
            }
        }
    }
    None
}

fn parse_route_field(text: &str, field: &str) -> Option<String> {
    text.lines().find_map(|line| {
        let line = line.trim();
        let rest = line.strip_prefix(field)?;
        let value = rest.trim();
        (!value.is_empty()).then(|| value.to_owned())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use ed25519_dalek::SigningKey;
    use meshvia_connect::identity::DeviceId;
    use meshvia_gateway::exit_node::EgressKind;
    use meshvia_types::NetworkId;
    use std::sync::Mutex;

    fn network() -> NetworkId {
        NetworkId::from_hex(&hex::encode([0x11u8; 16])).unwrap()
    }

    fn device(seed: u8) -> DeviceId {
        DeviceId::parse(&hex::encode([seed; 32])).unwrap()
    }

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn grant_body(
        provider: DeviceId,
        consumer: DeviceId,
        prefixes: Vec<RoutePrefix>,
    ) -> ExitNodeGrantBody {
        ExitNodeGrantBody {
            network_id: network(),
            exit_node_device_id: provider,
            grantee_device_id: consumer,
            grant_id: "grant-p1c-test".to_owned(),
            application_id: "app-p1c-test".to_owned(),
            generation: 1,
            grant_generation: 1,
            route_scope: RouteScope {
                full_ipv4: false,
                full_ipv6: false,
                prefixes,
            },
            egress: EgressKind::SystemDefault,
            dns_servers: Vec::new(),
            consumer_ipv4: Some("10.213.77.252".parse().unwrap()),
            consumer_ipv6: None,
            allow_tcp: true,
            allow_udp: true,
            allow_icmp: true,
        }
    }

    fn signed_string(body: ExitNodeGrantBody, key: &SigningKey) -> String {
        let signed = SignedByController::sign(body, EXIT_NODE_GRANT_KIND, 60_000, key).unwrap();
        serde_json::to_string(&signed).unwrap()
    }

    fn bindings() -> TunnelBinding {
        TunnelBinding {
            ifname: "utun-test".to_owned(),
            ipv4: "10.213.77.252".parse().unwrap(),
        }
    }

    fn make_request(
        role: ExitRole,
        grant: String,
        routes: Vec<RoutePrefix>,
    ) -> ExitActivateRequest {
        ExitActivateRequest {
            version: EXIT_IPC_VERSION,
            role,
            grant,
            network_id: network().to_hex(),
            exit_node_device_id: device(1).to_hex(),
            consumer_device_id: device(2).to_hex(),
            tunnel_ifname: "utun-test".to_owned(),
            egress_interface: None,
            routes,
            full_tunnel: false,
            exclude_routes: Vec::new(),
            block_ipv6: false,
        }
    }

    fn make_renew_request(role: ExitRole, grant: String) -> ExitRenewRequest {
        ExitRenewRequest {
            version: EXIT_IPC_VERSION,
            role,
            grant,
            network_id: network().to_hex(),
            exit_node_device_id: device(1).to_hex(),
            consumer_device_id: device(2).to_hex(),
            tunnel_ifname: "utun-test".to_owned(),
        }
    }

    fn signed_grant(
        body: ExitNodeGrantBody,
        key: &SigningKey,
        ttl_ms: u64,
    ) -> SignedByController<ExitNodeGrantBody> {
        SignedByController::sign(body, EXIT_NODE_GRANT_KIND, ttl_ms, key).unwrap()
    }

    #[derive(Default)]
    struct FakeSystem {
        forwarding: Mutex<bool>,
        egresses: Mutex<Vec<PhysicalEgress>>,
        pf: Mutex<bool>,
        pf_token: Mutex<Option<u64>>,
        rules: Mutex<Option<String>>,
        routes: Mutex<Vec<(String, RoutePrefix)>>,
        via_routes: Mutex<Vec<(String, Ipv4Addr, RoutePrefix)>>,
        global_routes: Mutex<Vec<(String, RoutePrefix)>>,
        blackholes: Mutex<Vec<RoutePrefix>>,
        default_route: Mutex<Option<DefaultRoute>>,
        dns: Mutex<Option<DnsConfig>>,
        dns_sets: Mutex<Vec<(String, Vec<String>)>>,
        journal: Mutex<Option<ExitJournal>>,
        fail: Mutex<Option<&'static str>>,
        calls: Mutex<Vec<String>>,
        events: Mutex<Vec<serde_json::Value>>,
    }

    impl FakeSystem {
        fn new(forwarding: bool) -> Self {
            Self {
                forwarding: Mutex::new(forwarding),
                egresses: Mutex::new(vec![PhysicalEgress {
                    name: "en5".to_owned(),
                    kind: "Ethernet".to_owned(),
                    ipv4: Some("172.20.54.137".parse().unwrap()),
                    gateway: Some("172.20.54.1".parse().unwrap()),
                    primary: true,
                }]),
                pf: Mutex::new(true),
                default_route: Mutex::new(Some(DefaultRoute {
                    gateway: "172.20.54.1".parse().unwrap(),
                    interface: "en5".to_owned(),
                })),
                dns: Mutex::new(Some(DnsConfig {
                    service: "USB LAN".to_owned(),
                    servers: vec!["172.20.63.125".to_owned()],
                    effective: vec!["172.20.63.125".to_owned()],
                })),
                ..Self::default()
            }
        }

        fn fail_on(&self, point: &'static str) {
            *self.fail.lock().unwrap() = Some(point);
        }

        fn clear_failures(&self) {
            *self.fail.lock().unwrap() = None;
        }

        fn should_fail(&self, point: &str) -> bool {
            self.fail
                .lock()
                .unwrap()
                .is_some_and(|failure| failure == point)
        }

        fn call_count(&self, needle: &str) -> usize {
            self.calls
                .lock()
                .unwrap()
                .iter()
                .filter(|call| call.contains(needle))
                .count()
        }
    }

    impl ExitSystem for FakeSystem {
        fn now_ms(&self) -> u64 {
            1_700_000_000_000
        }
        fn forwarding(&self) -> Result<bool, MeshError> {
            Ok(*self.forwarding.lock().unwrap())
        }
        fn set_forwarding(&self, enabled: bool) -> Result<(), MeshError> {
            if self.should_fail("set_forwarding") {
                return Err(MeshError::new(ErrorCode::RouteApplyFailed));
            }
            self.calls
                .lock()
                .unwrap()
                .push(format!("forwarding={enabled}"));
            *self.forwarding.lock().unwrap() = enabled;
            Ok(())
        }
        fn physical_egresses(&self) -> Result<Vec<PhysicalEgress>, MeshError> {
            Ok(self.egresses.lock().unwrap().clone())
        }
        fn pf_available(&self) -> bool {
            *self.pf.lock().unwrap()
        }
        fn pf_enable(&self) -> Result<u64, MeshError> {
            self.calls.lock().unwrap().push("pf_enable".to_owned());
            *self.pf_token.lock().unwrap() = Some(42);
            Ok(42)
        }
        fn pf_disable(&self, token: u64) -> Result<(), MeshError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("pf_disable={token}"));
            if self.should_fail("pf_disable") {
                return Err(MeshError::new(ErrorCode::RouteRevertFailed));
            }
            *self.pf_token.lock().unwrap() = None;
            Ok(())
        }
        fn pf_load(&self, _anchor: &str, rules: &str) -> Result<(), MeshError> {
            self.calls.lock().unwrap().push("pf_load".to_owned());
            if *self.fail.lock().unwrap() == Some("pf_load") {
                return Err(MeshError::new(ErrorCode::RouteApplyFailed));
            }
            *self.rules.lock().unwrap() = Some(rules.to_owned());
            Ok(())
        }
        fn pf_flush(&self, _anchor: &str) -> Result<(), MeshError> {
            self.calls.lock().unwrap().push("pf_flush".to_owned());
            if self.should_fail("pf_flush") {
                return Err(MeshError::new(ErrorCode::RouteRevertFailed));
            }
            *self.rules.lock().unwrap() = None;
            Ok(())
        }
        fn add_route(&self, ifname: &str, route: &RoutePrefix) -> Result<(), MeshError> {
            self.calls.lock().unwrap().push("add_route".to_owned());
            if *self.fail.lock().unwrap() == Some("add_route")
                || self.should_fail(&format!("add_route:{}", route.address))
            {
                return Err(MeshError::new(ErrorCode::RouteApplyFailed));
            }
            self.routes
                .lock()
                .unwrap()
                .push((ifname.to_owned(), route.clone()));
            Ok(())
        }
        fn remove_route(&self, ifname: &str, route: &RoutePrefix) -> Result<(), MeshError> {
            self.calls.lock().unwrap().push("remove_route".to_owned());
            if self.should_fail("remove_route") {
                return Err(MeshError::new(ErrorCode::RouteRevertFailed));
            }
            self.routes
                .lock()
                .unwrap()
                .retain(|(name, existing)| !(name == ifname && existing == route));
            Ok(())
        }
        fn route_points_to(&self, ifname: &str, route: &RoutePrefix) -> Result<bool, MeshError> {
            Ok(self
                .routes
                .lock()
                .unwrap()
                .iter()
                .any(|(name, existing)| name == ifname && existing == route))
        }
        fn default_route(&self) -> Result<Option<DefaultRoute>, MeshError> {
            Ok(self.default_route.lock().unwrap().clone())
        }
        fn full_tunnel_guard(&self) -> Result<(), MeshError> {
            if self.should_fail("full_tunnel_guard") {
                Err(MeshError::new(ErrorCode::InvalidConfiguration))
            } else {
                Ok(())
            }
        }

        fn add_route_via(
            &self,
            ifname: &str,
            gateway: Ipv4Addr,
            route: &RoutePrefix,
        ) -> Result<(), MeshError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("add_route_via:{}", route.address));
            if self.should_fail("add_route_via") {
                return Err(MeshError::new(ErrorCode::RouteApplyFailed));
            }
            let mut routes = self.via_routes.lock().unwrap();
            if routes.iter().any(|(name, existing_gateway, existing)| {
                name == ifname && existing == route && *existing_gateway == gateway
            }) {
                return Ok(());
            }
            routes.push((ifname.to_owned(), gateway, route.clone()));
            Ok(())
        }
        fn remove_route_via(
            &self,
            ifname: &str,
            _gateway: Ipv4Addr,
            route: &RoutePrefix,
        ) -> Result<(), MeshError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("remove_route_via:{}", route.address));
            if self.should_fail("remove_route_via") {
                return Err(MeshError::new(ErrorCode::RouteRevertFailed));
            }
            self.via_routes
                .lock()
                .unwrap()
                .retain(|(name, _, existing)| !(name == ifname && existing == route));
            Ok(())
        }
        fn add_global_route(&self, ifname: &str, route: &RoutePrefix) -> Result<(), MeshError> {
            self.calls.lock().unwrap().push(format!(
                "add_global_route:{}/{}",
                route.address, route.prefix_len
            ));
            if self.should_fail("add_global_route") {
                return Err(MeshError::new(ErrorCode::RouteApplyFailed));
            }
            self.global_routes
                .lock()
                .unwrap()
                .push((ifname.to_owned(), route.clone()));
            Ok(())
        }
        fn remove_global_route(&self, ifname: &str, route: &RoutePrefix) -> Result<(), MeshError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("remove_global_route:{}", route.address));
            if self.should_fail("remove_global_route") {
                return Err(MeshError::new(ErrorCode::RouteRevertFailed));
            }
            self.global_routes
                .lock()
                .unwrap()
                .retain(|(name, existing)| !(name == ifname && existing == route));
            Ok(())
        }
        fn add_blackhole_v6(&self, prefix: &RoutePrefix) -> Result<(), MeshError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("add_blackhole:{}", prefix.address));
            if self.should_fail("add_blackhole_v6") {
                return Err(MeshError::new(ErrorCode::RouteApplyFailed));
            }
            let mut blackholes = self.blackholes.lock().unwrap();
            if !blackholes.contains(prefix) {
                blackholes.push(prefix.clone());
            }
            Ok(())
        }
        fn remove_blackhole_v6(&self, prefix: &RoutePrefix) -> Result<(), MeshError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("remove_blackhole:{}", prefix.address));
            if self.should_fail("remove_blackhole_v6") {
                return Err(MeshError::new(ErrorCode::RouteRevertFailed));
            }
            self.blackholes
                .lock()
                .unwrap()
                .retain(|existing| existing != prefix);
            Ok(())
        }
        fn dns_config(&self, _ifname: &str) -> Result<Option<DnsConfig>, MeshError> {
            Ok(self.dns.lock().unwrap().clone())
        }
        fn set_dns(&self, service: &str, servers: &[String]) -> Result<(), MeshError> {
            self.calls
                .lock()
                .unwrap()
                .push(format!("set_dns:{service}:{}", servers.join(",")));
            if self.should_fail("set_dns") {
                return Err(MeshError::new(ErrorCode::DnsApplyFailed));
            }
            self.dns_sets
                .lock()
                .unwrap()
                .push((service.to_owned(), servers.to_vec()));
            Ok(())
        }
        fn read_journal(&self) -> Result<Option<ExitJournal>, MeshError> {
            Ok(self.journal.lock().unwrap().clone())
        }
        fn write_journal(&self, journal: &ExitJournal) -> Result<(), MeshError> {
            if self.should_fail("write_journal") {
                return Err(MeshError::new(ErrorCode::PlatformIo));
            }
            *self.journal.lock().unwrap() = Some(journal.clone());
            Ok(())
        }
        fn remove_journal(&self) -> Result<(), MeshError> {
            *self.journal.lock().unwrap() = None;
            Ok(())
        }
        fn log_event(&self, event: &serde_json::Value) {
            self.events.lock().unwrap().push(event.clone());
        }
    }

    fn make_manager(system: Arc<FakeSystem>) -> ExitManager {
        ExitManager::new(system, Some(key().verifying_key().to_bytes()))
    }

    #[test]
    fn provider_activation_nats_to_the_selected_physical_egress_and_rolls_back() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let mut body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        body.consumer_ipv4 = Some("10.213.77.251".parse().unwrap());
        let request = make_request(ExitRole::Provider, signed_string(body, &key()), Vec::new());
        let status = manager.activate(&request, &bindings()).unwrap();
        assert_eq!(status.egress_interface.as_deref(), Some("en5"));
        assert_eq!(status.egress_gateway, Some("172.20.54.1".parse().unwrap()));
        assert!(*system.forwarding.lock().unwrap());
        let rules = system.rules.lock().unwrap().clone().unwrap();
        assert!(rules.contains(
            "scrub out on utun-test inet from 203.0.113.10/32 to 10.213.77.251/32 max-mss 1200"
        ));
        assert!(rules.contains("nat on en5 inet from 10.213.77.251/32 to 203.0.113.10/32 -> (en5)"));
        assert!(rules.contains(
            "pass in quick on utun-test route-to (en5 172.20.54.1) inet from 10.213.77.251/32 to 203.0.113.10/32 keep state"
        ));

        manager
            .deactivate(None, ExitReleaseMode::Stop, "test stop")
            .unwrap();
        assert!(!*system.forwarding.lock().unwrap());
        assert!(system.rules.lock().unwrap().is_none());
        assert!(system.pf_token.lock().unwrap().is_none());
        assert!(system.journal.lock().unwrap().is_none());
        assert!(system.call_count("pf_flush") >= 1);
        assert!(system.call_count("pf_disable=42") >= 1);
    }

    #[test]
    fn provider_failure_in_pf_load_restores_forwarding_and_journal() {
        let system = Arc::new(FakeSystem::new(false));
        system.fail_on("pf_load");
        let manager = make_manager(system.clone());
        let body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        let request = make_request(ExitRole::Provider, signed_string(body, &key()), Vec::new());
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::RouteApplyFailed);
        assert!(!*system.forwarding.lock().unwrap());
        assert!(system.journal.lock().unwrap().is_none());
        assert_eq!(system.call_count("pf_disable=42"), 1);
    }

    #[test]
    fn initially_enabled_forwarding_is_not_disabled_on_stop() {
        let system = Arc::new(FakeSystem::new(true));
        let manager = make_manager(system.clone());
        let body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        let request = make_request(ExitRole::Provider, signed_string(body, &key()), Vec::new());
        manager.activate(&request, &bindings()).unwrap();
        manager
            .deactivate(None, ExitReleaseMode::Stop, "test stop")
            .unwrap();
        assert!(
            *system.forwarding.lock().unwrap(),
            "another owner's forwarding must survive"
        );
        assert_eq!(system.call_count("forwarding=false"), 0);
    }

    #[test]
    fn consumer_installs_only_signed_test_prefixes() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let prefix = RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap();
        let body = grant_body(device(1), device(2), vec![prefix.clone()]);
        let mut request = make_request(ExitRole::Consumer, signed_string(body, &key()), Vec::new());
        request.tunnel_ifname = "utun-test".to_owned();
        let status = manager.activate(&request, &bindings()).unwrap();
        assert_eq!(status.routes, vec![prefix.clone()]);
        assert_eq!(system.routes.lock().unwrap().len(), 1);
        manager
            .deactivate(None, ExitReleaseMode::Stop, "test stop")
            .unwrap();
        assert!(system.routes.lock().unwrap().is_empty());
        assert!(system.journal.lock().unwrap().is_none());
    }

    #[test]
    fn consumer_never_installs_the_default_route() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        // A full-IPv4 grant without an explicit full-tunnel activation must
        // fail closed instead of installing a default route.
        let mut body = grant_body(device(1), device(2), Vec::new());
        body.route_scope.full_ipv4 = true;
        let request = make_request(ExitRole::Consumer, signed_string(body, &key()), Vec::new());
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidConfiguration);
        assert!(system.routes.lock().unwrap().is_empty());

        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        let explicit = vec![RoutePrefix::new("0.0.0.0".parse().unwrap(), 0).unwrap()];
        let request = make_request(ExitRole::Consumer, signed_string(body, &key()), explicit);
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRoute);
        assert!(system.routes.lock().unwrap().is_empty());
    }

    #[test]
    fn consumer_rejects_a_route_outside_the_signed_scope() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        let outside = vec![RoutePrefix::new("198.51.100.10".parse().unwrap(), 32).unwrap()];
        let request = make_request(ExitRole::Consumer, signed_string(body, &key()), outside);
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidRoute);
        assert!(system.routes.lock().unwrap().is_empty());
    }

    #[test]
    fn consumer_grant_must_match_the_tunnel_overlay_address() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let mut body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        body.consumer_ipv4 = Some("10.213.77.250".parse().unwrap());
        let request = make_request(ExitRole::Consumer, signed_string(body, &key()), Vec::new());
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidSignature);
    }

    #[test]
    fn tampered_or_wrong_controller_grant_is_rejected() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        let mut json: serde_json::Value =
            serde_json::from_str(&signed_string(body.clone(), &key())).unwrap();
        json["signature"] = serde_json::Value::String("00".repeat(64));
        let request = make_request(
            ExitRole::Provider,
            serde_json::to_string(&json).unwrap(),
            Vec::new(),
        );
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidSignature);

        let other = SigningKey::from_bytes(&[8u8; 32]);
        let request = make_request(ExitRole::Provider, signed_string(body, &other), Vec::new());
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidSignature);
    }

    #[test]
    fn grant_must_be_bound_to_the_requested_devices_and_network() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let body = grant_body(
            device(3),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        let request = make_request(
            ExitRole::Provider,
            signed_string(body.clone(), &key()),
            Vec::new(),
        );
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidSignature);

        let mut wrong_consumer = request;
        wrong_consumer.exit_node_device_id = device(1).to_hex();
        wrong_consumer.consumer_device_id = device(4).to_hex();
        let error = manager.activate(&wrong_consumer, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidSignature);

        let mut wrong_network = wrong_consumer;
        wrong_network.consumer_device_id = device(2).to_hex();
        wrong_network.network_id = hex::encode([0x22u8; 16]);
        let error = manager.activate(&wrong_network, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::NetworkUnauthorized);
    }

    #[test]
    fn activation_requires_a_controller_trust_anchor() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = ExitManager::new(system.clone(), None);
        let body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        let request = make_request(ExitRole::Provider, signed_string(body, &key()), Vec::new());
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::PlatformUnsupported);
        assert!(system.calls.lock().unwrap().is_empty());
    }

    #[test]
    fn activation_rejects_a_tunnel_not_owned_by_the_helper() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        let mut request = make_request(ExitRole::Provider, signed_string(body, &key()), Vec::new());
        request.tunnel_ifname = "utun-other".to_owned();
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::ControlUnauthorized);
    }

    #[test]
    fn provider_requires_a_physical_egress_with_a_gateway() {
        let system = Arc::new(FakeSystem::new(false));
        *system.egresses.lock().unwrap() = vec![PhysicalEgress {
            name: "en5".to_owned(),
            kind: "Ethernet".to_owned(),
            ipv4: Some("172.20.54.137".parse().unwrap()),
            gateway: None,
            primary: true,
        }];
        let manager = make_manager(system.clone());
        let body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        let request = make_request(ExitRole::Provider, signed_string(body, &key()), Vec::new());
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::NativeHostUnavailable);
        assert!(system.journal.lock().unwrap().is_none());
    }

    #[test]
    fn unknown_or_non_physical_egress_names_are_rejected() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        let mut request = make_request(ExitRole::Provider, signed_string(body, &key()), Vec::new());
        request.egress_interface = Some("utun12".to_owned());
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidConfiguration);
    }

    #[test]
    fn startup_recovery_removes_a_recorded_provider_activation() {
        let system = Arc::new(FakeSystem::new(false));
        *system.journal.lock().unwrap() = Some(ExitJournal {
            version: EXIT_JOURNAL_VERSION,
            role: ExitRole::Provider,
            network_id: network().to_hex(),
            grant_id: "old-grant".to_owned(),
            tunnel_ifname: "utun-old".to_owned(),
            overlay_ipv4: "10.213.77.250".parse().unwrap(),
            egress_interface: Some("en5".to_owned()),
            egress_gateway: Some("172.20.54.1".parse().unwrap()),
            anchor: EXIT_ANCHOR.to_owned(),
            routes: Vec::new(),
            forwarding_initial: false,
            forwarding_changed: true,
            pf_token: Some(77),
            grant_generation: 1,
            expires_at_ms: 1,
            ..ExitJournal::default()
        });
        *system.forwarding.lock().unwrap() = true;
        let manager = make_manager(system.clone());
        manager.recover().unwrap();
        assert!(!*system.forwarding.lock().unwrap());
        assert!(system.journal.lock().unwrap().is_none());
        assert_eq!(system.call_count("pf_flush"), 1);
        assert_eq!(system.call_count("pf_disable=77"), 1);
    }

    #[test]
    fn managed_route_validation_rejects_dangerous_prefixes() {
        for raw in [
            "0.0.0.0/0",
            "127.0.0.1/32",
            "224.0.0.1/32",
            "169.254.1.1/32",
        ] {
            let (address, len) = raw.split_once('/').unwrap();
            let prefix = RoutePrefix::new(address.parse().unwrap(), len.parse().unwrap()).unwrap();
            assert!(
                validate_managed_route(&prefix).is_err(),
                "{raw} must be rejected"
            );
        }
        let prefix = RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap();
        assert!(validate_managed_route(&prefix).is_ok());
    }

    #[test]
    fn scope_contains_only_prefixes_within_the_signed_scope() {
        let scope = RouteScope {
            full_ipv4: false,
            full_ipv6: false,
            prefixes: vec![RoutePrefix::new("203.0.113.0".parse().unwrap(), 24).unwrap()],
        };
        let inside = RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap();
        let outside = RoutePrefix::new("203.0.114.10".parse().unwrap(), 32).unwrap();
        assert!(scope_contains_prefix(&scope, &inside));
        assert!(!scope_contains_prefix(&scope, &outside));
    }

    #[test]
    fn renewal_advances_expiry_without_reapplying_system_resources() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let scope = vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()];
        let body = grant_body(device(1), device(2), scope.clone());
        let request = make_request(
            ExitRole::Provider,
            signed_string(body.clone(), &key()),
            Vec::new(),
        );
        let first = manager.activate(&request, &bindings()).unwrap();

        let mut renewed_body = body;
        renewed_body.grant_generation = 2;
        let renewed = signed_grant(renewed_body, &key(), 120_000);
        let renew =
            make_renew_request(ExitRole::Provider, serde_json::to_string(&renewed).unwrap());
        let status = manager.renew(&renew, &bindings()).unwrap();
        assert_eq!(status.grant_generation, 2);
        assert!(status.expires_at_ms >= first.expires_at_ms);
        assert_eq!(system.call_count("pf_load"), 1);
        assert_eq!(system.call_count("forwarding=true"), 1);
        let journal = system.journal.lock().unwrap().clone().unwrap();
        assert_eq!(journal.grant_generation, 2);
        assert_eq!(journal.expires_at_ms, status.expires_at_ms);

        manager
            .deactivate(None, ExitReleaseMode::Stop, "test stop")
            .unwrap();
        assert!(!*system.forwarding.lock().unwrap());
        assert!(system.rules.lock().unwrap().is_none());
        assert!(system.journal.lock().unwrap().is_none());
    }

    #[test]
    fn renewal_rejects_a_stale_generation() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        let request = make_request(
            ExitRole::Provider,
            signed_string(body.clone(), &key()),
            Vec::new(),
        );
        manager.activate(&request, &bindings()).unwrap();

        // Same generation as the active grant: not an advancement.
        let renew = make_renew_request(
            ExitRole::Provider,
            serde_json::to_string(&signed_grant(body, &key(), 120_000)).unwrap(),
        );
        let error = manager.renew(&renew, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::StaleGeneration);
        assert_eq!(manager.status().unwrap().grant_generation, 1);
    }

    #[test]
    fn renewal_rejects_a_changed_authorization() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        let request = make_request(
            ExitRole::Provider,
            signed_string(body.clone(), &key()),
            Vec::new(),
        );
        manager.activate(&request, &bindings()).unwrap();

        let mut widened = body;
        widened.grant_generation = 2;
        widened
            .route_scope
            .prefixes
            .push(RoutePrefix::new("203.0.113.11".parse().unwrap(), 32).unwrap());
        let renew = make_renew_request(
            ExitRole::Provider,
            serde_json::to_string(&signed_grant(widened, &key(), 120_000)).unwrap(),
        );
        let error = manager.renew(&renew, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidSignature);
        let rules = system.rules.lock().unwrap().clone().unwrap();
        assert!(!rules.contains("203.0.113.11"));
    }

    #[test]
    fn renewal_requires_an_active_activation() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let mut body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        body.grant_generation = 2;
        let renew = make_renew_request(
            ExitRole::Provider,
            serde_json::to_string(&signed_grant(body, &key(), 120_000)).unwrap(),
        );
        let error = manager.renew(&renew, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::NotRunning);
    }

    #[test]
    fn consumer_route_failure_rolls_back_earlier_routes_and_journal() {
        let system = Arc::new(FakeSystem::new(false));
        system.fail_on("add_route:203.0.113.11");
        let manager = make_manager(system.clone());
        let body = grant_body(
            device(1),
            device(2),
            vec![
                RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap(),
                RoutePrefix::new("203.0.113.11".parse().unwrap(), 32).unwrap(),
            ],
        );
        let request = make_request(ExitRole::Consumer, signed_string(body, &key()), Vec::new());
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::RouteApplyFailed);
        assert!(system.routes.lock().unwrap().is_empty());
        assert!(system.journal.lock().unwrap().is_none());
        assert!(manager.status().is_none());
    }

    #[test]
    fn startup_recovery_removes_a_recorded_consumer_activation() {
        let system = Arc::new(FakeSystem::new(false));
        let route = RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap();
        *system.routes.lock().unwrap() = vec![("utun-old".to_owned(), route.clone())];
        *system.journal.lock().unwrap() = Some(ExitJournal {
            version: EXIT_JOURNAL_VERSION,
            role: ExitRole::Consumer,
            network_id: network().to_hex(),
            grant_id: "old-consumer-grant".to_owned(),
            tunnel_ifname: "utun-old".to_owned(),
            overlay_ipv4: "10.213.77.251".parse().unwrap(),
            egress_interface: None,
            egress_gateway: None,
            anchor: EXIT_ANCHOR.to_owned(),
            routes: vec![route],
            forwarding_initial: false,
            forwarding_changed: false,
            pf_token: None,
            grant_generation: 1,
            expires_at_ms: 1,
            ..ExitJournal::default()
        });
        let manager = make_manager(system.clone());
        manager.recover().unwrap();
        assert!(system.routes.lock().unwrap().is_empty());
        assert!(system.journal.lock().unwrap().is_none());
    }

    #[test]
    fn recovery_failure_keeps_the_journal_for_a_later_retry() {
        let system = Arc::new(FakeSystem::new(false));
        *system.journal.lock().unwrap() = Some(ExitJournal {
            version: EXIT_JOURNAL_VERSION,
            role: ExitRole::Provider,
            network_id: network().to_hex(),
            grant_id: "stuck-grant".to_owned(),
            tunnel_ifname: "utun-old".to_owned(),
            overlay_ipv4: "10.213.77.252".parse().unwrap(),
            egress_interface: Some("en5".to_owned()),
            egress_gateway: Some("172.20.54.1".parse().unwrap()),
            anchor: EXIT_ANCHOR.to_owned(),
            routes: Vec::new(),
            forwarding_initial: false,
            forwarding_changed: true,
            pf_token: Some(91),
            grant_generation: 1,
            expires_at_ms: 1,
            ..ExitJournal::default()
        });
        *system.forwarding.lock().unwrap() = true;
        system.fail_on("pf_flush");
        let manager = make_manager(system.clone());
        let error = manager.recover().unwrap_err();
        assert_eq!(error.code, ErrorCode::RouteRevertFailed);
        assert!(system.journal.lock().unwrap().is_some());
        // The retry after the transient failure completes the release.
        system.clear_failures();
        manager.recover().unwrap();
        assert!(!*system.forwarding.lock().unwrap());
        assert!(system.journal.lock().unwrap().is_none());
    }

    #[test]
    fn repeated_activation_and_deactivation_leaves_no_state() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        for _ in 0..10 {
            let request = make_request(
                ExitRole::Provider,
                signed_string(body.clone(), &key()),
                Vec::new(),
            );
            manager.activate(&request, &bindings()).unwrap();
            manager
                .deactivate(None, ExitReleaseMode::Stop, "round")
                .unwrap();
            assert!(manager.status().is_none());
            assert!(system.journal.lock().unwrap().is_none());
            assert!(system.rules.lock().unwrap().is_none());
            assert!(!*system.forwarding.lock().unwrap());
        }
        // Deactivate is idempotent when nothing is active.
        manager
            .deactivate(None, ExitReleaseMode::Stop, "again")
            .unwrap();
    }

    #[test]
    fn full_tunnel_takes_over_ipv4_blocks_ipv6_and_restores_on_stop() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let mut body = grant_body(device(1), device(2), Vec::new());
        body.route_scope.full_ipv4 = true;
        body.dns_servers = vec!["10.9.9.1".parse().unwrap(), "1.1.1.1".parse().unwrap()];
        let mut request = make_request(ExitRole::Consumer, signed_string(body, &key()), Vec::new());
        request.full_tunnel = true;
        request.block_ipv6 = true;
        request.exclude_routes = vec![
            RoutePrefix::new("203.0.113.50".parse().unwrap(), 32).unwrap(),
            RoutePrefix::new("100.64.0.0".parse().unwrap(), 10).unwrap(),
        ];
        let status = manager.activate(&request, &bindings()).unwrap();
        assert!(status.full_tunnel);
        assert!(status.ipv6_blocked);
        assert_eq!(status.dns_servers.len(), 2);
        assert!(status
            .exclude_routes
            .iter()
            .any(|prefix| prefix.address.to_string() == "203.0.113.50"));
        assert_eq!(system.blackholes.lock().unwrap().len(), 2);
        let global = system.global_routes.lock().unwrap().clone();
        assert!(global
            .iter()
            .any(|(_, route)| route.address.to_string() == "0.0.0.0" && route.prefix_len == 1));
        assert!(global
            .iter()
            .any(|(_, route)| route.address.to_string() == "128.0.0.0" && route.prefix_len == 1));
        assert!(global.iter().any(|(_, route)| {
            route.address.to_string() == "10.9.9.1" && route.prefix_len == 32
        }));
        let rules = system.rules.lock().unwrap().clone().unwrap();
        assert!(
            rules.contains("pass out quick on utun-test inet from any to any flags any no state")
        );
        assert!(rules.contains("block drop out quick inet from any to any"));
        assert!(rules.contains("block drop out quick inet6 from any to any"));
        let dns = system.dns_sets.lock().unwrap().clone();
        assert_eq!(
            dns.last().unwrap().1,
            vec!["10.9.9.1".to_owned(), "1.1.1.1".to_owned()]
        );

        manager
            .deactivate(None, ExitReleaseMode::Stop, "user stop")
            .unwrap();
        assert!(manager.status().is_none());
        assert!(system.global_routes.lock().unwrap().is_empty());
        assert!(system.via_routes.lock().unwrap().is_empty());
        assert!(system.blackholes.lock().unwrap().is_empty());
        assert!(system.rules.lock().unwrap().is_none());
        assert!(system.pf_token.lock().unwrap().is_none());
        assert!(system.journal.lock().unwrap().is_none());
        let dns = system.dns_sets.lock().unwrap().clone();
        assert_eq!(
            dns.last().unwrap().1,
            vec!["172.20.63.125".to_owned()],
            "the original system DNS must be restored"
        );
    }

    #[test]
    fn full_tunnel_block_keeps_fail_closed_until_an_explicit_stop() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let mut body = grant_body(device(1), device(2), Vec::new());
        body.route_scope.full_ipv4 = true;
        body.dns_servers = vec!["10.9.9.1".parse().unwrap()];
        let mut request = make_request(ExitRole::Consumer, signed_string(body, &key()), Vec::new());
        request.full_tunnel = true;
        request.block_ipv6 = true;
        manager.activate(&request, &bindings()).unwrap();

        manager
            .deactivate(None, ExitReleaseMode::Block, "mesh session replaced")
            .unwrap();
        assert!(manager.status().is_none());
        let capabilities = manager.capabilities();
        assert!(capabilities.blocked);
        assert!(system.global_routes.lock().unwrap().is_empty());
        assert_eq!(system.blackholes.lock().unwrap().len(), 2);
        assert!(!system.dns_sets.lock().unwrap().is_empty());
        let rules = system.rules.lock().unwrap().clone().unwrap();
        assert!(rules.contains("block drop out quick inet from any to any"));
        assert!(
            !rules.contains("pass out quick on utun-test inet"),
            "a blocked tunnel must not keep passing traffic into the dead utun"
        );
        assert!(system.journal.lock().unwrap().is_some());

        // An explicit stop is the only path back to the original network.
        manager
            .deactivate(None, ExitReleaseMode::Stop, "user stop")
            .unwrap();
        assert!(!manager.capabilities().blocked);
        assert!(system.blackholes.lock().unwrap().is_empty());
        assert!(system.rules.lock().unwrap().is_none());
        assert!(system.journal.lock().unwrap().is_none());
        assert_eq!(
            system.dns_sets.lock().unwrap().last().unwrap().1,
            vec!["172.20.63.125".to_owned()]
        );
    }

    #[test]
    fn a_blocked_full_tunnel_can_be_rebuilt_without_restoring_direct_routes() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let mut body = grant_body(device(1), device(2), Vec::new());
        body.route_scope.full_ipv4 = true;
        body.dns_servers = vec!["10.9.9.1".parse().unwrap()];
        let mut request = make_request(
            ExitRole::Consumer,
            signed_string(body.clone(), &key()),
            Vec::new(),
        );
        request.full_tunnel = true;
        request.block_ipv6 = true;
        manager.activate(&request, &bindings()).unwrap();
        manager
            .deactivate(None, ExitReleaseMode::Block, "reconnect")
            .unwrap();
        let dns_before = system.dns_sets.lock().unwrap().len();

        let mut rebuilt = make_request(ExitRole::Consumer, signed_string(body, &key()), Vec::new());
        rebuilt.full_tunnel = true;
        rebuilt.block_ipv6 = true;
        rebuilt.tunnel_ifname = "utun-new".to_owned();
        let mut switched = bindings();
        switched.ifname = "utun-new".to_owned();
        let status = manager.activate(&rebuilt, &switched).unwrap();
        assert!(status.full_tunnel);
        assert!(!manager.capabilities().blocked);
        assert_eq!(system.dns_sets.lock().unwrap().len(), dns_before + 1);
        assert!(system
            .global_routes
            .lock()
            .unwrap()
            .iter()
            .all(|(name, _)| name == "utun-new"));
        assert!(system.journal.lock().unwrap().is_some());
        manager
            .deactivate(None, ExitReleaseMode::Stop, "user stop")
            .unwrap();
    }

    #[test]
    fn blocked_rebuild_rechecks_recovery_and_retains_the_kill_switch_on_rejection() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let mut body = grant_body(device(1), device(2), Vec::new());
        body.route_scope.full_ipv4 = true;
        body.dns_servers = vec!["10.9.9.1".parse().unwrap()];
        let mut request = make_request(ExitRole::Consumer, signed_string(body, &key()), Vec::new());
        request.full_tunnel = true;
        request.block_ipv6 = true;
        manager.activate(&request, &bindings()).unwrap();
        manager
            .deactivate(None, ExitReleaseMode::Block, "reconnect")
            .unwrap();
        let calls = system.calls.lock().unwrap().len();
        system.fail_on("full_tunnel_guard");
        assert!(
            manager.activate(&request, &bindings()).is_err(),
            "blocked rebuild bypassed the current recovery/conflict preflight"
        );
        assert!(manager.capabilities().blocked);
        assert!(manager.status().is_none());
        assert!(system.journal.lock().unwrap().is_some());
        assert!(system.global_routes.lock().unwrap().is_empty());
        assert_eq!(
            system.calls.lock().unwrap().len(),
            calls,
            "a rejected recovery preflight changed system resources"
        );
    }

    #[test]
    fn provider_activation_cannot_rebuild_a_blocked_consumer_default() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let mut body = grant_body(device(1), device(2), Vec::new());
        body.route_scope.full_ipv4 = true;
        body.dns_servers = vec!["10.9.9.1".parse().unwrap()];
        let mut request = make_request(ExitRole::Consumer, signed_string(body, &key()), Vec::new());
        request.full_tunnel = true;
        request.block_ipv6 = true;
        manager.activate(&request, &bindings()).unwrap();
        manager
            .deactivate(None, ExitReleaseMode::Block, "reconnect")
            .unwrap();
        let calls = system.calls.lock().unwrap().len();
        request.role = ExitRole::Provider;
        assert!(manager.activate(&request, &bindings()).is_err(), "a Provider activation must not install the Consumer default route via the blocked recovery branch");
        assert!(manager.capabilities().blocked);
        assert!(manager.status().is_none());
        assert!(system.global_routes.lock().unwrap().is_empty());
        assert_eq!(system.calls.lock().unwrap().len(), calls);
    }

    #[test]
    fn failed_blocked_preparation_preserves_the_original_stop_snapshot() {
        for failure in ["write_journal", "invalid_exclusion"] {
            let system = Arc::new(FakeSystem::new(false));
            let manager = make_manager(system.clone());
            let mut body = grant_body(device(1), device(2), Vec::new());
            body.route_scope.full_ipv4 = true;
            body.dns_servers = vec!["10.9.9.1".parse().unwrap()];
            let mut request =
                make_request(ExitRole::Consumer, signed_string(body, &key()), Vec::new());
            request.full_tunnel = true;
            request.block_ipv6 = true;
            manager.activate(&request, &bindings()).unwrap();
            manager
                .deactivate(None, ExitReleaseMode::Block, "reconnect")
                .unwrap();
            if failure == "invalid_exclusion" {
                request.exclude_routes =
                    vec![RoutePrefix::new("0.0.0.0".parse().unwrap(), 0).unwrap()];
            } else {
                system.fail_on("write_journal");
            }
            assert!(manager.activate(&request, &bindings()).is_err());
            assert!(
                manager.capabilities().blocked,
                "{failure} lost the blocked owner before recovery preparation completed"
            );
            assert!(manager.status().is_none());
            assert!(system.global_routes.lock().unwrap().is_empty());
            system.clear_failures();
            manager
                .deactivate(None, ExitReleaseMode::Stop, "explicit user stop")
                .unwrap();
            assert!(!manager.capabilities().blocked);
            assert!(system.journal.lock().unwrap().is_none());
            assert_eq!(
                system.dns_sets.lock().unwrap().last().unwrap().1,
                vec!["172.20.63.125".to_owned()]
            );
        }
    }

    #[test]
    fn full_tunnel_activation_failure_rolls_back_every_system_resource() {
        let system = Arc::new(FakeSystem::new(false));
        system.fail_on("set_dns");
        let manager = make_manager(system.clone());
        let mut body = grant_body(device(1), device(2), Vec::new());
        body.route_scope.full_ipv4 = true;
        body.dns_servers = vec!["10.9.9.1".parse().unwrap()];
        let mut request = make_request(ExitRole::Consumer, signed_string(body, &key()), Vec::new());
        request.full_tunnel = true;
        request.block_ipv6 = true;
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::DnsApplyFailed);
        assert!(manager.status().is_none());
        assert!(system.global_routes.lock().unwrap().is_empty());
        assert!(system.via_routes.lock().unwrap().is_empty());
        assert!(system.blackholes.lock().unwrap().is_empty());
        assert!(system.rules.lock().unwrap().is_none());
        assert!(system.journal.lock().unwrap().is_none());
    }

    #[test]
    fn full_tunnel_startup_recovery_keeps_the_kill_switch_instead_of_restoring_direct() {
        let system = Arc::new(FakeSystem::new(false));
        *system.global_routes.lock().unwrap() = vec![
            (
                "utun-old".to_owned(),
                RoutePrefix::new("0.0.0.0".parse().unwrap(), 1).unwrap(),
            ),
            (
                "utun-old".to_owned(),
                RoutePrefix::new("128.0.0.0".parse().unwrap(), 1).unwrap(),
            ),
        ];
        *system.journal.lock().unwrap() = Some(ExitJournal {
            version: EXIT_JOURNAL_VERSION,
            role: ExitRole::Consumer,
            network_id: network().to_hex(),
            grant_id: "full-grant".to_owned(),
            tunnel_ifname: "utun-old".to_owned(),
            overlay_ipv4: "10.213.77.251".parse().unwrap(),
            egress_interface: Some("en5".to_owned()),
            egress_gateway: Some("172.20.54.1".parse().unwrap()),
            anchor: EXIT_ANCHOR.to_owned(),
            routes: vec![
                RoutePrefix::new("0.0.0.0".parse().unwrap(), 1).unwrap(),
                RoutePrefix::new("128.0.0.0".parse().unwrap(), 1).unwrap(),
            ],
            forwarding_initial: false,
            forwarding_changed: false,
            pf_token: Some(88),
            grant_generation: 1,
            expires_at_ms: u64::MAX,
            full_tunnel: true,
            block_ipv6: true,
            exclude_routes: vec![RoutePrefix::new("203.0.113.50".parse().unwrap(), 32).unwrap()],
            original_default_gateway: Some("172.20.54.1".parse().unwrap()),
            original_default_interface: Some("en5".to_owned()),
            dns_service: Some("USB LAN".to_owned()),
            dns_initial: vec!["172.20.63.125".to_owned()],
            dns_applied: vec!["10.9.9.1".to_owned()],
            pf_recovery_token: None,
        });
        let manager = make_manager(system.clone());
        manager.recover().unwrap();
        assert!(manager.capabilities().blocked);
        assert!(system.global_routes.lock().unwrap().is_empty());
        let rules = system.rules.lock().unwrap().clone().unwrap();
        assert!(rules.contains("block drop out quick inet from any to any"));
        assert!(!rules.contains("pass out quick on utun-old inet"));
        assert!(system.journal.lock().unwrap().is_some());

        manager
            .deactivate(None, ExitReleaseMode::Stop, "user stop")
            .unwrap();
        assert!(!manager.capabilities().blocked);
        assert!(system.journal.lock().unwrap().is_none());
        assert_eq!(
            system.dns_sets.lock().unwrap().last().unwrap().1,
            vec!["172.20.63.125".to_owned()]
        );
    }

    #[test]
    fn full_tunnel_preflight_rejects_split_default_ownership_before_takeover() {
        for destination in ["0/1", "0.0.0.0/1", "128.0/1", "128.0.0.0/1"] {
            let table = format!("Destination Gateway Flags Netif Expire\ndefault 172.20.54.1 UGScg en5\n{destination} 198.18.0.1 UGSc utun8\n");
            let result = reject_existing_full_tunnel_routes(&table);
            assert!(result.is_err(), "existing route {destination} on another VPN was accepted merely because default is physical");
            let error = result.unwrap_err();
            assert_eq!(error.code, ErrorCode::InvalidConfiguration);
            assert!(error.to_string().contains("utun8"));
        }
    }

    #[test]
    fn full_tunnel_preflight_allows_physical_default_and_scoped_management_routes() {
        let table = "Destination Gateway Flags Netif Expire\ndefault 172.20.54.1 UGScg en5\ndefault link#23 UCSIg utun7\n100.122.109.61/32 link#23 UCS utun7\n128.0/1 198.18.0.1 UGScI utun8\n";
        reject_existing_full_tunnel_routes(table).unwrap();
    }

    #[test]
    fn verified_managed_recovery_needs_no_timer_and_rejects_leftover_timers() {
        let journal = Path::new("/Library/Application Support/MeshVia/exit-state.json");
        assert!(
            full_tunnel_recovery_guard(1_000, true, None, journal).is_ok(),
            "daily enable must work with verified managed recovery and no timer"
        );
        for deadline in ["200", "1", "invalid"] {
            assert!(full_tunnel_recovery_guard(1_000, true, Some(deadline), journal).is_err(), "a leftover external timer must not later restore direct routes behind the active managed intent");
        }
        assert!(full_tunnel_recovery_guard(1_000, false, Some("200"), journal).is_ok());
        assert!(full_tunnel_recovery_guard(1_000, false, None, journal).is_err());
    }

    #[test]
    fn global_recovery_timer_cannot_authorize_an_isolated_journal_takeover() {
        assert!(
            full_tunnel_recovery_guard(1_000, false, Some("200"), Path::new("/tmp/test-exit.json"))
                .is_err(),
            "the global recovery command cannot restore an isolated journal"
        );
    }

    #[test]
    fn managed_helper_can_recover_without_a_manually_armed_timer() {
        let journal = Path::new("/Library/Application Support/MeshVia/exit-state.json");
        let executable = Path::new("/usr/local/libexec/meshvia/meshvia-utun-helper");
        let service = serde_json::json!({
            "Label":"com.meshvia.utun-helper", "KeepAlive":true,
            "ProgramArguments":[executable.to_str().unwrap(),"--socket","/var/run/meshvia/utun.sock","--exit-journal",journal.to_str().unwrap()]
        });
        assert!(managed_recovery_matches(journal, executable, &service, Some(42), 42), "the installed KeepAlive helper with its durable journal must support daily enable without a manual timer");
    }

    #[test]
    fn temporary_or_unmanaged_helpers_do_not_inherit_the_service_recovery_claim() {
        let journal = Path::new("/Library/Application Support/MeshVia/exit-state.json");
        let executable = Path::new("/usr/local/libexec/meshvia/meshvia-utun-helper");
        let service = serde_json::json!({
            "Label":"com.meshvia.utun-helper", "KeepAlive":true,
            "ProgramArguments":[executable.to_str().unwrap(),"--socket","/var/run/meshvia/utun.sock","--exit-journal",journal.to_str().unwrap()]
        });
        assert!(!managed_recovery_matches(
            journal,
            executable,
            &service,
            Some(99),
            42
        ));
        assert!(!managed_recovery_matches(
            journal, executable, &service, None, 42
        ));
        assert!(!managed_recovery_matches(
            Path::new("/tmp/test-exit.json"),
            executable,
            &service,
            Some(42),
            42
        ));
        assert!(!managed_recovery_matches(
            journal,
            Path::new("/tmp/isolated-helper"),
            &service,
            Some(42),
            42
        ));
        for (key, value) in [
            ("KeepAlive", serde_json::json!(false)),
            ("Label", serde_json::json!("different.service")),
        ] {
            let mut changed = service.clone();
            changed[key] = value;
            assert!(!managed_recovery_matches(
                journal,
                executable,
                &changed,
                Some(42),
                42
            ));
        }
        let mut changed = service;
        changed["ProgramArguments"].as_array_mut().unwrap().extend([
            serde_json::json!("--socket"),
            serde_json::json!("/tmp/test.sock"),
        ]);
        assert!(
            !managed_recovery_matches(journal, executable, &changed, Some(42), 42),
            "a later CLI override cannot inherit the earlier main socket"
        );
    }

    #[test]
    fn full_tunnel_requires_a_live_deadman() {
        assert!(require_armed_deadman(1_000, Some(121_000)).is_ok());
        assert!(
            require_armed_deadman(1_000, Some(120_999)).is_err(),
            "a deadline shorter than the minimum must be rejected"
        );
        assert!(
            require_armed_deadman(1_000, None).is_err(),
            "a missing deadline must be rejected"
        );
    }

    #[test]
    fn deadman_deadline_file_is_written_in_epoch_seconds() {
        // `--arm` and the LaunchDaemon write `date +%s`; the guard compares
        // milliseconds. A future seconds deadline must not be read as expired.
        let now_ms = 1_796_799_000_000;
        assert!(full_tunnel_guard_at(now_ms, Some("1796799180\n")).is_ok());
        assert!(
            full_tunnel_guard_at(now_ms, Some("1796799060\n")).is_err(),
            "a deadline with less than 120 s left must be rejected"
        );
        assert!(full_tunnel_guard_at(now_ms, Some("not-a-deadline")).is_err());
        assert!(full_tunnel_guard_at(now_ms, None).is_err());
    }

    #[test]
    fn pf_not_enabled_is_treated_as_already_disabled() {
        assert!(pf_already_disabled(
            "pfctl: pf not enabled\nNo ALTQ support in kernel"
        ));
        assert!(pf_already_disabled("ALTQ related functions disabled"));
        assert!(!pf_already_disabled("permission denied"));
    }

    #[test]
    fn emergency_release_restores_a_blocked_full_tunnel_without_the_desktop() {
        let system = Arc::new(FakeSystem::new(false));
        *system.global_routes.lock().unwrap() = vec![
            (
                "utun-old".to_owned(),
                RoutePrefix::new("0.0.0.0".parse().unwrap(), 1).unwrap(),
            ),
            (
                "utun-old".to_owned(),
                RoutePrefix::new("128.0.0.0".parse().unwrap(), 1).unwrap(),
            ),
        ];
        *system.via_routes.lock().unwrap() = vec![(
            "en5".to_owned(),
            "172.20.54.1".parse().unwrap(),
            RoutePrefix::new("203.0.113.50".parse().unwrap(), 32).unwrap(),
        )];
        *system.blackholes.lock().unwrap() = full_tunnel_ipv6_blackholes();
        *system.pf_token.lock().unwrap() = Some(88);
        *system.rules.lock().unwrap() = Some("block drop out quick inet".to_owned());
        *system.journal.lock().unwrap() = Some(ExitJournal {
            version: EXIT_JOURNAL_VERSION,
            role: ExitRole::Consumer,
            network_id: network().to_hex(),
            grant_id: "full-grant".to_owned(),
            tunnel_ifname: "utun-old".to_owned(),
            overlay_ipv4: "10.213.77.251".parse().unwrap(),
            egress_interface: Some("en5".to_owned()),
            egress_gateway: Some("172.20.54.1".parse().unwrap()),
            anchor: EXIT_ANCHOR.to_owned(),
            routes: vec![
                RoutePrefix::new("0.0.0.0".parse().unwrap(), 1).unwrap(),
                RoutePrefix::new("128.0.0.0".parse().unwrap(), 1).unwrap(),
            ],
            forwarding_initial: false,
            forwarding_changed: false,
            pf_token: Some(88),
            grant_generation: 1,
            expires_at_ms: u64::MAX,
            full_tunnel: true,
            block_ipv6: true,
            exclude_routes: vec![RoutePrefix::new("203.0.113.50".parse().unwrap(), 32).unwrap()],
            original_default_gateway: Some("172.20.54.1".parse().unwrap()),
            original_default_interface: Some("en5".to_owned()),
            dns_service: Some("USB LAN".to_owned()),
            dns_initial: vec!["172.20.63.125".to_owned()],
            dns_applied: vec!["10.9.9.1".to_owned()],
            pf_recovery_token: None,
        });

        let manager = make_manager(system.clone());
        let released = manager
            .emergency_release("local emergency stop")
            .unwrap()
            .expect("journal must be released");
        assert_eq!(released.grant_id, "full-grant");
        assert!(system.global_routes.lock().unwrap().is_empty());
        assert!(system.via_routes.lock().unwrap().is_empty());
        assert!(system.blackholes.lock().unwrap().is_empty());
        assert!(system.rules.lock().unwrap().is_none());
        assert!(system.pf_token.lock().unwrap().is_none());
        assert!(system.journal.lock().unwrap().is_none());
        assert_eq!(
            system.dns_sets.lock().unwrap().last().unwrap().1,
            vec!["172.20.63.125".to_owned()],
            "emergency release must restore the recorded pre-exit DNS"
        );
        assert!(system
            .events
            .lock()
            .unwrap()
            .iter()
            .any(|event| event["event"] == "emergency_release_done"));
        assert!(
            manager.emergency_release("again").unwrap().is_none(),
            "the emergency path must be idempotent"
        );
    }

    #[test]
    fn full_tunnel_requires_dns_and_ipv6_blocking() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let mut body = grant_body(device(1), device(2), Vec::new());
        body.route_scope.full_ipv4 = true;
        let mut request = make_request(
            ExitRole::Consumer,
            signed_string(body.clone(), &key()),
            Vec::new(),
        );
        request.full_tunnel = true;
        request.block_ipv6 = true;
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::SystemDnsUnsupported);

        body.dns_servers = vec!["10.9.9.1".parse().unwrap()];
        let mut request = make_request(ExitRole::Consumer, signed_string(body, &key()), Vec::new());
        request.full_tunnel = true;
        request.block_ipv6 = false;
        let error = manager.activate(&request, &bindings()).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidConfiguration);
        assert!(system.global_routes.lock().unwrap().is_empty());
    }

    #[test]
    fn network_service_order_maps_the_physical_device() {
        let sample = "* An asterisk (*) denotes that a network service is disabled.\n\
(1) USB 10/100/1000 LAN\n\
(Hardware Port: USB 10/100/1000 LAN, Device: en5)\n\
\n\
(2) Thunderbolt Bridge\n\
(Hardware Port: Thunderbolt Bridge, Device: bridge0)\n\
\n\
(3) Wi-Fi\n\
(Hardware Port: Wi-Fi, Device: en0)\n\
";
        assert_eq!(
            parse_network_service(sample, "en5").as_deref(),
            Some("USB 10/100/1000 LAN")
        );
        assert_eq!(
            parse_network_service(sample, "en0").as_deref(),
            Some("Wi-Fi")
        );
        assert_eq!(parse_network_service(sample, "en9"), None);
    }

    #[test]
    fn full_tunnel_rules_keep_the_kill_switch_and_ipv6_block() {
        let journal = ExitJournal {
            full_tunnel: true,
            block_ipv6: true,
            tunnel_ifname: "utun9".to_owned(),
            exclude_routes: vec![RoutePrefix::new("203.0.113.50".parse().unwrap(), 32).unwrap()],
            dns_applied: vec!["10.9.9.1".to_owned()],
            ..ExitJournal::default()
        };
        let rules = render_full_tunnel_rules(&journal);
        assert!(rules.contains("pass out quick on utun9 inet from any to any"));
        assert!(rules.contains("203.0.113.50/32"));
        assert!(rules.contains("block drop out quick inet from any to any"));
        assert!(rules.contains("block drop out quick inet6 from any to any"));
        let blocked = render_blocked_rules(&journal);
        assert!(blocked.contains("block drop out quick inet from any to { 10.9.9.1/32 }"));
        assert!(!blocked.contains("on utun9"));
    }

    #[test]
    fn consumer_filter_keeps_loopback_and_checks_each_egress_packet() {
        let journal = ExitJournal {
            full_tunnel: true,
            tunnel_ifname: "utun9".to_owned(),
            dns_applied: vec!["223.5.5.5".to_owned()],
            ..ExitJournal::default()
        };
        for (mode, rules) in [
            ("active", render_full_tunnel_rules(&journal)),
            ("blocked", render_blocked_rules(&journal)),
        ] {
            // Consumer filtering is an egress gate, not a TCP state firewall.
            // A floating state must not bypass the interface/destination gate
            // after a route change. Local IPC must work in either direction.
            let passes: Vec<_> = rules
                .lines()
                .filter(|line| line.starts_with("pass "))
                .collect();
            assert!(
                passes.iter().all(|line| line.contains("no state")),
                "{mode} creates TCP state: {rules}"
            );
            assert!(
                passes.iter().all(|line| line.contains("flags any")),
                "{mode} must pass TCP replies and established packets: {rules}"
            );
            let loopback = passes
                .iter()
                .find(|line| line.contains(" on lo0 "))
                .expect("explicit loopback rule");
            assert!(
                loopback.starts_with("pass quick on lo0 "),
                "{mode} limits loopback to only one direction"
            );
            assert!(
                !rules.contains("set skip"),
                "anchor must not depend on a global skip option"
            );
            assert!(rules.contains("block drop out quick inet from any to any"));
            assert!(rules.contains("block drop out quick inet6 from any to any"));
            if mode == "blocked" {
                assert!(!rules.contains("on utun9"));
            }
        }
    }

    #[test]
    fn dot_zero_host_route_observation_matches_explicit_kernel_lookup() {
        // Real read-only macOS lookup; no route mutation and no network request.
        let address: IpAddr = "203.0.113.0".parse().unwrap();
        let system = RealExitSystem::new(
            "/tmp/mv-route-test.json".into(),
            "/tmp/mv-route-test.log".into(),
        );
        let expected = run(
            ROUTE,
            &[
                "-n".into(),
                "get".into(),
                "-inet".into(),
                "-host".into(),
                address.to_string(),
            ],
            ErrorCode::PlatformIo,
        )
        .unwrap();
        assert_eq!(
            expected.status, 0,
            "host lookup prerequisite: {}",
            expected.stderr
        );
        assert_eq!(
            system.observe_route_gateway(address).unwrap(),
            parse_route_field(&expected.stdout, "gateway:")
        );
        assert_eq!(
            system.observe_route_interface(address).unwrap(),
            parse_route_field(&expected.stdout, "interface:")
        );
        assert_eq!(
            system.observe_route_destination(address).unwrap(),
            parse_route_field(&expected.stdout, "destination:")
        );
        let interface = parse_route_field(&expected.stdout, "interface:").unwrap();
        assert!(system
            .route_points_to(
                &interface,
                &RoutePrefix {
                    address,
                    prefix_len: 32
                }
            )
            .unwrap());
    }

    #[test]
    fn default_and_cloned_routes_need_an_independent_underlay_exception() {
        for (destination, interface, flags, must_add) in [
            ("default", "en5", "UP,GATEWAY,DONE", true),
            (
                "203.0.113.42",
                "en5",
                "UP,GATEWAY,HOST,DONE,WASCLONED,IFSCOPE",
                true,
            ),
            ("203.0.113.42", "en5", "UP,GATEWAY,HOST,DONE,STATIC", false),
            (
                "203.0.113.42",
                "utun7",
                "UP,HOST,DONE,WASCLONED,IFSCOPE",
                false,
            ),
        ] {
            let added = Arc::new(Mutex::new(false));
            let shared = added.clone();
            let mut system = RealExitSystem::new(
                "/tmp/mv-route-test.json".into(),
                "/tmp/mv-route-test.log".into(),
            );
            system.route_test_runner = Some(Arc::new(move |args, code| {
                let mut added = shared.lock().unwrap();
                if args.iter().any(|arg| arg == "add") {
                    *added = true;
                    return Ok(CommandOutput {
                        status: 0,
                        stdout: String::new(),
                        stderr: String::new(),
                        code,
                    });
                }
                assert!(
                    args.iter().any(|arg| arg == "get"),
                    "unexpected route mutation: {args:?}"
                );
                let (destination, interface, flags) = if *added {
                    ("203.0.113.42", "en5", "UP,GATEWAY,HOST,DONE,STATIC")
                } else {
                    (destination, interface, flags)
                };
                Ok(CommandOutput { status: 0, stdout: format!("destination: {destination}\ngateway: 172.20.54.1\ninterface: {interface}\nflags: <{flags}>\n"), stderr: String::new(), code })
            }));
            system
                .add_route_via(
                    "en5",
                    "172.20.54.1".parse().unwrap(),
                    &RoutePrefix {
                        address: "203.0.113.42".parse().unwrap(),
                        prefix_len: 32,
                    },
                )
                .unwrap();
            assert_eq!(
                *added.lock().unwrap(),
                must_add,
                "destination={destination}, interface={interface}, flags={flags}"
            );
        }
    }

    #[test]
    fn real_system_read_only_probe() {
        if std::env::var("MESHVIA_REAL_SYSTEM_PROBE").as_deref() != Ok("1") {
            return;
        }
        let system = RealExitSystem::new(
            PathBuf::from("/tmp/meshvia-probe-exit-state.json"),
            PathBuf::from("/tmp/meshvia-probe-exit-events.log"),
        );
        let default = system.default_route().unwrap().expect("default route");
        let dns = system
            .dns_config(&default.interface)
            .unwrap()
            .expect("network service for the default interface");
        println!(
            "default={} gateway={} dns_service={:?} configured={:?} effective={:?}",
            default.interface, default.gateway, dns.service, dns.servers, dns.effective
        );
        assert!(!default.interface.is_empty());
        assert!(!dns.service.is_empty());
    }

    #[test]
    fn scutil_dns_uses_the_interface_resolver_and_excludes_loopback() {
        let sample = "\
DNS configuration\n\
\n\
resolver #1\n\
  search domain[0] : tail409e43.ts.net\n\
  nameserver[0] : 100.100.100.100\n\
  nameserver[1] : fd7a:115c:a1e0::53\n\
  if_index : 41 (utun14)\n\
\n\
resolver #2\n\
  nameserver[0] : 123.249.30.95\n\
  nameserver[1] : 172.20.63.125\n\
  nameserver[2] : 127.0.0.1\n\
  if_index : 10 (en5)\n\
  flags    : Request A records\n\
";
        assert_eq!(
            parse_scutil_dns(sample, "en5"),
            vec!["123.249.30.95".to_owned(), "172.20.63.125".to_owned()]
        );
        assert!(parse_scutil_dns(sample, "en0").is_empty());
    }

    #[test]
    fn a_late_deactivate_cannot_release_a_newer_activation() {
        let system = Arc::new(FakeSystem::new(false));
        let manager = make_manager(system.clone());
        let body = grant_body(
            device(1),
            device(2),
            vec![RoutePrefix::new("203.0.113.10".parse().unwrap(), 32).unwrap()],
        );
        let first = manager
            .activate(
                &make_request(
                    ExitRole::Provider,
                    signed_string(body.clone(), &key()),
                    Vec::new(),
                ),
                &bindings(),
            )
            .unwrap();
        assert!(first.activation_id > 0);

        // A stale control connection retires after the replacement. Even
        // when it reuses the same grant id, its activation id must not match.
        manager
            .deactivate(
                Some(first.activation_id.saturating_sub(1)),
                ExitReleaseMode::Stop,
                "stale",
            )
            .unwrap();
        assert_eq!(
            manager.status().map(|status| status.activation_id),
            Some(first.activation_id)
        );

        manager
            .deactivate(Some(first.activation_id), ExitReleaseMode::Stop, "owned")
            .unwrap();
        assert!(manager.status().is_none());

        let second = manager
            .activate(
                &make_request(ExitRole::Provider, signed_string(body, &key()), Vec::new()),
                &bindings(),
            )
            .unwrap();
        assert!(second.activation_id > first.activation_id);

        manager
            .deactivate(
                Some(first.activation_id),
                ExitReleaseMode::Stop,
                "late first owner",
            )
            .unwrap();
        assert_eq!(
            manager.status().map(|status| status.activation_id),
            Some(second.activation_id)
        );
        manager
            .deactivate(Some(second.activation_id), ExitReleaseMode::Stop, "owned")
            .unwrap();
        assert!(manager.status().is_none());
    }
}
