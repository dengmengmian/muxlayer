//! Write-ahead journal for a native TUN session's system route changes.
//!
//! The helper writes this journal (0600, atomic replace) before touching any
//! system route and removes it only after every owned route has been reverted.
//! Recovery is conditional: a route is deleted only when the kernel still
//! reports it as the exact route this session installed. A route now pointing
//! at another interface is a third-party conflict and is left untouched.
//!
//! DNS is registered through a session-scoped SystemConfiguration temporary
//! value; macOS removes it when the helper exits or closes the session, so
//! there is no persistent DNS snapshot to overwrite during recovery.

use std::net::IpAddr;
use std::path::{Path, PathBuf};

use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};

use crate::config::NativeTunAddress;
use crate::protocol::now_ms;
use crate::system::{
    route_ownership_with_peers, NativeSystem, RouteDeleteOutcome, RouteOwnership, RouteSpec,
};

pub const JOURNAL_VERSION: u16 = 1;
pub const DEFAULT_JOURNAL_PATH: &str =
    "/Library/Application Support/MuxLayer/native-tun-journal.json";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum JournalStage {
    /// Written before any system modification; recovery treats everything in
    /// `routes` as possibly installed.
    Applying,
    /// All routes and DNS are active.
    Applied,
    /// Cleanup started or failed part-way; recovery must retry.
    Restoring,
    /// A conflict prevented complete recovery; kept for operator inspection.
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TunJournal {
    pub version: u16,
    pub txn_id: String,
    pub owner_pid: u32,
    pub owner_started: String,
    pub created_at_ms: u64,
    pub ifname: String,
    pub addresses: Vec<NativeTunAddress>,
    pub routes: Vec<RouteSpec>,
    /// An interrupted add may have collided with another owner's route.
    /// This is only an intent, never authority to delete a matching route.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub(crate) pending_add: Option<RouteSpec>,
    /// Validation only. A scoped mirror may be installed before its tunnel
    /// route, or remain pending after the tunnel route was released.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub(crate) mirror_sources: Vec<RouteSpec>,
    /// Selective Capture prefixes for this session (empty = split-default).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub capture_routes: Vec<crate::config::NativeTunCaptureRoute>,
    pub dns_mode: String,
    pub stage: JournalStage,
    #[serde(default)]
    pub conflicts: Vec<String>,
    pub updated_at_ms: u64,
}

impl TunJournal {
    pub fn new(
        txn_id: impl Into<String>,
        owner_pid: u32,
        owner_started: impl Into<String>,
        ifname: impl Into<String>,
        addresses: Vec<NativeTunAddress>,
        routes: Vec<RouteSpec>,
    ) -> Self {
        let now = now_ms();
        Self {
            version: JOURNAL_VERSION,
            txn_id: txn_id.into(),
            owner_pid,
            owner_started: owner_started.into(),
            created_at_ms: now,
            ifname: ifname.into(),
            addresses,
            routes,
            pending_add: None,
            mirror_sources: Vec::new(),
            capture_routes: Vec::new(),
            dns_mode: "system_configuration_temporary".to_owned(),
            stage: JournalStage::Applying,
            conflicts: Vec::new(),
            updated_at_ms: now,
        }
    }

    pub fn validate(&self) -> Result<(), MeshError> {
        if self.version != JOURNAL_VERSION {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!("unsupported native TUN journal version {}", self.version),
            ));
        }
        crate::config::validate_txn_id(&self.txn_id)?;
        if self.owner_pid == 0 || self.owner_started.trim().is_empty() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "journal is missing owner pid/process start identity",
            ));
        }
        let suffix = self.ifname.strip_prefix("utun").unwrap_or("");
        if suffix.is_empty() || !suffix.chars().all(|character| character.is_ascii_digit()) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "journal interface is not a kernel utunN name",
            ));
        }
        if self.dns_mode != "system_configuration_temporary" {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "journal DNS mode is not the session-scoped temporary resolver",
            ));
        }
        if self.addresses.is_empty() || self.addresses.iter().any(|address| !address.is_valid()) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "journal addresses are missing or outside the dedicated tunnel ranges",
            ));
        }
        for route in &self.capture_routes {
            route.validate().map_err(|error| {
                MeshError::with_context(
                    ErrorCode::InvalidConfiguration,
                    format!(
                        "journal capture route invalid: {}",
                        error.context.unwrap_or_else(|| format!("{:?}", error.code))
                    ),
                )
            })?;
        }
        if self.capture_routes.len() > crate::config::MAX_CAPTURE_ROUTES {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "journal has too many capture routes",
            ));
        }
        if self.mirror_sources.iter().any(|source| {
            source.interface != self.ifname || source.ifscope.is_some() || source.gateway.is_some()
        }) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidRoute,
                "invalid capture reference for scoped mirror",
            ));
        }
        for route in self
            .routes
            .iter()
            .chain(&self.pending_add)
            .chain(&self.mirror_sources)
        {
            route.validate()?;
            if route.interface == self.ifname {
                let split_default = match (route.destination, route.prefix_len) {
                    (IpAddr::V4(address), 1) => {
                        address == std::net::Ipv4Addr::new(0, 0, 0, 0)
                            || address == std::net::Ipv4Addr::new(128, 0, 0, 0)
                    }
                    (IpAddr::V6(address), 1) => {
                        address == std::net::Ipv6Addr::UNSPECIFIED
                            || address == std::net::Ipv6Addr::new(0x8000, 0, 0, 0, 0, 0, 0, 0)
                    }
                    _ => false,
                };
                let captured = self.capture_routes.iter().any(|capture| {
                    capture.destination == route.destination
                        && capture.prefix_len == route.prefix_len
                });
                if route.gateway.is_some() || !(split_default || captured) {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidRoute,
                        "journal tunnel route is not one of the session's owned capture prefixes",
                    ));
                }
            } else if let Some(scope) = route.ifscope.as_deref() {
                let gateway = route.gateway.ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidRoute,
                        "journal mirror route has no physical gateway",
                    )
                })?;
                let mirrors_owned_capture =
                    self.routes
                        .iter()
                        .chain(&self.mirror_sources)
                        .any(|tunnel| {
                            tunnel.interface == self.ifname
                                && tunnel.gateway.is_none()
                                && tunnel.ifscope.is_none()
                                && tunnel.destination == route.destination
                                && tunnel.prefix_len == route.prefix_len
                        });
                if route.interface.starts_with("utun")
                    || route.interface == "lo0"
                    || scope != route.interface
                    || !mirrors_owned_capture
                    || gateway.is_ipv4() != route.destination.is_ipv4()
                    || !crate::config::is_valid_bypass_address(&gateway)
                {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidRoute,
                        "journal mirror route must mirror one owned capture prefix through a physical interface",
                    ));
                }
            } else {
                let max = if route.destination.is_ipv4() { 32 } else { 128 };
                let gateway = route.gateway.ok_or_else(|| {
                    MeshError::with_context(
                        ErrorCode::InvalidRoute,
                        "journal bypass route has no physical gateway",
                    )
                })?;
                if route.interface.starts_with("utun")
                    || route.interface == "lo0"
                    || route.prefix_len != max
                    || !crate::config::is_valid_bypass_address(&route.destination)
                    || !crate::config::is_valid_bypass_address(&gateway)
                {
                    return Err(MeshError::with_context(
                        ErrorCode::InvalidRoute,
                        "journal bypass route must be a host route through a physical interface",
                    ));
                }
            }
        }
        Ok(())
    }
}

