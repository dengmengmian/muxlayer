//! Single-session lifecycle for the native Darwin TUN helper.
//!
//! Opening a session is a transaction:
//! 1. validate the bounded configuration and physical default routes;
//! 2. create the utun, record the write-ahead journal before any system change;
//! 3. configure/verify the interface, add owned routes (bypass host routes
//!    first, then split-default routes into the utun), register the temporary
//!    system resolver;
//! 4. only then publish the active session.
//!
//! Every failure rolls back what was already applied. Stopping (or the client
//! disconnecting) removes only routes that still belong to this session, drops
//! the temporary resolver and closes the utun fd (which destroys the kernel
//! interface). A conditional recovery report is returned and any conflict
//! keeps the journal for a later safe retry.

use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use meshvia_types::{ErrorCode, MeshError};

use crate::config::{NativeTunAddress, NativeTunConfig};
use crate::journal::{
    read_journal, recover_journal, write_journal, JournalStage, RecoveryReport, TunJournal,
};
use crate::protocol::{HelperStatus, OpenInfo};
use crate::system::{
    route_ownership, DefaultRoute, Family, NativeSystem, RouteLookup, RouteOwnership, RouteSpec,
};

#[async_trait]
pub trait PacketIo: Send {
    async fn read_packet(&mut self) -> Result<Option<Vec<u8>>, MeshError>;
    async fn write_packet(&mut self, packet: &[u8]) -> Result<(), MeshError>;
}

pub trait DnsRegistration: Send {
    fn deactivate(&mut self) -> Result<(), MeshError>;
}

pub trait DnsRegistrar: Send + Sync {
    fn register(
        &self,
        ifname: &str,
        servers: &[IpAddr],
        txn_id: &str,
    ) -> Result<Box<dyn DnsRegistration>, MeshError>;
}

pub struct OpenedUtun {
    pub ifname: String,
    pub reader: Box<dyn PacketIo>,
    pub writer: Box<dyn PacketIo>,
}

pub trait UtunBackend: Send + Sync {
    fn open(&self, mtu: u16) -> Result<OpenedUtun, MeshError>;
}

#[derive(Debug, Default)]
pub struct SessionCounters {
    pub packets_in: AtomicU64,
    pub packets_out: AtomicU64,
    pub bytes_in: AtomicU64,
    pub bytes_out: AtomicU64,
}

impl SessionCounters {
    pub fn record_in(&self, bytes: usize) {
        self.packets_in.fetch_add(1, Ordering::Relaxed);
        self.bytes_in.fetch_add(bytes as u64, Ordering::Relaxed);
    }

    pub fn record_out(&self, bytes: usize) {
        self.packets_out.fetch_add(1, Ordering::Relaxed);
        self.bytes_out.fetch_add(bytes as u64, Ordering::Relaxed);
    }
}

pub struct OpenedSession {
    pub info: OpenInfo,
    pub reader: SharedPacketIo,
    pub writer: SharedPacketIo,
    pub counters: Arc<SessionCounters>,
}

impl std::fmt::Debug for OpenedSession {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("OpenedSession")
            .field("info", &self.info)
            .field("counters", &self.counters)
            .finish_non_exhaustive()
    }
}

/// A utun direction handle shared between the relay task and the session
/// manager so the manager can keep the kernel interface alive for the whole
/// session and release it only after routes and DNS have been restored.
#[derive(Clone)]
pub struct SharedPacketIo {
    inner: Arc<tokio::sync::Mutex<Box<dyn PacketIo>>>,
}

impl SharedPacketIo {
    pub fn new(io: Box<dyn PacketIo>) -> Self {
        Self {
            inner: Arc::new(tokio::sync::Mutex::new(io)),
        }
    }
}

#[async_trait]
impl PacketIo for SharedPacketIo {
    async fn read_packet(&mut self) -> Result<Option<Vec<u8>>, MeshError> {
        self.inner.lock().await.read_packet().await
    }

    async fn write_packet(&mut self, packet: &[u8]) -> Result<(), MeshError> {
        self.inner.lock().await.write_packet(packet).await
    }
}

struct ActiveSession {
    txn_id: String,
    ifname: String,
    config: NativeTunConfig,
    routes: Vec<RouteSpec>,
    dns: Option<Box<dyn DnsRegistration>>,
    started_at_ms: u64,
    counters: Arc<SessionCounters>,
    // Kept only so the utun fd (and interface) stays alive while active.
    reader: SharedPacketIo,
    writer: SharedPacketIo,
}

struct State {
    active: Option<ActiveSession>,
    last_recovery: Option<String>,
}

pub struct SessionManager {
    system: Arc<dyn NativeSystem>,
    dns: Arc<dyn DnsRegistrar>,
    utun: Arc<dyn UtunBackend>,
    journal_path: PathBuf,
    owner_pid: u32,
    owner_started: String,
    state: Mutex<State>,
}

impl SessionManager {
    pub fn new(
        system: Arc<dyn NativeSystem>,
        dns: Arc<dyn DnsRegistrar>,
        utun: Arc<dyn UtunBackend>,
        journal_path: PathBuf,
        owner_pid: u32,
        owner_started: impl Into<String>,
    ) -> Self {
        Self {
            system,
            dns,
            utun,
            journal_path,
            owner_pid,
            owner_started: owner_started.into(),
            state: Mutex::new(State {
                active: None,
                last_recovery: None,
            }),
        }
    }

