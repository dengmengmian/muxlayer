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

use std::path::{Path, PathBuf};

use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};

use crate::config::NativeTunAddress;
use crate::protocol::now_ms;
use crate::system::{NativeSystem, RouteDeleteOutcome, RouteSpec};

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
        if self.ifname.is_empty() || !self.ifname.starts_with("utun") {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "journal interface is not a utun name",
            ));
        }
        for route in &self.routes {
            route.validate()?;
            if route.interface != self.ifname
                && !self
                    .routes
                    .iter()
                    .any(|other| other.interface == route.interface)
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidRoute,
                    "journal route interface is not recorded in this journal",
                ));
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
    let temporary = path.with_extension("json.tmp");
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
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
    let mut report = RecoveryReport::default();
    for route in journal.routes.iter().rev() {
        let probe = route.probe_address();
        let lookup = system.route_lookup(probe)?;
        match lookup {
            Some(lookup) if lookup.matches(route) => match system.delete_route_if_owned(route)? {
                RouteDeleteOutcome::Removed => report.removed.push(route.describe()),
                RouteDeleteOutcome::AlreadyAbsent => report.already_absent.push(route.describe()),
                RouteDeleteOutcome::Conflict(reason) => report
                    .conflicts
                    .push(format!("{}: {reason}", route.describe())),
            },
            Some(lookup) if lookup.cloned => report.already_absent.push(route.describe()),
            Some(lookup) => report.conflicts.push(format!(
                "{} now belongs to {} (gateway {:?})",
                route.describe(),
                lookup.interface,
                lookup.gateway
            )),
            None => report.already_absent.push(route.describe()),
        }
    }
    if report.clean() {
        let _ = std::fs::remove_file(path);
    } else {
        let mut updated = journal.clone();
        updated.stage = JournalStage::Conflict;
        updated.conflicts = report.conflicts.clone();
        write_journal(path, &updated)?;
    }
    Ok(report)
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
}