pub fn default_journal_path() -> PathBuf {
    PathBuf::from(DEFAULT_JOURNAL_PATH)
}

pub fn write_journal(path: &Path, journal: &TunJournal) -> Result<(), MeshError> {
    let mut journal = journal.clone();
    journal.updated_at_ms = now_ms();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!(
                    "creating journal directory {} failed: {error}",
                    parent.display()
                ),
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(parent, std::fs::Permissions::from_mode(0o700));
        }
    }
    let bytes = serde_json::to_vec_pretty(&journal)
        .map_err(|error| MeshError::with_context(ErrorCode::InternalError, error.to_string()))?;
    // Refuse a symlink at the journal path instead of replacing/following it.
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        if meta.file_type().is_symlink() {
            return Err(MeshError::with_context(
                ErrorCode::ControlUnauthorized,
                format!("journal {} is a symlink; refusing to write", path.display()),
            ));
        }
    }
    let temporary = path.with_extension("json.tmp");
    if let Ok(meta) = std::fs::symlink_metadata(&temporary) {
        if meta.file_type().is_symlink() {
            return Err(MeshError::with_context(
                ErrorCode::ControlUnauthorized,
                format!(
                    "journal temp path {} is a symlink; refusing to write",
                    temporary.display()
                ),
            ));
        }
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&temporary)
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("creating journal temp file failed: {error}"),
                )
            })?;
        file.write_all(&bytes).map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("writing journal temp file failed: {error}"),
            )
        })?;
        file.sync_all().map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("syncing journal temp file failed: {error}"),
            )
        })?;
    }
    #[cfg(not(unix))]
    std::fs::write(&temporary, &bytes).map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("writing journal failed: {error}"),
        )
    })?;
    std::fs::rename(&temporary, path).map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("replacing journal {} failed: {error}", path.display()),
        )
    })
}