    // A clean recovery must leave a verifiably empty journal slot. Never
    // overwrite a replacement transaction or treat an inspection error as absence.
    fn require_no_journal(&self) -> Result<(), MeshError> {
        if read_journal(&self.journal_path)?.is_some() {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                "native TUN journal still present after recovery",
            ));
        }
        Ok(())
    }

    /// Startup recovery for a journal left by a previous helper instance.
    pub fn recover_pending(&self) -> Result<RecoveryReport, MeshError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if read_journal(&self.journal_path)?.is_none() {
            return Ok(RecoveryReport::default());
        }
        let report = recover_journal(&self.journal_path, &*self.system)?;
        if report.clean() {
            self.require_no_journal()?;
        }
        state.last_recovery = Some(if report.clean() {
            format!(
                "recovered: removed={} absent={}",
                report.removed.len(),
                report.already_absent.len()
            )
        } else {
            format!("recovery_conflicts={}", report.conflicts.len())
        });
        Ok(report)
    }

    pub fn status(&self) -> Result<HelperStatus, MeshError> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut status = HelperStatus {
            version: crate::config::NATIVE_TUN_VERSION,
            active: state.active.is_some(),
            // An active session owns its journal; "pending" means an
            // unresolved journal was left without a live owner.
            journal_pending: state.active.is_none() && read_journal(&self.journal_path)?.is_some(),
            last_recovery: state.last_recovery.clone(),
            ..HelperStatus::default()
        };
        if let Some(active) = state.active.as_ref() {
            status.txn_id = Some(active.txn_id.clone());
            status.ifname = Some(active.ifname.clone());
            status.mtu = Some(active.config.mtu);
            status.addresses = active.config.addresses();
            status.tunnel_routes = active
                .routes
                .iter()
                .filter(|route| route.interface == active.ifname)
                .map(RouteSpec::describe)
                .collect();
            status.bypass_routes = active
                .routes
                .iter()
                .filter(|route| route.interface != active.ifname)
                .map(RouteSpec::describe)
                .collect();
            status.dns_servers = active.config.dns_servers();
            status.started_at_ms = Some(active.started_at_ms);
            status.packets_in = active.counters.packets_in.load(Ordering::Relaxed);
            status.packets_out = active.counters.packets_out.load(Ordering::Relaxed);
            status.bytes_in = active.counters.bytes_in.load(Ordering::Relaxed);
            status.bytes_out = active.counters.bytes_out.load(Ordering::Relaxed);
        }
        if let Some(health) = crate::health::read_health_status(&self.journal_path)
            .filter(|health| status.txn_id.is_none() || health.txn_id == status.txn_id)
        {
            status.health_state = Some(health.state);
            status.health_detail = Some(health.detail);
            status.health_consecutive_failures = Some(health.consecutive_failures);
        }
        Ok(status)
    }

    /// Production takeover entry point: refuse to open a utun unless the
    /// independent watchdog has published a fresh heartbeat, proving an
    /// out-of-process recovery path exists if this helper or its client dies.
    pub fn open_with_recovery_guard(
        &self,
        config: &NativeTunConfig,
    ) -> Result<OpenedSession, MeshError> {
        let _admission = crate::watchdog::acquire_admission_lock(&self.journal_path)?;
        let now_ms = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|value| value.as_millis() as u64)
            .unwrap_or(0);
        if !crate::watchdog::watchdog_heartbeat_allows_takeover(
            &self.journal_path,
            now_ms,
            crate::watchdog::WATCHDOG_HEARTBEAT_MAX_AGE_MS,
        ) {
            return Err(MeshError::with_context(
                ErrorCode::NativeHostUnavailable,
                "independent watchdog heartbeat is missing/stale or its authorized window expired; refusing native TUN takeover without verified recovery",
            ));
        }
        self.open(config)
    }

    pub fn open(&self, config: &NativeTunConfig) -> Result<OpenedSession, MeshError> {
        config.validate()?;
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(active) = state.active.as_ref() {
            return Err(MeshError::with_context(
                ErrorCode::AlreadyRunning,
                format!(
                    "native TUN session {} is already active on {}",
                    active.txn_id, active.ifname
                ),
            ));
        }
        // Recovery treats only a confirmed missing journal as a no-op.
        let report = recover_journal(&self.journal_path, &*self.system)?;
        if !report.clean() {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!(
                    "unresolved native TUN journal conflicts: {}",
                    report.conflicts.join("; ")
                ),
            ));
        }

        let preflight = self.preflight(config)?;
        let opened = self.utun.open(config.mtu)?;
        let ifname = opened.ifname.clone();
        if !is_valid_utun_name(&ifname) {
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                format!("kernel returned unexpected utun name {ifname:?}"),
            ));
        }
        let reader = SharedPacketIo::new(opened.reader);
        let writer = SharedPacketIo::new(opened.writer);
        let addresses = config.addresses();
        let tunnel_routes: Vec<RouteSpec> = config
            .tunnel_routes()
            .into_iter()
            .map(|(destination, prefix_len)| {
                RouteSpec::tunnel_route(destination, prefix_len, &ifname)
            })
            .collect();
        let mut routes = Vec::new();
        for address in &config.excluded_ips {
            let family = Family::of(*address);
            let default = match family {
                Family::V4 => preflight.default_v4.as_ref(),
                Family::V6 => preflight.default_v6.as_ref(),
            }
            .ok_or_else(|| {
                drop(reader.clone());
                drop(writer.clone());
                MeshError::with_context(
                    ErrorCode::RouteApplyFailed,
                    format!("no physical default route for excluded endpoint {address}"),
                )
            })?;
            let gateway = default.gateway.ok_or_else(|| {
                drop(reader.clone());
                drop(writer.clone());
                MeshError::with_context(
                    ErrorCode::RouteApplyFailed,
                    format!(
                        "physical default route on {} has no gateway for bypass",
                        default.interface
                    ),
                )
            })?;
            routes.push(RouteSpec::bypass_route(
                *address,
                gateway,
                &default.interface,
            ));
        }
        routes.extend(tunnel_routes.iter().cloned());
        // Physical, interface-scoped mirrors of every capture prefix. The
        // gateway's outbound sockets are bound to the physical interface via
        // IP_BOUND_IF; without a same-interface route the kernel selects the
        // global /1 capture route on utunN and connect() fails with
        // ENETUNREACH. Scoped mirrors are visible only to those bound sockets,
        // so unbound system traffic still enters the TUN.
        for tunnel in &tunnel_routes {
            let family = Family::of(tunnel.destination);
            let default = match family {
                Family::V4 => preflight.default_v4.as_ref(),
                Family::V6 => preflight.default_v6.as_ref(),
            };
            if let Some(gateway) = default.and_then(|item| item.gateway) {
                routes.push(RouteSpec::mirror_route(
                    tunnel.destination,
                    tunnel.prefix_len,
                    gateway,
                    &default.expect("checked above").interface,
                ));
            }
        }

        let mut journal = TunJournal::new(
            config.txn_id.clone(),
            self.owner_pid,
            self.owner_started.clone(),
            ifname.clone(),
            addresses.clone(),
            Vec::new(),
        );
        journal.mirror_sources = tunnel_routes.clone();
        journal.capture_routes = config.capture_routes.clone();
        if let Err(error) = write_journal(&self.journal_path, &journal) {
            drop(reader);
            drop(writer);
            return Err(error);
        }
        // A new takeover starts with a clean health record; the watchdog
        // publishes fresh observations while this transaction is active.
        crate::health::clear_health_status(&self.journal_path);
        let fail_open = |error: MeshError,
                         journal: &mut TunJournal,
                         reader: SharedPacketIo,
                         writer: SharedPacketIo|
         -> MeshError {
            let report = self.rollback_failed_open(journal);
            drop(reader);
            drop(writer);
            let detail = if report.clean() {
                String::new()
            } else {
                format!(" (rollback conflicts: {})", report.conflicts.join("; "))
            };
            MeshError::with_context(
                error.code,
                format!(
                    "{}{detail}",
                    error
                        .context
                        .clone()
                        .filter(|value| !value.is_empty())
                        .unwrap_or_else(|| error.code.name().to_owned())
                ),
            )
        };
        if let Err(error) =
            self.configure_and_apply(config, &ifname, &addresses, &routes, &mut journal)
        {
            return Err(fail_open(error, &mut journal, reader, writer));
        }
        let dns = match self
            .dns
            .register(&ifname, &config.dns_servers(), &config.txn_id)
        {
            Ok(dns) => dns,
            Err(error) => {
                let detail = error
                    .context
                    .clone()
                    .unwrap_or_else(|| error.code.name().to_owned());
                let error = fail_open(
                    MeshError::with_context(
                        error.code,
                        format!("registering native TUN resolver failed: {detail}"),
                    ),
                    &mut journal,
                    reader,
                    writer,
                );
                return Err(error);
            }
        };
        journal.stage = JournalStage::Applied;
        journal.conflicts.clear();
        if let Err(error) = write_journal(&self.journal_path, &journal) {
            let report = self.rollback_failed_open(&mut journal);
            drop(dns);
            drop(reader);
            drop(writer);
            if !report.clean() {
                return Err(MeshError::with_context(
                    ErrorCode::TunOpenFailed,
                    format!(
                        "journal update failed and rollback conflicted: {}",
                        report.conflicts.join("; ")
                    ),
                ));
            }
            return Err(error);
        }

        let counters = Arc::new(SessionCounters::default());
        let started_at_ms = journal.created_at_ms;
        let info = OpenInfo {
            txn_id: config.txn_id.clone(),
            ifname: ifname.clone(),
            mtu: config.mtu,
            addresses: addresses.clone(),
            tunnel_routes: tunnel_routes.iter().map(RouteSpec::describe).collect(),
            bypass_routes: routes
                .iter()
                .filter(|route| route.interface != ifname && route.ifscope.is_none())
                .map(RouteSpec::describe)
                .collect(),
            dns_servers: config.dns_servers(),
            started_at_ms,
        };
        state.active = Some(ActiveSession {
            txn_id: config.txn_id.clone(),
            ifname,
            config: config.clone(),
            routes,
            dns: Some(dns),
            started_at_ms,
            counters: counters.clone(),
            reader: reader.clone(),
            writer: writer.clone(),
        });
        state.last_recovery = None;
        Ok(OpenedSession {
            info,
            reader,
            writer,
            counters,
        })
    }

    /// Recovery safety preflight: prove the write-ahead journal target is a
    /// regular, writable location BEFORE opening a utun or changing routes.
    /// If we cannot persist recovery state, we must not take over networking.
    fn check_journal_writable(&self) -> Result<(), MeshError> {
        let path = &self.journal_path;
        self.require_no_journal()?;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!(
                        "preparing journal directory {} failed before takeover: {error}",
                        parent.display()
                    ),
                )
            })?;
            #[cfg(unix)]
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0);
            #[cfg(unix)]
            let probe = parent.join(format!(
                ".journal-writable-probe-{}-{nonce}",
                self.owner_pid
            ));
            #[cfg(unix)]
            {
                use std::io::Write;
                use std::os::unix::fs::OpenOptionsExt;
                let mut file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .mode(0o600)
                    .custom_flags(libc::O_NOFOLLOW)
                    .open(&probe)
                    .map_err(|error| {
                        MeshError::with_context(
                            ErrorCode::PlatformIo,
                            format!(
                                "journal directory {} is not writable before takeover: {error}",
                                parent.display()
                            ),
                        )
                    })?;
                let write_result = file.write_all(b"journal-writable-probe");
                drop(file);
                let _ = std::fs::remove_file(&probe);
                write_result.map_err(|error| {
                    MeshError::with_context(
                        ErrorCode::PlatformIo,
                        format!(
                            "journal directory {} failed a write probe before takeover: {error}",
                            parent.display()
                        ),
                    )
                })?;
            }
        }
        Ok(())
    }

    fn preflight(&self, config: &NativeTunConfig) -> Result<Preflight, MeshError> {
        self.check_journal_writable()?;
        let default_v4 = if config.ipv4.is_some() || config.excluded_ips.iter().any(IpAddr::is_ipv4)
        {
            self.physical_default(Family::V4)?
        } else {
            None
        };
        let default_v6 = if config.ipv6.is_some() || config.excluded_ips.iter().any(IpAddr::is_ipv6)
        {
            self.physical_default(Family::V6)?
        } else {
            None
        };
        if config.ipv4.is_some() && default_v4.is_none() {
            return Err(MeshError::with_context(
                ErrorCode::RouteApplyFailed,
                "no physical IPv4 default route to build a safe bypass",
            ));
        }
        if config.ipv6.is_some() && default_v6.is_none() {
            return Err(MeshError::with_context(
                ErrorCode::RouteApplyFailed,
                "no physical IPv6 default route to build a safe bypass",
            ));
        }
        for address in &config.excluded_ips {
            let family = Family::of(*address);
            let configured = match family {
                Family::V4 => config.ipv4.is_some(),
                Family::V6 => config.ipv6.is_some(),
            };
            if !configured {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!("excluded endpoint {address} belongs to a disabled address family"),
                ));
            }
        }
        // Addresses must not already belong to another interface.
        for address in config.addresses() {
            if let Some((ifname, _)) = self
                .system
                .interface_addresses()?
                .into_iter()
                .find(|(_, current)| *current == address.address)
            {
                return Err(MeshError::with_context(
                    ErrorCode::TunOpenFailed,
                    format!(
                        "refusing to assign {}: already owned by {ifname}",
                        address.address
                    ),
                ));
            }
        }
        // No explicit foreign route may cover a route this session wants.
        for (destination, prefix_len) in config.tunnel_routes() {
            let default = if destination.is_ipv4() {
                default_v4.as_ref()
            } else {
                default_v6.as_ref()
            };
            if let Some(default) = default {
                if let Some(gateway) = default.gateway {
                    let mirror = RouteSpec::mirror_route(
                        destination,
                        prefix_len,
                        gateway,
                        &default.interface,
                    );
                    if !matches!(
                        route_ownership(&*self.system, &mirror)?,
                        RouteOwnership::Absent
                    ) {
                        return Err(MeshError::with_context(
                            ErrorCode::RouteApplyFailed,
                            format!(
                                "cannot establish absence of scoped route {}",
                                mirror.describe()
                            ),
                        ));
                    }
                }
            }
            let probe_route = RouteSpec::tunnel_route(destination, prefix_len, "pending");
            for probe in probe_route.probe_addresses() {
                if let Some(lookup) = self.system.route_lookup(probe)? {
                    if route_is_foreign_explicit(&lookup, prefix_len) {
                        return Err(MeshError::with_context(
                            ErrorCode::RouteApplyFailed,
                            format!(
                                "route {destination}/{prefix_len} conflicts with existing {} route on {}",
                                lookup
                                    .prefix_len
                                    .map(|prefix| format!("/{prefix}"))
                                    .unwrap_or_else(|| "default".to_owned()),
                                lookup.interface
                            ),
                        ));
                    }
                }
            }
        }
        for address in &config.excluded_ips {
            if let Some(lookup) = self.system.route_lookup(*address)? {
                let prefix = if address.is_ipv4() { 32 } else { 128 };
                if route_is_foreign_explicit(&lookup, prefix) {
                    return Err(MeshError::with_context(
                        ErrorCode::RouteApplyFailed,
                        format!(
                            "bypass route for {address} conflicts with existing route on {}",
                            lookup.interface
                        ),
                    ));
                }
            }
        }
        Ok(Preflight {
            default_v4,
            default_v6,
        })
    }

    fn physical_default(&self, family: Family) -> Result<Option<DefaultRoute>, MeshError> {
        match self.system.default_route(family)? {
            None => Ok(None),
            Some(default) if default.is_external_tunnel() => Err(MeshError::with_context(
                ErrorCode::RouteApplyFailed,
                format!(
                    "default route for {:?} belongs to {}; refusing to start native TUN over a third-party tunnel",
                    family, default.interface
                ),
            )),
            Some(default) => Ok(Some(default)),
        }
    }

    fn configure_and_apply(
        &self,
        config: &NativeTunConfig,
        ifname: &str,
        addresses: &[NativeTunAddress],
        routes: &[RouteSpec],
        journal: &mut TunJournal,
    ) -> Result<(), MeshError> {
        self.system
            .configure_interface(ifname, addresses, config.mtu)?;
        self.system
            .verify_interface(ifname, addresses, config.mtu)?;
        // Bypass host routes first: gateway outbound sockets must stay on the
        // physical path before tunnel routes start capturing traffic.
        let (bypass, tunnel): (Vec<&RouteSpec>, Vec<&RouteSpec>) =
            routes.iter().partition(|route| route.interface != ifname);
        for route in bypass.into_iter().chain(tunnel) {
            // Write ahead one operation at a time. A failed add establishes no
            // ownership, even if another process just installed the same route.
            journal.pending_add = Some(route.clone());
            let result = write_journal(&self.journal_path, journal)
                .and_then(|_| self.system.add_route(route));
            journal.pending_add = None;
            result?;
            journal.routes.push(route.clone());
        }
        // Persist the last successful add before commencing DNS registration.
        journal.mirror_sources.clear();
        write_journal(&self.journal_path, journal)
    }

    fn rollback_failed_open(&self, journal: &mut TunJournal) -> RecoveryReport {
        let mut report = journal.release_routes(&*self.system, true);
        if let Err(error) = journal.finish_recovery(&self.journal_path, &report) {
            report.conflicts.push(error.to_string());
        }
        report
    }

    pub fn active_txn_id(&self) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .active
            .as_ref()
            .map(|active| active.txn_id.clone())
    }

    /// Stops whichever session is active; used for signal-driven shutdown of
    /// the single-session helper.
    pub fn cleanup_any(&self) -> Result<RecoveryReport, MeshError> {
        let Some(txn_id) = self.active_txn_id() else {
            return recover_journal(&self.journal_path, &*self.system);
        };
        self.cleanup(&txn_id)
    }

    /// Stops a session. Only the matching `txn_id` may release it. Returns a
    /// conditional recovery report; conflicts keep the journal for retry.
    pub fn cleanup(&self, txn_id: &str) -> Result<RecoveryReport, MeshError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let matches = state
            .active
            .as_ref()
            .is_some_and(|active| active.txn_id == txn_id);
        if !matches {
            // A stale or foreign transaction id must never tear down a newer
            // session. Re-read the pending identity under the same lock.
            if state.active.is_some()
                || read_journal(&self.journal_path)?.is_some_and(|journal| journal.txn_id != txn_id)
            {
                return Err(MeshError::with_context(
                    ErrorCode::NotRunning,
                    "transaction id does not match the active or pending native TUN session",
                ));
            }
            let report = recover_journal(&self.journal_path, &*self.system)?;
            if report.clean() {
                self.require_no_journal()?;
            }
            return Ok(report);
        }
        let active = state.active.take().expect("checked above");
        let ActiveSession {
            ifname,
            routes,
            dns,
            config,
            reader,
            writer,
            ..
        } = active;
        let mut journal = TunJournal::new(
            txn_id,
            self.owner_pid,
            self.owner_started.clone(),
            ifname,
            config.addresses(),
            routes,
        );
        journal.capture_routes = config.capture_routes;
        let mut report = journal.release_routes(&*self.system, true);
        let mut dns = dns;
        if let Some(registration) = dns.as_mut() {
            if let Err(error) = registration.deactivate() {
                report
                    .conflicts
                    .push(format!("DNS resolver cleanup failed: {error}"));
            }
        }
        drop(dns);
        // Drop the manager's handles after routes are gone. If the relay task
        // still holds a clone, the interface is closed when that task ends.
        drop(reader);
        drop(writer);
        journal.finish_recovery(&self.journal_path, &report)?;
        if report.clean() {
            self.require_no_journal()?;
            state.last_recovery = Some(format!(
                "cleanup: removed={} absent={}",
                report.removed.len(),
                report.already_absent.len()
            ));
        } else {
            state.last_recovery = Some(format!("cleanup_conflicts={}", report.conflicts.len()));
        }
        Ok(report)
    }
}