pub fn read_journal(path: &Path) -> Result<Option<TunJournal>, MeshError> {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("stat journal {} failed: {error}", path.display()),
            ))
        }
    };
    if !meta.is_file() {
        return Err(MeshError::with_context(
            ErrorCode::ControlUnauthorized,
            format!(
                "journal {} is not a regular file; refusing to read",
                path.display()
            ),
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o077 != 0 {
            return Err(MeshError::with_context(
                ErrorCode::ControlUnauthorized,
                format!(
                    "journal {} has unsafe permissions {:o}; expected 0600",
                    path.display(),
                    meta.permissions().mode() & 0o777
                ),
            ));
        }
    }
    let bytes = match std::fs::read(path) {
        Ok(bytes) => bytes,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => {
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("reading journal {} failed: {error}", path.display()),
            ))
        }
    };
    let journal: TunJournal = serde_json::from_slice(&bytes).map_err(|error| {
        MeshError::with_context(
            ErrorCode::InvalidConfiguration,
            format!(
                "journal {} is invalid JSON; refusing to guess: {error}",
                path.display()
            ),
        )
    })?;
    journal.validate()?;
    Ok(Some(journal))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RecoveryReport {
    pub removed: Vec<String>,
    pub already_absent: Vec<String>,
    pub conflicts: Vec<String>,
}

impl RecoveryReport {
    pub fn clean(&self) -> bool {
        self.conflicts.is_empty()
    }
}

/// Conditionally removes routes recorded in the journal. The journal is kept
/// on conflict/failure and removed only when every route is verified absent.
pub fn recover_journal(
    path: &Path,
    system: &dyn NativeSystem,
) -> Result<RecoveryReport, MeshError> {
    let Some(journal) = read_journal(path)? else {
        return Ok(RecoveryReport::default());
    };
    // If the recorded interface still exists with the recorded addresses, a
    // live tunnel may still own it (or the kernel refused to release it). Do
    // not delete anything; fail closed and keep the journal.
    if system.interface_exists(&journal.ifname) {
        let addresses = system.interface_addresses()?;
        let still_owns = journal.addresses.iter().all(|recorded| {
            addresses
                .iter()
                .any(|(name, address)| name == &journal.ifname && *address == recorded.address)
        });
        if still_owns {
            let mut updated = journal.clone();
            updated.stage = JournalStage::Conflict;
            updated.conflicts = vec![format!(
                "interface {} still exists with the recorded addresses; refusing to remove its routes",
                journal.ifname
            )];
            write_journal(path, &updated)?;
            return Err(MeshError::with_context(
                ErrorCode::TunOpenFailed,
                updated.conflicts.join("; "),
            ));
        }
    }
    let mut journal = journal;
    let report = journal.release_routes(system, false);
    journal.finish_recovery(path, &report)?;
    Ok(report)
}

impl TunJournal {
    /// Both live rollback and crash recovery retire confirmed removals and
    /// absences. A retry must never reclaim a subsequently recreated route.
    pub(crate) fn release_routes(
        &mut self,
        system: &dyn NativeSystem,
        live: bool,
    ) -> RecoveryReport {
        let mut report = RecoveryReport::default();
        let mut pending = Vec::new();
        let mut pending_add = None;
        // Tear down capture routes on the tunnel before their physical
        // interface-scoped mirrors. With the mirrors still present, a scoped
        // probe for a removed mirror can lose the en1 fallback; with the
        // capture routes gone, the mirror removal probe falls back to the
        // ordinary physical default route. Order within each group stays
        // reverse-add order, and bypass routes are released last so the
        // gateway keeps its physical path for as long as possible.
        let mut ordered: Vec<&RouteSpec> = self.routes.iter().rev().collect();
        ordered.sort_by_key(|route| route.interface != self.ifname);
        let owned_peers = self.routes.clone();
        for route in self.pending_add.iter().chain(ordered) {
            // An unconfirmed add and a reused utun name are observation-only.
            let unconfirmed = self.pending_add.as_ref() == Some(route);
            let observe_only = if unconfirmed {
                Some("route add was never confirmed; route ownership is unknown")
            } else if !live
                && route.interface == self.ifname
                && system.interface_exists(&self.ifname)
            {
                Some("utun name has been reused; route ownership is unknown")
            } else {
                None
            };
            let outcome = if let Some(reason) = observe_only {
                route_ownership_with_peers(system, route, &owned_peers).map(|ownership| {
                    match ownership {
                        RouteOwnership::Absent => RouteDeleteOutcome::AlreadyAbsent,
                        RouteOwnership::Conflict(reason) => RouteDeleteOutcome::Conflict(reason),
                        RouteOwnership::Owned => RouteDeleteOutcome::Conflict(reason.to_owned()),
                    }
                })
            } else {
                system.delete_route_if_owned(route, &owned_peers)
            };
            let reason = match outcome {
                Ok(RouteDeleteOutcome::Removed) => {
                    report.removed.push(route.describe());
                    continue;
                }
                Ok(RouteDeleteOutcome::AlreadyAbsent) => {
                    report.already_absent.push(route.describe());
                    continue;
                }
                Ok(RouteDeleteOutcome::Conflict(reason)) => reason,
                Err(error) => error.to_string(),
            };
            if unconfirmed {
                pending_add = Some(route.clone());
            } else {
                pending.push(route.clone());
            }
            report
                .conflicts
                .push(format!("{}: {reason}", route.describe()));
        }
        self.pending_add = pending_add;
        pending.reverse();
        let mut sources = std::mem::replace(&mut self.routes, pending);
        sources.append(&mut self.mirror_sources);
        sources.retain(|source| {
            source.interface == self.ifname
                && !self.routes.contains(source)
                && self.routes.iter().chain(&self.pending_add).any(|route| {
                    route.ifscope.is_some()
                        && route.destination == source.destination
                        && route.prefix_len == source.prefix_len
                })
        });
        self.mirror_sources = sources;
        report
    }

    pub(crate) fn finish_recovery(
        &mut self,
        path: &Path,
        report: &RecoveryReport,
    ) -> Result<(), MeshError> {
        if report.clean() {
            return remove_recovered_journal(path);
        }
        self.stage = JournalStage::Conflict;
        self.conflicts = report.conflicts.clone();
        write_journal(path, self)
    }
}