struct Preflight {
    default_v4: Option<DefaultRoute>,
    default_v6: Option<DefaultRoute>,
}

fn route_is_foreign_explicit(lookup: &RouteLookup, wanted_prefix: u8) -> bool {
    if lookup.cloned {
        return false;
    }
    let Some(prefix) = lookup.prefix_len else {
        // An unparsed route covering the probe cannot be proven harmless.
        return !lookup.interface.is_empty();
    };
    if prefix == wanted_prefix {
        return true;
    }
    if prefix == 0 {
        // The physical host default route is the expected baseline; a global
        // default owned by a tunnel stack is not.
        return is_tunnel_interface_name(&lookup.interface);
    }
    // More specific existing routes win by longest-prefix match and are
    // preserved; broader foreign routes are overridden by a more specific
    // capture/bypass prefix only when the host coordinator approved it.
    false
}

fn is_tunnel_interface_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name == "lo0"
        || ["utun", "tun", "tap", "ppp", "ipsec", "gif", "stf", "wg"]
            .iter()
            .any(|prefix| lower.starts_with(prefix))
}

fn is_valid_utun_name(name: &str) -> bool {
    let Some(number) = name.strip_prefix("utun") else {
        return false;
    };
    !number.is_empty()
        && number.len() <= 4
        && number.chars().all(|character| character.is_ascii_digit())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    use crate::config::NativeTunAddress;
    use crate::system::fake::FakeSystem;

    struct DummyIo {
        drops: Arc<AtomicUsize>,
        pair_drops: Arc<AtomicUsize>,
        on_pair_closed: Arc<dyn Fn() + Send + Sync>,
    }

    impl Drop for DummyIo {
        fn drop(&mut self) {
            self.drops.fetch_add(1, Ordering::SeqCst);
            if self.pair_drops.fetch_add(1, Ordering::SeqCst) == 1 {
                (self.on_pair_closed)();
            }
        }
    }

    #[async_trait]
    impl PacketIo for DummyIo {
        async fn read_packet(&mut self) -> Result<Option<Vec<u8>>, MeshError> {
            Ok(None)
        }

        async fn write_packet(&mut self, _packet: &[u8]) -> Result<(), MeshError> {
            Ok(())
        }
    }

    struct FakeUtun {
        opens: Mutex<usize>,
        route_on_open: Mutex<Option<RouteSpec>>,
        drops: Arc<AtomicUsize>,
        system: Arc<FakeSystem>,
    }

    impl FakeUtun {
        fn new(system: Arc<FakeSystem>) -> Self {
            Self {
                opens: Mutex::new(0),
                route_on_open: Mutex::new(None),
                drops: Arc::new(AtomicUsize::new(0)),
                system,
            }
        }
    }

    impl UtunBackend for FakeUtun {
        fn open(&self, _mtu: u16) -> Result<OpenedUtun, MeshError> {
            if let Some(route) = self.route_on_open.lock().unwrap().take() {
                self.system.add_existing_route(route);
            }
            let session = *self.opens.lock().unwrap();
            *self.opens.lock().unwrap() += 1;
            let ifname = format!("utun{}", 7 + session);
            let pair_drops = Arc::new(AtomicUsize::new(0));
            let system = self.system.clone();
            let name = ifname.clone();
            let on_pair_closed = Arc::new(move || {
                system.interfaces.lock().unwrap().remove(&name);
            });
            Ok(OpenedUtun {
                ifname,
                reader: Box::new(DummyIo {
                    drops: self.drops.clone(),
                    pair_drops: pair_drops.clone(),
                    on_pair_closed: on_pair_closed.clone(),
                }),
                writer: Box::new(DummyIo {
                    drops: self.drops.clone(),
                    pair_drops,
                    on_pair_closed,
                }),
            })
        }
    }

    #[derive(Default)]
    struct DnsState {
        registered: Vec<(String, Vec<IpAddr>, String)>,
        deactivated: usize,
    }

    struct FakeDns {
        fail: Mutex<bool>,
    }

    struct FakeDnsHandle {
        state: Arc<Mutex<DnsState>>,
    }

    impl DnsRegistration for FakeDnsHandle {
        fn deactivate(&mut self) -> Result<(), MeshError> {
            self.state.lock().unwrap().deactivated += 1;
            Ok(())
        }
    }

    struct SharedFakeDns {
        inner: Arc<FakeDns>,
        state: Arc<Mutex<DnsState>>,
    }

    impl DnsRegistrar for SharedFakeDns {
        fn register(
            &self,
            ifname: &str,
            servers: &[IpAddr],
            txn_id: &str,
        ) -> Result<Box<dyn DnsRegistration>, MeshError> {
            if *self.inner.fail.lock().unwrap() {
                return Err(MeshError::with_context(
                    ErrorCode::DnsApplyFailed,
                    "injected resolver failure",
                ));
            }
            self.state.lock().unwrap().registered.push((
                ifname.to_owned(),
                servers.to_vec(),
                txn_id.to_owned(),
            ));
            Ok(Box::new(FakeDnsHandle {
                state: self.state.clone(),
            }))
        }
    }

    struct Harness {
        manager: SessionManager,
        system: Arc<FakeSystem>,
        utun: Arc<FakeUtun>,
        dns_state: Arc<Mutex<DnsState>>,
        dns: Arc<SharedFakeDns>,
        journal_path: PathBuf,
        _dir: tempfile::TempDir,
    }

    fn make_harness() -> Harness {
        let dir = tempfile::tempdir().unwrap();
        let journal_path = dir.path().join("native-tun-journal.json");
        let system = Arc::new(FakeSystem::with_physical_default(
            "en1",
            "10.9.9.1",
            Some("2001:db8::1"),
        ));
        let utun = Arc::new(FakeUtun::new(system.clone()));
        let dns_state = Arc::new(Mutex::new(DnsState::default()));
        let dns_inner = Arc::new(FakeDns {
            fail: Mutex::new(false),
        });
        let dns = Arc::new(SharedFakeDns {
            inner: dns_inner,
            state: dns_state.clone(),
        });
        let manager = SessionManager::new(
            system.clone(),
            dns.clone(),
            utun.clone(),
            journal_path.clone(),
            4242,
            "started-now",
        );
        Harness {
            manager,
            system,
            utun,
            dns_state,
            dns,
            journal_path,
            _dir: dir,
        }
    }

    fn full_config() -> NativeTunConfig {
        let mut config = NativeTunConfig::default_config("txn-0123456789abcdef");
        config.excluded_ips = vec![
            "203.0.113.7".parse().unwrap(),
            "2001:db8:ffff::7".parse().unwrap(),
        ];
        config
    }

    #[test]
    fn open_applies_bypass_then_tunnel_routes_and_cleanup_restores_everything() {
        let harness = make_harness();
        let config = full_config();
        let opened = harness.manager.open(&config).unwrap();
        assert_eq!(opened.info.ifname, "utun7");
        assert_eq!(opened.info.bypass_routes.len(), 2);
        assert_eq!(opened.info.tunnel_routes.len(), 4);
        assert_eq!(opened.info.dns_servers, config.dns_servers());

        // Journal was written before routes and marked Applied.
        let journal = read_journal(&harness.journal_path).unwrap().unwrap();
        assert_eq!(journal.stage, JournalStage::Applied);
        assert_eq!(journal.txn_id, config.txn_id);
        assert_eq!(journal.ifname, "utun7");
        assert_eq!(journal.routes.len(), 10);

        // Bypass host routes stay on the physical path; split-default routes
        // point at the utun. The physical default route was never replaced.
        let routes = harness.system.route_strings();
        assert!(routes.contains(&"0.0.0.0/1 dev utun7".to_owned()));
        assert!(routes.contains(&"128.0.0.0/1 dev utun7".to_owned()));
        assert!(routes.contains(&"::/1 dev utun7".to_owned()));
        assert!(routes.contains(&"8000::/1 dev utun7".to_owned()));
        assert!(routes.contains(&"203.0.113.7/32 via 10.9.9.1 dev en1".to_owned()));
        assert!(routes.contains(&"2001:db8:ffff::7/128 via 2001:db8::1 dev en1".to_owned()));
        assert!(routes.contains(&"0.0.0.0/1 via 10.9.9.1 dev en1 ifscope en1".to_owned()));
        assert!(routes.contains(&"128.0.0.0/1 via 10.9.9.1 dev en1 ifscope en1".to_owned()));
        assert!(routes.contains(&"::/1 via 2001:db8::1 dev en1 ifscope en1".to_owned()));
        assert!(routes.contains(&"8000::/1 via 2001:db8::1 dev en1 ifscope en1".to_owned()));
        assert!(!routes.iter().any(|route| route.contains("0.0.0.0/0")));

        // Bypass routes are added before tunnel routes.
        let calls = harness.system.call_log();
        let bypass_add = calls
            .iter()
            .position(|call| call == "add 203.0.113.7/32 via 10.9.9.1 dev en1")
            .unwrap();
        let tunnel_add = calls
            .iter()
            .position(|call| call == "add 0.0.0.0/1 dev utun7")
            .unwrap();
        assert!(bypass_add < tunnel_add);

        let registered = harness.dns_state.lock().unwrap().registered.clone();
        assert_eq!(registered.len(), 1);
        assert_eq!(registered[0].0, "utun7");
        assert_eq!(registered[0].1, config.dns_servers());
        assert_eq!(registered[0].2, config.txn_id);

        let status = harness.manager.status().unwrap();
        assert!(status.active);
        assert_eq!(status.ifname.as_deref(), Some("utun7"));
        assert_eq!(status.mtu, Some(1500));
        assert!(!status.journal_pending);

        // A second session is refused without disturbing the active one.
        let error = harness.manager.open(&config).unwrap_err();
        assert_eq!(error.code, ErrorCode::AlreadyRunning);
        assert!(harness.manager.status().unwrap().active);

        // A stale transaction id must not tear down the active session.
        let error = harness.manager.cleanup("txn-other-00000000").unwrap_err();
        assert_eq!(error.code, ErrorCode::NotRunning);
        assert!(harness.manager.status().unwrap().active);
        assert!(harness.journal_path.exists());

        // Normal cleanup: release relay handles, then cleanup restores routes.
        let counters = opened.counters.clone();
        counters.record_in(60);
        drop(opened);
        let report = harness.manager.cleanup(&config.txn_id).unwrap();
        assert!(report.clean(), "{report:?}");
        assert!(!harness.journal_path.exists());
        assert!(harness.system.routes.lock().unwrap().is_empty());
        assert_eq!(harness.dns_state.lock().unwrap().deactivated, 1);
        assert_eq!(harness.utun.drops.load(Ordering::SeqCst), 2);
        let status = harness.manager.status().unwrap();
        assert!(!status.active);
        assert!(!status.journal_pending);

        // Repeated cleanup is a no-op.
        let again = harness.manager.cleanup_any().unwrap();
        assert!(again.clean());
        assert!(harness.system.routes.lock().unwrap().is_empty());
    }

    #[test]
    fn third_party_default_tunnel_blocks_open_before_creating_utun() {
        let harness = make_harness();
        let system = FakeSystem::default();
        *system.default_v4.lock().unwrap() = Some(DefaultRoute {
            interface: "utun6".to_owned(),
            gateway: Some("100.64.0.1".parse().unwrap()),
        });
        let manager = SessionManager::new(
            Arc::new(system),
            harness.dns.clone(),
            harness.utun.clone(),
            harness.journal_path.clone(),
            1,
            "test",
        );
        let error = manager.open(&full_config()).unwrap_err();
        assert_eq!(error.code, ErrorCode::RouteApplyFailed);
        assert!(error
            .context
            .unwrap_or_default()
            .contains("third-party tunnel"));
        assert_eq!(*harness.utun.opens.lock().unwrap(), 0);
        assert!(!harness.journal_path.exists());
    }

    #[test]
    fn existing_address_or_explicit_route_conflict_is_rejected() {
        let harness = make_harness();
        harness
            .system
            .configure_interface("en9", &[NativeTunAddress::v4()], 1500)
            .unwrap();
        let error = harness.manager.open(&full_config()).unwrap_err();
        assert_eq!(error.code, ErrorCode::TunOpenFailed);
        assert_eq!(*harness.utun.opens.lock().unwrap(), 0);

        let harness = make_harness();
        harness.system.add_existing_route(RouteSpec::tunnel_route(
            "128.0.0.0".parse().unwrap(),
            1,
            "utun9",
        ));
        let error = harness.manager.open(&full_config()).unwrap_err();
        assert_eq!(error.code, ErrorCode::RouteApplyFailed);
        assert_eq!(*harness.utun.opens.lock().unwrap(), 0);
        assert!(!harness.journal_path.exists());
    }

    #[test]
    fn more_specific_third_party_route_is_preserved_and_does_not_block_open() {
        let harness = make_harness();
        harness.system.add_existing_route(RouteSpec::tunnel_route(
            "0.0.0.0".parse().unwrap(),
            8,
            "utun9",
        ));
        harness.manager.open(&full_config()).unwrap();
        let cleanup = harness.manager.cleanup_any().unwrap();
        assert!(cleanup.clean(), "{cleanup:?}");
        let routes = harness.system.route_strings();
        assert_eq!(
            routes,
            vec!["0.0.0.0/8 dev utun9".to_owned()],
            "the more specific third-party route must survive cleanup"
        );
    }

    #[test]
    fn cleanup_reports_conflict_when_every_probe_is_shadowed_by_more_specific_routes() {
        let harness = make_harness();
        harness.manager.open(&full_config()).unwrap();
        for (destination, prefix_len) in [
            ("0.0.0.0".parse::<IpAddr>().unwrap(), 1u8),
            ("128.0.0.0".parse::<IpAddr>().unwrap(), 1u8),
            ("::".parse::<IpAddr>().unwrap(), 1u8),
            ("8000::".parse::<IpAddr>().unwrap(), 1u8),
        ] {
            for probe in
                RouteSpec::tunnel_route(destination, prefix_len, "pending").probe_addresses()
            {
                let max = if probe.is_ipv4() { 32 } else { 128 };
                harness
                    .system
                    .add_existing_route(RouteSpec::tunnel_route(probe, max, "utun9"));
            }
        }
        let report = harness.manager.cleanup_any().unwrap();
        assert!(!report.clean());
        assert!(report
            .conflicts
            .iter()
            .any(|item| item.contains("shadowed")));
        assert!(harness.journal_path.exists());
        assert!(harness
            .system
            .route_strings()
            .iter()
            .any(|route| route.contains("dev utun9")));
    }

    #[test]
    fn selective_capture_config_applies_only_declared_prefixes() {
        let harness = make_harness();
        let mut config = full_config();
        config.ipv6 = None;
        config.excluded_ips.clear();
        config.capture_routes = vec![crate::config::NativeTunCaptureRoute {
            destination: "203.0.113.0".parse().unwrap(),
            prefix_len: 24,
        }];
        let opened = harness.manager.open(&config).unwrap();
        assert_eq!(
            opened.info.tunnel_routes,
            vec!["203.0.113.0/24 dev utun7".to_owned()]
        );
        assert!(harness
            .system
            .route_strings()
            .iter()
            .all(|route| route.contains("203.0.113.0/24")));
        harness.manager.cleanup_any().unwrap();
        assert!(harness.system.routes.lock().unwrap().is_empty());
    }

    #[test]
    fn scoped_mirror_conflict_is_rejected_before_open() {
        let harness = make_harness();
        let mirror = RouteSpec::mirror_route(
            "0.0.0.0".parse().unwrap(),
            1,
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        harness.system.add_existing_route(mirror.clone());
        assert!(harness.manager.open(&full_config()).is_err());
        assert_eq!(harness.system.route_strings(), vec![mirror.describe()]);
        assert_eq!(*harness.utun.opens.lock().unwrap(), 0);
        assert!(harness.system.call_log().is_empty());
        assert!(!harness.journal_path.exists());
    }

    #[test]
    fn failed_add_after_preflight_does_not_rollback_foreign_mirror() {
        let harness = make_harness();
        let mirror = RouteSpec::mirror_route(
            "128.0.0.0".parse().unwrap(),
            1,
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        *harness.utun.route_on_open.lock().unwrap() = Some(mirror.clone());
        assert!(harness.manager.open(&full_config()).is_err());
        assert_eq!(harness.system.route_strings(), vec![mirror.describe()]);
        assert!(!harness
            .system
            .call_log()
            .contains(&format!("delete {}", mirror.describe())));
        assert!(!harness.journal_path.exists());
    }

    #[test]
    fn interrupted_add_recovers_only_confirmed_routes() {
        let harness = make_harness();
        let config = full_config();
        let gateway = "10.9.9.1".parse().unwrap();
        let bypass = RouteSpec::bypass_route(config.excluded_ips[0], gateway, "en1");
        let tunnel = RouteSpec::tunnel_route("0.0.0.0".parse().unwrap(), 1, "utun7");
        let mirror = RouteSpec::mirror_route(tunnel.destination, 1, gateway, "en1");
        let mut journal = TunJournal::new(
            &config.txn_id,
            4242,
            "started-now",
            "utun7",
            config.addresses(),
            vec![],
        );
        journal.mirror_sources = vec![tunnel.clone()];
        harness.system.add_existing_route(mirror.clone());
        let error = harness
            .manager
            .configure_and_apply(
                &config,
                "utun7",
                &config.addresses(),
                &[bypass.clone(), mirror.clone(), tunnel],
                &mut journal,
            )
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::RouteApplyFailed);

        // Crash before in-process rollback. Only the persisted journal survives.
        harness.system.interfaces.lock().unwrap().remove("utun7");
        let recover = || recover_journal(&harness.journal_path, &*harness.system).unwrap();
        let report = recover();
        assert_eq!(report.removed, vec![bypass.describe()]);
        assert!(!report.clean());
        assert_eq!(harness.system.route_strings(), vec![mirror.describe()]);
        assert!(!recover().clean());
        harness.system.routes.lock().unwrap().clear();
        assert!(recover().clean());
        assert!(!harness.journal_path.exists());
    }

    #[test]
    fn partial_route_failure_rolls_back_added_routes_and_closes_utun() {
        let harness = make_harness();
        *harness.system.fail_route_add.lock().unwrap() = Some(2);
        let error = harness.manager.open(&full_config()).unwrap_err();
        assert_eq!(error.code, ErrorCode::RouteApplyFailed);
        assert!(harness.system.routes.lock().unwrap().is_empty());
        assert!(!harness.journal_path.exists());
        assert_eq!(harness.utun.drops.load(Ordering::SeqCst), 2);
        assert!(harness.dns_state.lock().unwrap().registered.is_empty());
        assert!(!harness.manager.status().unwrap().active);
        // The session is still usable after the failed attempt.
        *harness.system.fail_route_add.lock().unwrap() = None;
        harness.manager.open(&full_config()).unwrap();
    }

    #[test]
    fn configure_failure_and_dns_failure_roll_back_cleanly() {
        let harness = make_harness();
        *harness.system.fail_configure.lock().unwrap() = true;
        let error = harness.manager.open(&full_config()).unwrap_err();
        assert_eq!(error.code, ErrorCode::TunOpenFailed);
        assert!(harness.system.routes.lock().unwrap().is_empty());
        assert!(!harness.journal_path.exists());
        assert!(!harness.manager.status().unwrap().active);

        let harness2 = make_harness();
        *harness2.dns.inner.fail.lock().unwrap() = true;
        let error = harness2.manager.open(&full_config()).unwrap_err();
        assert_eq!(error.code, ErrorCode::DnsApplyFailed);
        assert!(harness2.system.routes.lock().unwrap().is_empty());
        assert!(!harness2.journal_path.exists());
        assert!(harness2.dns_state.lock().unwrap().registered.is_empty());
        assert_eq!(harness2.utun.drops.load(Ordering::SeqCst), 2);
        assert!(!harness2.manager.status().unwrap().active);
    }

    #[test]
    fn cleanup_conflict_keeps_foreign_route_and_journal_for_safe_retry() {
        let harness = make_harness();
        harness.manager.open(&full_config()).unwrap();
        // Another application takes over the bypass destination before stop.
        {
            let mut routes = harness.system.routes.lock().unwrap();
            routes.retain(|route| route.destination != "203.0.113.7".parse::<IpAddr>().unwrap());
            routes.push(RouteSpec::bypass_route(
                "203.0.113.7".parse().unwrap(),
                "10.9.9.2".parse().unwrap(),
                "en5",
            ));
        }
        let report = harness.manager.cleanup("txn-0123456789abcdef").unwrap();
        assert!(!report.clean());
        assert!(report
            .conflicts
            .iter()
            .any(|item| item.contains("203.0.113.7")));
        let routes = harness.system.route_strings();
        assert_eq!(
            routes,
            vec!["203.0.113.7/32 via 10.9.9.2 dev en5".to_owned()],
            "foreign route must be preserved; other owned routes removed"
        );
        assert!(harness.journal_path.exists());
        let journal = read_journal(&harness.journal_path).unwrap().unwrap();
        assert_eq!(journal.stage, JournalStage::Conflict);
        assert_eq!(harness.dns_state.lock().unwrap().deactivated, 1);
        assert!(harness.manager.status().unwrap().journal_pending);

        let recreated = RouteSpec::bypass_route(
            "2001:db8:ffff::7".parse().unwrap(),
            "2001:db8::1".parse().unwrap(),
            "en1",
        );
        harness.system.add_existing_route(recreated.clone());
        // A new session cannot start over the unresolved journal.
        let error = harness.manager.open(&full_config()).unwrap_err();
        assert_eq!(error.code, ErrorCode::TunOpenFailed);
        assert!(
            harness
                .system
                .route_strings()
                .contains(&recreated.describe()),
            "retry deleted a previously released bypass"
        );
        assert_eq!(journal.routes.len(), 1);
    }

    #[test]
    fn inaccessible_journal_parent_is_not_an_idle_status() {
        let mut harness = make_harness();
        std::fs::write(&harness.journal_path, b"not a directory").unwrap();
        harness.manager.journal_path.push("journal.json");
        let status = harness.manager.status();
        assert_eq!(status.unwrap_err().code, ErrorCode::PlatformIo);
    }

    #[cfg(unix)]
    #[test]
    fn journal_stat_error_in_writable_directory_prevents_utun_open() {
        let mut harness = make_harness();
        harness.manager.journal_path = harness._dir.path().join("x".repeat(4096));
        let result = harness.manager.open(&full_config());
        assert_eq!(*harness.utun.opens.lock().unwrap(), 0);
        assert_eq!(result.unwrap_err().code, ErrorCode::PlatformIo);
    }

    #[test]
    fn inaccessible_journal_parent_prevents_utun_open() {
        let mut harness = make_harness();
        std::fs::write(&harness.journal_path, b"not a directory").unwrap();
        harness.manager.journal_path.push("journal.json");
        let result = harness.manager.open(&full_config());
        assert_eq!(*harness.utun.opens.lock().unwrap(), 0);
        assert_eq!(result.unwrap_err().code, ErrorCode::PlatformIo);
    }

    #[cfg(unix)]
    #[test]
    fn dangling_journal_is_not_replaced_by_takeover() {
        let harness = make_harness();
        std::os::unix::fs::symlink("missing", &harness.journal_path).unwrap();
        let result = harness.manager.open(&full_config());
        assert_eq!(*harness.utun.opens.lock().unwrap(), 0);
        assert!(harness.journal_path.is_symlink());
        assert_eq!(result.unwrap_err().code, ErrorCode::ControlUnauthorized);
        let status = harness.manager.status();
        assert_eq!(status.unwrap_err().code, ErrorCode::ControlUnauthorized);
    }

    #[test]
    fn startup_without_pending_journal_does_not_claim_a_recovery() {
        let harness = make_harness();
        assert!(harness.manager.recover_pending().unwrap().clean());
        let status = harness.manager.status().unwrap();
        assert!(!status.journal_pending);
        assert!(status.last_recovery.is_none());
    }

    #[test]
    fn late_health_report_for_previous_transaction_is_hidden_during_active_session() {
        let harness = make_harness();
        let opened = harness.manager.open(&full_config()).unwrap();
        crate::health::write_health_status(
            &harness.journal_path,
            &crate::health::WatchdogHealthStatus {
                state: "recovered".to_owned(),
                detail: "previous session".to_owned(),
                txn_id: Some("txn-previous".to_owned()),
                consecutive_failures: 3,
                updated_at_ms: 1,
            },
        )
        .unwrap();
        let status = harness.manager.status().unwrap();
        assert_eq!(status.health_state, None);
        assert!(harness
            .manager
            .cleanup(&opened.info.txn_id)
            .unwrap()
            .clean());
    }

    #[test]
    #[cfg(unix)]
    fn failed_cleanup_journal_removal_never_reports_success() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return;
        }
        let harness = make_harness();
        let opened = harness.manager.open(&full_config()).unwrap();
        let dir = harness._dir.path();
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o500)).unwrap();
        let result = harness.manager.cleanup(&opened.info.txn_id);
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_err());
        assert!(harness.manager.status().unwrap().journal_pending);
        assert!(harness.manager.status().unwrap().last_recovery.is_none());
        drop(opened);
        assert!(harness.manager.recover_pending().unwrap().clean());
        assert!(!harness.manager.status().unwrap().journal_pending);
    }

    #[test]
    fn targeted_recovery_must_not_clean_a_replacement_pending_transaction() {
        let harness = make_harness();
        let route = RouteSpec::bypass_route(
            "203.0.113.7".parse().unwrap(),
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        harness.system.add_route(&route).unwrap();
        write_journal(
            &harness.journal_path,
            &TunJournal::new(
                "txn-replacement",
                999,
                "old",
                "utun7",
                vec![NativeTunAddress::v4()],
                vec![route],
            ),
        )
        .unwrap();
        let before = std::fs::read(&harness.journal_path).unwrap();
        assert!(harness.manager.cleanup("txn-previous").is_err());
        assert_eq!(std::fs::read(&harness.journal_path).unwrap(), before);
        let report = harness.manager.cleanup("txn-replacement").unwrap();
        assert_eq!(report.removed.len(), 1);
        assert!(!harness.journal_path.exists());
        assert!(harness.manager.cleanup("txn-replacement").unwrap().clean());
    }

    #[test]
    fn startup_recovery_cleans_a_dead_helpers_journal() {
        let harness = make_harness();
        let routes = vec![
            RouteSpec::bypass_route(
                "203.0.113.7".parse().unwrap(),
                "10.9.9.1".parse().unwrap(),
                "en1",
            ),
            RouteSpec::tunnel_route("0.0.0.0".parse().unwrap(), 1, "utun7"),
        ];
        harness.system.add_route(&routes[0]).unwrap();
        write_journal(
            &harness.journal_path,
            &TunJournal::new(
                "txn-deadbeef012345",
                999,
                "old",
                "utun7",
                vec![NativeTunAddress::v4()],
                routes,
            ),
        )
        .unwrap();
        let report = harness.manager.recover_pending().unwrap();
        assert!(report.clean(), "{report:?}");
        assert_eq!(report.removed.len(), 1);
        assert!(!harness.journal_path.exists());
        let status = harness.manager.status().unwrap();
        assert!(!status.journal_pending);
        assert!(status.last_recovery.unwrap().starts_with("recovered:"));
    }

    #[test]
    fn excluded_endpoint_in_a_disabled_family_is_rejected() {
        let harness = make_harness();
        let mut config = NativeTunConfig::default_config("txn-0123456789abcdef");
        config.ipv6 = None;
        config.excluded_ips = vec!["2001:db8:ffff::7".parse().unwrap()];
        let error = harness.manager.open(&config).unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidConfiguration);
        assert_eq!(*harness.utun.opens.lock().unwrap(), 0);
    }
    #[test]
    fn journal_write_permission_is_checked_before_opening_the_utun() {
        let harness = make_harness();
        let blocker = harness._dir.path().join("not-a-directory");
        std::fs::write(&blocker, b"blocker").unwrap();
        let manager = SessionManager::new(
            harness.system.clone(),
            harness.dns.clone(),
            harness.utun.clone(),
            blocker.join("native-tun-journal.json"),
            4242,
            "started-now",
        );
        let error = manager.open(&full_config()).unwrap_err();
        assert_eq!(error.code, ErrorCode::PlatformIo, "{error:?}");
        let opened = *harness.utun.opens.lock().unwrap();
        assert_eq!(
            opened, 0,
            "journal preflight must run before opening the utun"
        );
        assert!(harness.system.route_strings().is_empty());
    }

    #[test]
    fn emergency_admission_lock_prevents_replacement_during_owner_shutdown() {
        let harness = make_harness();
        crate::watchdog::write_watchdog_heartbeat(&harness.journal_path, None).unwrap();
        let admission = crate::watchdog::try_acquire_journal_lock(
            &harness.journal_path.with_extension("admission.lock"),
        )
        .unwrap()
        .unwrap();
        let result = harness.manager.open_with_recovery_guard(&full_config());
        assert!(
            result.is_err(),
            "new session opened during emergency shutdown"
        );
        assert_eq!(*harness.utun.opens.lock().unwrap(), 0);
        drop(admission);
        let opened = harness
            .manager
            .open_with_recovery_guard(&full_config())
            .unwrap();
        assert!(harness
            .manager
            .cleanup(&opened.info.txn_id)
            .unwrap()
            .clean());
    }

    #[test]
    fn fresh_watchdog_heartbeat_is_required_before_takeover() {
        let harness = make_harness();
        let error = harness
            .manager
            .open_with_recovery_guard(&full_config())
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::NativeHostUnavailable, "{error:?}");
        assert_eq!(*harness.utun.opens.lock().unwrap(), 0);
        assert!(harness.system.route_strings().is_empty());
        crate::watchdog::write_watchdog_heartbeat(&harness.journal_path, None).unwrap();
        let opened = harness
            .manager
            .open_with_recovery_guard(&full_config())
            .unwrap();
        assert_eq!(opened.info.ifname, "utun7");
        let report = harness.manager.cleanup(&opened.info.txn_id).unwrap();
        assert!(report.clean(), "{report:?}");
    }

    #[test]
    fn expired_authorization_window_heartbeat_blocks_new_takeover() {
        let harness = make_harness();
        crate::watchdog::write_watchdog_heartbeat(&harness.journal_path, Some(1)).unwrap();
        let error = harness
            .manager
            .open_with_recovery_guard(&full_config())
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::NativeHostUnavailable, "{error:?}");
        assert_eq!(*harness.utun.opens.lock().unwrap(), 0);
        assert!(harness.system.route_strings().is_empty());
    }
    #[test]
    fn helper_status_exposes_watchdog_health_and_new_open_clears_stale_health() {
        let harness = make_harness();
        crate::health::write_health_status(
            &harness.journal_path,
            &crate::health::WatchdogHealthStatus {
                state: "recovered".to_owned(),
                detail: "previous automatic recovery".to_owned(),
                txn_id: Some("txn-previous".to_owned()),
                consecutive_failures: 3,
                updated_at_ms: 1,
            },
        )
        .unwrap();
        let status = harness.manager.status().unwrap();
        assert_eq!(status.health_state.as_deref(), Some("recovered"));
        assert_eq!(
            status.health_detail.as_deref(),
            Some("previous automatic recovery")
        );
        assert_eq!(status.health_consecutive_failures, Some(3));
        crate::watchdog::write_watchdog_heartbeat(&harness.journal_path, None).unwrap();
        let opened = harness
            .manager
            .open_with_recovery_guard(&full_config())
            .unwrap();
        assert_eq!(harness.manager.status().unwrap().health_state, None);
        let report = harness.manager.cleanup(&opened.info.txn_id).unwrap();
        assert!(report.clean(), "{report:?}");
    }
}