pub(crate) fn remove_recovered_journal(path: &Path) -> Result<(), MeshError> {
    std::fs::remove_file(path).map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!(
                "removing recovered journal {} failed: {error}",
                path.display()
            ),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::system::fake::FakeSystem;

    fn sample_journal(routes: Vec<RouteSpec>) -> TunJournal {
        TunJournal::new(
            "txn-0123456789abcdef",
            4242,
            "Mon Dec 24 00:00:00 2026",
            "utun7",
            vec![NativeTunAddress::v4(), NativeTunAddress::v6()],
            routes,
        )
    }

    fn sample_routes() -> Vec<RouteSpec> {
        vec![
            RouteSpec::tunnel_route("0.0.0.0".parse().unwrap(), 1, "utun7"),
            RouteSpec::tunnel_route("128.0.0.0".parse().unwrap(), 1, "utun7"),
            RouteSpec::bypass_route(
                "203.0.113.7".parse().unwrap(),
                "10.9.9.1".parse().unwrap(),
                "en1",
            ),
        ]
    }

    #[test]
    #[cfg(unix)]
    fn nonregular_journal_is_rejected_before_read() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(
            read_journal(dir.path()).unwrap_err().code,
            ErrorCode::ControlUnauthorized
        );
    }

    #[test]
    fn journal_round_trips_with_private_permissions() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("native-tun-journal.json");
        let journal = sample_journal(sample_routes());
        write_journal(&path, &journal).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        let read = read_journal(&path).unwrap().unwrap();
        assert_eq!(read.txn_id, journal.txn_id);
        assert_eq!(read.routes, journal.routes);
    }

    #[test]
    fn journal_validates_scoped_mirror_routes_against_owned_capture_prefix() {
        let mut routes = sample_routes();
        routes.push(RouteSpec::mirror_route(
            "0.0.0.0".parse().unwrap(),
            1,
            "10.9.9.1".parse().unwrap(),
            "en1",
        ));
        let journal = sample_journal(routes);
        assert!(journal.validate().is_ok());
        let mut orphan = sample_journal(vec![RouteSpec::mirror_route(
            "203.0.113.0".parse().unwrap(),
            24,
            "10.9.9.1".parse().unwrap(),
            "en1",
        )]);
        assert!(orphan.validate().is_err());
        orphan.stage = JournalStage::Applied;
    }

    #[test]
    #[cfg(unix)]
    fn journal_removal_failure_is_retryable_and_never_reports_clean() {
        use std::os::unix::fs::PermissionsExt;
        if unsafe { libc::geteuid() } == 0 {
            return; // root bypasses directory write restrictions
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        let system = FakeSystem::default();
        write_journal(&path, &sample_journal(vec![])).unwrap();
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o500)).unwrap();
        let result = recover_journal(&path, &system);
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
        assert!(result.is_err(), "a pending journal was reported as cleared");
        assert!(path.exists());
        assert!(recover_journal(&path, &system).unwrap().clean());
        assert!(!path.exists());
    }

    #[test]
    fn live_cleanup_removes_capture_routes_before_their_scoped_mirrors() {
        let system = FakeSystem::with_physical_default("en1", "10.9.9.1", None);
        let tunnel0 = RouteSpec::tunnel_route("0.0.0.0".parse().unwrap(), 1, "utun7");
        let tunnel128 = RouteSpec::tunnel_route("128.0.0.0".parse().unwrap(), 1, "utun7");
        let mirror0 = RouteSpec::mirror_route(
            "0.0.0.0".parse().unwrap(),
            1,
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        let mirror128 = RouteSpec::mirror_route(
            "128.0.0.0".parse().unwrap(),
            1,
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        let bypass = RouteSpec::bypass_route(
            "203.0.113.7".parse().unwrap(),
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        let routes = vec![
            bypass.clone(),
            tunnel0.clone(),
            tunnel128.clone(),
            mirror0.clone(),
            mirror128.clone(),
        ];
        for route in &routes {
            system.add_route(route).unwrap();
        }
        system.calls.lock().unwrap().clear();
        let mut journal = sample_journal(routes);
        let report = journal.release_routes(&system, true);
        assert!(report.clean(), "{report:?}");
        let calls = system.call_log();
        let deletes: Vec<&String> = calls
            .iter()
            .filter(|call| call.starts_with("delete "))
            .collect();
        let last_tunnel = deletes
            .iter()
            .rposition(|call| call.contains("dev utun7"))
            .expect("capture route deletion missing");
        let first_mirror = deletes
            .iter()
            .position(|call| call.contains("ifscope en1"))
            .expect("mirror route deletion missing");
        assert!(
            last_tunnel < first_mirror,
            "mirrors were deleted while capture routes still existed: {calls:?}"
        );
    }

    #[test]
    fn recovery_removes_only_owned_routes_and_is_idempotent() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        let routes = sample_routes();
        let system = FakeSystem::with_physical_default("en1", "10.9.9.1", None);
        for route in &routes {
            system.add_route(route).unwrap();
        }
        // utun disappeared with the dead helper; simulate that by removing its
        // interface and tunnel routes from the kernel table while bypass stays.
        system
            .routes
            .lock()
            .unwrap()
            .retain(|route| route.interface != "utun7");
        write_journal(&path, &sample_journal(routes.clone())).unwrap();

        let report = recover_journal(&path, &system).unwrap();
        assert!(report.clean(), "{report:?}");
        assert!(!path.exists());
        assert!(system.routes.lock().unwrap().is_empty());
        // Repeating recovery is a no-op.
        let again = recover_journal(&path, &system).unwrap();
        assert!(again.clean());
        assert!(again.removed.is_empty());
    }

    #[test]
    fn recovery_finds_scoped_mirror_when_first_probe_is_shadowed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        let system = FakeSystem::with_physical_default("en1", "10.9.9.1", None);
        let tunnel = sample_routes().remove(0);
        let mirror = RouteSpec::mirror_route(
            tunnel.destination,
            tunnel.prefix_len,
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        let foreign = RouteSpec::mirror_route(
            mirror.probe_address(),
            32,
            "10.9.9.2".parse().unwrap(),
            "en1",
        );
        system.add_existing_route(mirror.clone());
        system.add_existing_route(foreign.clone());
        write_journal(&path, &sample_journal(vec![tunnel, mirror.clone()])).unwrap();

        let report = recover_journal(&path, &system).unwrap();
        assert!(report.clean(), "{report:?}");
        assert_eq!(report.removed, vec![mirror.describe()]);
        assert_eq!(*system.routes.lock().unwrap(), vec![foreign]);
        assert!(!path.exists());
    }

    #[test]
    fn recovery_retains_journal_when_all_probes_are_shadowed() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        let system = FakeSystem::default();
        let route = sample_routes().remove(0);
        system.add_existing_route(route.clone());
        for address in route.probe_addresses() {
            system.add_existing_route(RouteSpec::tunnel_route(address, 32, "utun9"));
        }
        let before = system.route_strings();
        write_journal(&path, &sample_journal(vec![route.clone()])).unwrap();

        let report = recover_journal(&path, &system).unwrap();
        assert!(
            !report.clean(),
            "shadowed route reported absent: {report:?}"
        );
        assert_eq!(system.route_strings(), before);
        assert_eq!(
            read_journal(&path).unwrap().unwrap().stage,
            JournalStage::Conflict
        );

        // Once a probe becomes visible, a retry removes only our route.
        system.routes.lock().unwrap().pop();
        let retry = recover_journal(&path, &system).unwrap();
        assert!(retry.clean(), "{retry:?}");
        assert_eq!(retry.removed, vec![route.describe()]);
        assert!(!path.exists());
    }

    #[test]
    fn recovery_keeps_route_that_now_belongs_to_another_application() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        let bypass = RouteSpec::bypass_route(
            "203.0.113.7".parse().unwrap(),
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        let system = FakeSystem::with_physical_default("en1", "10.9.9.1", None);
        // The route now points at another interface/gateway.
        system
            .add_route(&RouteSpec::bypass_route(
                "203.0.113.7".parse().unwrap(),
                "10.9.9.2".parse().unwrap(),
                "en5",
            ))
            .unwrap();
        write_journal(&path, &sample_journal(vec![bypass.clone()])).unwrap();

        let report = recover_journal(&path, &system).unwrap();
        assert!(!report.clean());
        assert!(path.exists());
        assert_eq!(
            system.routes.lock().unwrap().as_slice(),
            &[RouteSpec::bypass_route(
                "203.0.113.7".parse().unwrap(),
                "10.9.9.2".parse().unwrap(),
                "en5"
            )]
        );
        let journal = read_journal(&path).unwrap().unwrap();
        assert_eq!(journal.stage, JournalStage::Conflict);
        assert!(!journal.conflicts.is_empty());
    }

    #[test]
    fn recovery_retry_excludes_released_routes_but_validates_pending_mirror() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        let system = FakeSystem::default();
        let mut routes = sample_routes();
        let absent = routes.pop().unwrap();
        let tunnel = routes.remove(0);
        let mirror = RouteSpec::mirror_route(
            tunnel.destination,
            tunnel.prefix_len,
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        let mut foreign = mirror.clone();
        foreign.gateway = Some("10.9.9.2".parse().unwrap());
        system.add_existing_route(tunnel.clone());
        system.add_existing_route(foreign);
        write_journal(
            &path,
            &sample_journal(vec![tunnel.clone(), absent.clone(), mirror.clone()]),
        )
        .unwrap();
        let first = recover_journal(&path, &system).unwrap();
        assert!(!first.clean());
        assert_eq!(first.removed, vec![tunnel.describe()]);
        assert_eq!(first.already_absent, vec![absent.describe()]);
        let pending = read_journal(&path).unwrap().unwrap();

        system.routes.lock().unwrap().clear();
        system.add_existing_route(tunnel.clone());
        system.add_existing_route(absent.clone());
        let before = system.route_strings();
        assert!(recover_journal(&path, &system).unwrap().clean());
        assert_eq!(
            system.route_strings(),
            before,
            "retry touched a released prefix"
        );
        assert_eq!(pending.routes, vec![mirror]);
        assert!(!path.exists());
    }

    #[test]
    fn recovery_preserves_same_prefix_on_reused_utun() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        let system = FakeSystem::with_physical_default("en1", "10.9.9.1", None);
        let mut routes = sample_routes();
        let bypass = routes.pop().unwrap();
        let reused = routes.remove(0);
        system
            .interfaces
            .lock()
            .unwrap()
            .insert("utun7".to_owned(), vec!["192.0.2.8".parse().unwrap()]);
        system.add_existing_route(reused.clone());
        system.add_existing_route(bypass.clone());
        write_journal(&path, &sample_journal(vec![reused.clone(), bypass.clone()])).unwrap();

        let report = recover_journal(&path, &system).unwrap();
        assert_eq!(system.route_strings(), vec![reused.describe()]);
        assert_eq!(report.removed, vec![bypass.describe()]);
        assert!(!report.clean());
        assert_eq!(
            read_journal(&path).unwrap().unwrap().stage,
            JournalStage::Conflict
        );

        // The new tunnel can remain up while its competing route disappears.
        system.routes.lock().unwrap().clear();
        assert!(recover_journal(&path, &system).unwrap().clean());
        assert!(!path.exists());
    }

    #[test]
    fn recovery_keeps_hidden_prefix_until_a_probe_sees_past_cloned_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        let system = FakeSystem::default();
        let route = sample_routes().remove(0);
        system.add_existing_route(route.clone());
        for probe in route.probe_addresses() {
            let mut lookup = system.route_lookup(probe).unwrap().unwrap();
            lookup.destination = Some(probe);
            lookup.prefix_len = Some(32);
            lookup.cloned = true;
            system.lookups.lock().unwrap().insert(probe, lookup);
        }
        write_journal(&path, &sample_journal(vec![route.clone()])).unwrap();

        let report = recover_journal(&path, &system).unwrap();
        assert!(!report.clean(), "cloned hosts hid a live route: {report:?}");
        assert!(report.already_absent.is_empty());
        assert_eq!(system.route_strings(), vec![route.describe()]);
        assert_eq!(
            read_journal(&path).unwrap().unwrap().routes,
            vec![route.clone()]
        );

        system
            .lookups
            .lock()
            .unwrap()
            .remove(&route.probe_address());
        let retry = recover_journal(&path, &system).unwrap();
        assert_eq!(retry.removed, vec![route.describe()]);
        assert!(!path.exists());
    }

    #[test]
    fn recovery_preserves_journal_for_incomplete_route_lookup() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        let system = FakeSystem::default();
        let bypass = sample_routes().pop().unwrap();
        system.add_existing_route(bypass.clone());
        let probe = bypass.probe_address();
        let mut lookup = system.route_lookup(probe).unwrap().unwrap();
        lookup.prefix_len = None;
        system.lookups.lock().unwrap().insert(probe, lookup);
        write_journal(&path, &sample_journal(vec![bypass.clone()])).unwrap();

        let report = recover_journal(&path, &system).unwrap();
        assert!(!report.clean(), "an unknown prefix does not prove absence");
        assert!(report.already_absent.is_empty());
        assert_eq!(system.route_strings(), vec![bypass.describe()]);
        assert!(path.exists());
        system.lookups.lock().unwrap().clear();
        assert_eq!(
            recover_journal(&path, &system).unwrap().removed,
            vec![bypass.describe()]
        );
    }

    #[test]
    fn recovery_fails_closed_when_interface_still_owns_addresses() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        let routes = sample_routes();
        let system = FakeSystem::with_physical_default("en1", "10.9.9.1", None);
        system
            .configure_interface(
                "utun7",
                &[NativeTunAddress::v4(), NativeTunAddress::v6()],
                1500,
            )
            .unwrap();
        for route in &routes {
            system.add_route(route).unwrap();
        }
        write_journal(&path, &sample_journal(routes.clone())).unwrap();

        let error = recover_journal(&path, &system).unwrap_err();
        assert_eq!(error.code, ErrorCode::TunOpenFailed);
        assert_eq!(system.routes.lock().unwrap().len(), routes.len());
        let journal = read_journal(&path).unwrap().unwrap();
        assert_eq!(journal.stage, JournalStage::Conflict);
    }

    #[test]
    fn rejects_symlink_and_group_readable_journal() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("target.json");
        let j = sample_journal(sample_routes());
        let bytes = serde_json::to_vec(&j).unwrap();
        std::fs::write(&target, &bytes).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
            assert_eq!(
                read_journal(&target).unwrap_err().code,
                ErrorCode::ControlUnauthorized
            );
            std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o600)).unwrap();
        }
        let link = dir.path().join("link.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        assert_eq!(
            read_journal(&link).unwrap_err().code,
            ErrorCode::ControlUnauthorized
        );
        assert_eq!(
            write_journal(&link, &j).unwrap_err().code,
            ErrorCode::ControlUnauthorized
        );
        let temp_target = dir.path().join("temp-target");
        std::fs::write(&temp_target, b"unchanged").unwrap();
        let temp_link = dir.path().join("journal.json.tmp");
        std::os::unix::fs::symlink(&temp_target, &temp_link).unwrap();
        let path = dir.path().join("journal.json");
        assert_eq!(
            write_journal(&path, &j).unwrap_err().code,
            ErrorCode::ControlUnauthorized
        );
        assert_eq!(std::fs::read(&temp_target).unwrap(), b"unchanged");
    }

    #[test]
    fn forged_routes_owner_pid_and_dns_mode_are_rejected() {
        let mut journal = sample_journal(sample_routes());
        journal.routes.push(RouteSpec::tunnel_route(
            "198.51.100.0".parse().unwrap(),
            24,
            "utun7",
        ));
        assert!(journal.validate().is_err());

        let mut journal = sample_journal(sample_routes());
        journal.routes.push(RouteSpec::bypass_route(
            "198.51.100.9".parse().unwrap(),
            "10.9.9.2".parse().unwrap(),
            "utun8",
        ));
        assert!(journal.validate().is_err());

        let mut journal = sample_journal(sample_routes());
        journal.owner_started.clear();
        assert!(journal.validate().is_err());
        let mut journal = sample_journal(sample_routes());
        journal.owner_pid = 0;
        assert!(journal.validate().is_err());
        let mut journal = sample_journal(sample_routes());
        journal.dns_mode = "snapshot_overwrite".to_owned();
        assert!(journal.validate().is_err());
        let mut journal = sample_journal(sample_routes());
        journal.txn_id = "bad txn".to_owned();
        assert!(journal.validate().is_err());
    }

    #[test]
    fn invalid_and_incomplete_journals_are_rejected_without_side_effects() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        std::fs::write(&path, "{not json").unwrap();
        let system = FakeSystem::with_physical_default("en1", "10.9.9.1", None);
        assert!(recover_journal(&path, &system).is_err());
        assert!(system.routes.lock().unwrap().is_empty());

        let mut journal = sample_journal(vec![RouteSpec::tunnel_route(
            "0.0.0.0".parse().unwrap(),
            1,
            "en0",
        )]);
        journal.ifname = "en0".to_owned();
        write_journal(&path, &journal).unwrap();
        assert!(read_journal(&path).is_err());
    }

    #[test]
    fn selective_capture_routes_require_matching_journal_declaration() {
        let mut journal = sample_journal(vec![RouteSpec::tunnel_route(
            "203.0.113.0".parse().unwrap(),
            24,
            "utun7",
        )]);
        assert!(journal.validate().is_err());
        journal.capture_routes = vec![crate::config::NativeTunCaptureRoute {
            destination: "203.0.113.0".parse().unwrap(),
            prefix_len: 24,
        }];
        journal.validate().unwrap();
    }
}
