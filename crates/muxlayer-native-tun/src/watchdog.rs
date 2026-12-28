//! Independent journal watchdog for the native TUN helper.
//!
//! The helper holds an exclusive advisory lock on `<journal>.lock` for its
//! entire lifetime. This module runs in a separate launchd-supervised process
//! and only acts when that lock is free while a journal still exists: the
//! previous helper died without cleanup. Recovery is the same conditional,
//! ownership-checked `recover_journal` used at helper start, so a third-party
//! route change is reported as a conflict rather than overwritten.

use std::fs::{File, OpenOptions};
#[cfg(unix)]
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use meshvia_types::{ErrorCode, MeshError};

use crate::journal::{recover_journal, RecoveryReport};
use crate::system::NativeSystem;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WatchdogOutcome {
    NoJournal,
    HelperActive,
    Recovered(RecoveryReport),
}

/// Action required at a test-window deadline. When the helper still holds its
/// journal lock past the deadline, the watchdog terminates that exact helper
/// process so its SIGTERM cleanup restores owned state; otherwise normal
/// recovery handles a stale journal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeadlineAction {
    None,
    ForceStopOwner { owner_pid: u32 },
    RecoverStale,
}

pub fn deadline_action(
    now_secs: u64,
    deadline_epoch: Option<u64>,
    journal_owner: Option<u32>,
    helper_lock_held: bool,
) -> DeadlineAction {
    let Some(deadline) = deadline_epoch else {
        return DeadlineAction::None;
    };
    if now_secs < deadline {
        return DeadlineAction::None;
    }
    match journal_owner {
        Some(owner_pid) if helper_lock_held => DeadlineAction::ForceStopOwner { owner_pid },
        Some(_) => DeadlineAction::RecoverStale,
        None => DeadlineAction::None,
    }
}

fn process_matches_started(pid: u32, started: &str) -> bool {
    let Ok(output) = std::process::Command::new("/bin/ps")
        .args(["-p", &pid.to_string(), "-o", "lstart=,stat="])
        .env_clear()
        .output()
    else {
        return false;
    };
    output.status.success()
        && owner_start_matches(&String::from_utf8_lossy(&output.stdout), started)
}

fn owner_start_matches(text: &str, started: &str) -> bool {
    let parts: Vec<&str> = text.split_whitespace().collect();
    if parts.len() < 2 || parts.last().is_some_and(|s| s.starts_with('Z')) {
        return false;
    }
    parts[..parts.len() - 1]
        .iter()
        .copied()
        .eq(started.split_whitespace())
}

/// Signals the exact helper process recorded in a journal after verifying
/// its kernel pid-start identity. Returns Err without signalling on mismatch.
pub fn signal_owner(owner_pid: u32, owner_started: &str, signal: i32) -> Result<(), String> {
    if !process_matches_started(owner_pid, owner_started) {
        return Err(format!(
            "owner pid {owner_pid} identity does not match journal; refusing to signal"
        ));
    }
    #[cfg(unix)]
    {
        let result = unsafe { libc::kill(owner_pid as i32, signal) };
        if result == 0 {
            return Ok(());
        }
        Err(format!(
            "signal {signal} to helper pid {owner_pid} failed: {}",
            std::io::Error::last_os_error()
        ))
    }
    #[cfg(not(unix))]
    {
        let _ = (owner_pid, signal);
        Err("signalling helper processes is not supported on this platform".to_owned())
    }
}

#[cfg(unix)]
fn terminate_owner(owner_pid: u32, owner_started: &str) -> bool {
    if !process_matches_started(owner_pid, owner_started) {
        eprintln!(
            "muxlayer-tun-watchdog: deadline owner pid {owner_pid} identity does not match journal; refusing to signal"
        );
        return false;
    }
    let result = unsafe { libc::kill(owner_pid as i32, libc::SIGTERM) };
    if result == 0 {
        eprintln!(
            "muxlayer-tun-watchdog: test window deadline reached; signalled helper pid {owner_pid}"
        );
        true
    } else {
        eprintln!(
            "muxlayer-tun-watchdog: deadline SIGTERM to pid {owner_pid} failed: {}",
            std::io::Error::last_os_error()
        );
        false
    }
}

#[cfg(not(unix))]
fn terminate_owner(owner_pid: u32, _owner_started: &str) -> bool {
    eprintln!(
        "muxlayer-tun-watchdog: deadline termination for pid {owner_pid} is not supported on this platform"
    );
    false
}

/// Enforces an optional deadline. Returns true when it signalled the recorded
/// owner; the caller then lets normal recovery clean the journal.
pub fn enforce_deadline(
    journal_path: &Path,
    deadline_epoch: Option<u64>,
    system: &dyn NativeSystem,
    now_secs: u64,
) -> Result<bool, MeshError> {
    if deadline_epoch.is_none() || now_secs < deadline_epoch.unwrap() {
        return Ok(false);
    }
    let Some(journal) = crate::journal::read_journal(journal_path)? else {
        return Ok(false);
    };
    // Keep the guard until recovery completes. A momentary lock check would
    // let a newly launched helper replace the journal during route cleanup.
    let guard = try_acquire_journal_lock(journal_path)?;
    match deadline_action(
        now_secs,
        deadline_epoch,
        Some(journal.owner_pid),
        guard.is_none(),
    ) {
        DeadlineAction::ForceStopOwner { owner_pid } => {
            if terminate_owner(owner_pid, &journal.owner_started) {
                return Ok(true);
            }
            Ok(false)
        }
        DeadlineAction::RecoverStale => {
            let report = recover_journal(journal_path, system)?;
            eprintln!(
                "muxlayer-tun-watchdog: deadline recovery removed={} absent={} conflicts={}",
                report.removed.len(),
                report.already_absent.len(),
                report.conflicts.len()
            );
            Ok(false)
        }
        DeadlineAction::None => Ok(false),
    }
}

pub struct JournalLock {
    _file: File,
}

/// Tries to take the helper's exclusive nonblocking journal lock. Returns
/// `Ok(None)` when a live helper (or another recovery) currently owns it.
pub fn try_acquire_journal_lock(journal: &Path) -> Result<Option<JournalLock>, MeshError> {
    let lock_path = journal.with_extension("lock");
    let file = match OpenOptions::new()
        .create(true)
        .read(true)
        .write(true)
        .truncate(false)
        .open(&lock_path)
    {
        Ok(file) => file,
        Err(error) => {
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!(
                    "opening watchdog lock {} failed: {error}",
                    lock_path.display()
                ),
            ))
        }
    };
    #[cfg(unix)]
    {
        let rc = unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) };
        if rc == 0 {
            return Ok(Some(JournalLock { _file: file }));
        }
        let error = std::io::Error::last_os_error();
        let would_block = error.raw_os_error() == Some(libc::EWOULDBLOCK)
            || error.raw_os_error() == Some(libc::EAGAIN);
        if would_block {
            Ok(None)
        } else {
            Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!(
                    "locking watchdog lock {} failed: {error}",
                    lock_path.display()
                ),
            ))
        }
    }
    #[cfg(not(unix))]
    {
        let _ = (file, lock_path);
        Err(MeshError::with_context(
            ErrorCode::PlatformUnsupported,
            "watchdog file locking is not supported on this platform",
        ))
    }
}

/// Serialize emergency owner termination with new session admission. The
/// lifetime journal lock and the independent watchdog remain unaffected.
pub fn acquire_admission_lock(journal: &Path) -> Result<JournalLock, MeshError> {
    try_acquire_journal_lock(&journal.with_extension("admission.lock"))?.ok_or_else(|| {
        MeshError::with_context(
            ErrorCode::AlreadyRunning,
            "another TUN open or emergency recovery is in progress",
        )
    })
}

/// One watchdog pass. Never creates or modifies anything when no journal
/// exists, and never interferes while the helper holds its lifetime lock.
pub fn run_once(
    journal_path: &Path,
    system: &dyn NativeSystem,
) -> Result<WatchdogOutcome, MeshError> {
    if crate::journal::read_journal(journal_path)?.is_none() {
        return Ok(WatchdogOutcome::NoJournal);
    }
    let Some(_lock) = try_acquire_journal_lock(journal_path)? else {
        return Ok(WatchdogOutcome::HelperActive);
    };
    // Re-check under the lock without treating access errors as absence.
    if crate::journal::read_journal(journal_path)?.is_none() {
        return Ok(WatchdogOutcome::NoJournal);
    }
    let report = recover_journal(journal_path, system)?;
    Ok(WatchdogOutcome::Recovered(report))
}

/// Runs watchdog passes until `shutdown` returns true (or cancellation token
/// would cancel) with a bounded interval. Production loop uses SIGTERM.
pub fn run_loop(
    journal_path: &Path,
    interval_secs: u64,
    mut shutdown: impl FnMut() -> bool,
    system: &dyn NativeSystem,
) {
    let interval = std::time::Duration::from_secs(interval_secs.clamp(1, 300));
    loop {
        if shutdown() {
            break;
        }
        match run_once(journal_path, system) {
            Ok(WatchdogOutcome::NoJournal) | Ok(WatchdogOutcome::HelperActive) => {}
            Ok(WatchdogOutcome::Recovered(report)) => {
                eprintln!(
                    "muxlayer-tun-watchdog: recovered journal removed={} absent={} conflicts={}",
                    report.removed.len(),
                    report.already_absent.len(),
                    report.conflicts.len()
                );
            }
            Err(error) => {
                eprintln!("muxlayer-tun-watchdog: recovery failed safely: {error}");
            }
        }
        std::thread::sleep(interval);
    }
}

pub fn journal_lock_path(journal: &Path) -> PathBuf {
    journal.with_extension("lock")
}

/// Maximum age of the independent watchdog heartbeat that still proves a
/// watchdog process is alive. The installed watchdog runs every 5 seconds.
pub const WATCHDOG_HEARTBEAT_MAX_AGE_MS: u64 = 20_000;

pub fn watchdog_heartbeat_path(journal: &Path) -> PathBuf {
    journal.with_extension("watchdog-heartbeat")
}

#[cfg(any(unix, test))]
fn epoch_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_millis() as u64)
        .unwrap_or(0)
}

/// Written by the independent watchdog on every pass. The privileged helper
/// refuses a new takeover when this heartbeat is missing/stale, so recovery
/// availability is proven before routes or DNS are changed.
pub fn write_watchdog_heartbeat(
    journal: &Path,
    deadline_epoch: Option<u64>,
) -> Result<(), MeshError> {
    #[cfg(not(unix))]
    let _ = deadline_epoch;
    let path = watchdog_heartbeat_path(journal);
    if let Ok(meta) = std::fs::symlink_metadata(&path) {
        if meta.file_type().is_symlink() {
            return Err(MeshError::with_context(
                ErrorCode::ControlUnauthorized,
                format!(
                    "watchdog heartbeat {} is a symlink; refusing to write",
                    path.display()
                ),
            ));
        }
    }
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!(
                    "creating watchdog heartbeat directory {} failed: {error}",
                    parent.display()
                ),
            )
        })?;
    }
    #[cfg(unix)]
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|value| value.as_nanos())
        .unwrap_or(0);
    #[cfg(unix)]
    let tmp = path.with_file_name(format!(
        ".{}.{}.{nonce}.tmp",
        path.file_name()
            .and_then(|name| name.to_str())
            .unwrap_or("watchdog"),
        std::process::id()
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
            .open(&tmp)
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::PlatformIo,
                    format!("creating watchdog heartbeat temp file failed: {error}"),
                )
            })?;
        let deadline = deadline_epoch
            .map(|value| value.to_string())
            .unwrap_or_else(|| "-".to_owned());
        let content = format!("{} {} {deadline}\n", std::process::id(), epoch_ms());
        if let Err(error) = file.write_all(content.as_bytes()) {
            drop(file);
            let _ = std::fs::remove_file(&tmp);
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("writing watchdog heartbeat failed: {error}"),
            ));
        }
        drop(file);
        if let Err(error) = std::fs::rename(&tmp, &path) {
            let _ = std::fs::remove_file(&tmp);
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("publishing watchdog heartbeat failed: {error}"),
            ));
        }
    }
    Ok(())
}

fn read_watchdog_heartbeat(journal: &Path) -> Option<(u64, Option<u64>)> {
    let path = watchdog_heartbeat_path(journal);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.file_type().is_file() || meta.file_type().is_symlink() {
        return None;
    }
    let text = std::fs::read_to_string(&path).ok()?;
    let mut fields = text.split_whitespace();
    let _pid = fields.next()?;
    let updated = fields.next()?.parse::<u64>().ok()?;
    let deadline = match fields.next() {
        Some("-") | None => None,
        Some(value) => Some(value.parse::<u64>().ok()?),
    };
    if fields.next().is_some() {
        return None;
    }
    Some((updated, deadline))
}

/// Returns the heartbeat age in milliseconds; `None` when unreadable or not
/// a regular file; a far-future timestamp is treated as stale.
pub fn watchdog_heartbeat_age_ms(journal: &Path, now_ms: u64) -> Option<u64> {
    let (updated, _deadline) = read_watchdog_heartbeat(journal)?;
    if updated > now_ms {
        let future = updated - now_ms;
        return if future <= 2_000 {
            Some(0)
        } else {
            Some(u64::MAX)
        };
    }
    Some(now_ms - updated)
}

pub fn watchdog_heartbeat_fresh(journal: &Path, now_ms: u64, max_age_ms: u64) -> bool {
    watchdog_heartbeat_age_ms(journal, now_ms).is_some_and(|age| age <= max_age_ms)
}

/// A takeover is allowed only when a live watchdog heartbeat is fresh AND
/// its test-window deadline has not expired. Expired windows stay fail-closed
/// even while launchd keeps the helper/watchdog processes alive.
pub fn watchdog_heartbeat_allows_takeover(journal: &Path, now_ms: u64, max_age_ms: u64) -> bool {
    let Some(age) = watchdog_heartbeat_age_ms(journal, now_ms) else {
        return false;
    };
    if age > max_age_ms {
        return false;
    }
    let Some((_updated, deadline)) = read_watchdog_heartbeat(journal) else {
        return false;
    };
    match deadline {
        Some(epoch_secs) => now_ms / 1000 < epoch_secs,
        None => true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::NativeTunAddress;
    use crate::journal::{write_journal, JournalStage, TunJournal};
    use crate::system::fake::FakeSystem;
    use crate::system::RouteSpec;

    fn routes() -> Vec<RouteSpec> {
        vec![
            RouteSpec::bypass_route(
                "203.0.113.7".parse().unwrap(),
                "10.9.9.1".parse().unwrap(),
                "en1",
            ),
            RouteSpec::tunnel_route("0.0.0.0".parse().unwrap(), 1, "utun7"),
        ]
    }

    fn journal() -> TunJournal {
        TunJournal::new(
            "txn-0123456789abcdef",
            4242,
            "Mon Dec 24 00:00:00 2026",
            "utun7",
            vec![NativeTunAddress::v4(), NativeTunAddress::v6()],
            routes(),
        )
    }

    #[test]
    fn watchdog_waits_for_helper_lock_then_recovers_stale_journal() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        let system = FakeSystem::with_physical_default("en1", "10.9.9.1", None);
        system.add_route(&routes()[0]).unwrap();
        // Simulate the helper having died: its utun is gone, bypass route and
        // journal remain.
        write_journal(&path, &journal()).unwrap();

        // A live helper holds the exclusive journal lock: watchdog does nothing.
        let lock_path = journal_lock_path(&path);
        let helper_lock = OpenOptions::new()
            .create(true)
            .read(true)
            .write(true)
            .truncate(false)
            .open(&lock_path)
            .unwrap();
        assert_eq!(
            unsafe { libc::flock(helper_lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        assert_eq!(
            run_once(&path, &system).unwrap(),
            WatchdogOutcome::HelperActive
        );
        assert!(path.exists());
        assert_eq!(system.routes.lock().unwrap().len(), 1);
        drop(helper_lock);

        // Helper dead: lock is free, watchdog conditionally recovers the route.
        match run_once(&path, &system).unwrap() {
            WatchdogOutcome::Recovered(report) => {
                assert!(report.clean(), "{report:?}");
                assert_eq!(report.removed.len(), 1);
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert!(!path.exists());
        assert!(system.routes.lock().unwrap().is_empty());
        assert_eq!(
            run_once(&path, &system).unwrap(),
            WatchdogOutcome::NoJournal
        );
    }

    #[test]
    fn journal_stat_failure_is_not_absence() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("not-a-directory");
        std::fs::write(&file, b"").unwrap();
        let path = file.join("journal.json");
        let system = FakeSystem::default();
        assert!(run_once(&path, &system).is_err());
    }

    #[test]
    fn watchdog_never_overwrites_conflict_and_refuses_journal_symlink() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        let system = FakeSystem::with_physical_default("en1", "10.9.9.1", None);
        // The route recorded in the journal now belongs to another gateway.
        system
            .add_route(&RouteSpec::bypass_route(
                "203.0.113.7".parse().unwrap(),
                "10.9.9.99".parse().unwrap(),
                "en1",
            ))
            .unwrap();
        let mut j = journal();
        j.stage = JournalStage::Applied;
        write_journal(&path, &j).unwrap();
        match run_once(&path, &system).unwrap() {
            WatchdogOutcome::Recovered(report) => {
                assert!(!report.clean());
                assert_eq!(report.conflicts.len(), 1);
            }
            other => panic!("unexpected outcome: {other:?}"),
        }
        assert!(
            path.exists(),
            "conflict must keep the journal for inspection"
        );
        let kept = crate::journal::read_journal(&path).unwrap().unwrap();
        assert_eq!(kept.stage, JournalStage::Conflict);

        // Symlink journal is refused before any lock/recovery work.
        let dir2 = tempfile::tempdir().unwrap();
        let target = dir2.path().join("target.json");
        std::fs::write(&target, b"not touched").unwrap();
        let link = dir2.path().join("link.json");
        std::os::unix::fs::symlink(&target, &link).unwrap();
        let err = run_once(&link, &system).unwrap_err();
        assert_eq!(err.code, ErrorCode::ControlUnauthorized);
        assert_eq!(std::fs::read(&target).unwrap(), b"not touched");
    }
}

#[cfg(test)]
mod deadline_tests {
    use super::*;
    use crate::config::NativeTunAddress;
    use crate::journal::{write_journal, TunJournal};
    use crate::system::fake::FakeSystem;
    use crate::system::RouteSpec;

    #[test]
    fn owner_start_preserves_identity_with_padded_single_digit_dates() {
        let started = "Fri Jan  1 00:00:00 2027";
        assert!(owner_start_matches("Fri Jan  1 00:00:00 2027 Ss", started));
        assert!(!owner_start_matches("Fri Jan  1 00:00:01 2027 Ss", started));
        assert!(!owner_start_matches("Fri Jan  1 00:00:00 2027 Z", started));
    }

    #[test]
    fn deadline_decision_is_fail_closed_and_only_targets_recorded_owner() {
        assert_eq!(
            deadline_action(100, None, Some(42), true),
            DeadlineAction::None
        );
        assert_eq!(
            deadline_action(99, Some(100), Some(42), true),
            DeadlineAction::None
        );
        assert_eq!(
            deadline_action(100, Some(100), None, true),
            DeadlineAction::None
        );
        assert_eq!(
            deadline_action(100, Some(100), Some(42), true),
            DeadlineAction::ForceStopOwner { owner_pid: 42 }
        );
        assert_eq!(
            deadline_action(100, Some(100), Some(42), false),
            DeadlineAction::RecoverStale
        );
    }

    #[test]
    fn deadline_keeps_exclusive_lock_through_recovery() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        let route = RouteSpec::bypass_route(
            "203.0.113.7".parse().unwrap(),
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        let system = FakeSystem::default();
        system.add_existing_route(route.clone());
        let probe = route.probe_address();
        let lookup = system.route_lookup(probe).unwrap().unwrap();
        system.lookups.lock().unwrap().insert(probe, lookup);
        let journal = TunJournal::new(
            "txn-0123456789abcdef",
            4242,
            "owner",
            "utun7",
            vec![NativeTunAddress::v4()],
            vec![route],
        );
        write_journal(&path, &journal).unwrap();
        std::thread::scope(|scope| {
            // Block FakeSystem's deletion after it logs the call.
            let routes = system.routes.lock().unwrap();
            let task = scope.spawn(|| enforce_deadline(&path, Some(200), &system, 200));
            let start = std::time::Instant::now();
            while !system
                .call_log()
                .iter()
                .any(|call| call.starts_with("delete "))
            {
                assert!(start.elapsed().as_secs() < 5, "recovery did not start");
                std::thread::yield_now();
            }
            let other_lock = try_acquire_journal_lock(&path).unwrap();
            drop(routes);
            task.join().unwrap().unwrap();
            assert!(
                other_lock.is_none(),
                "a new helper could start during recovery"
            );
        });
    }

    #[test]
    fn deadline_recovery_removes_stale_journal_routes() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("journal.json");
        let system = FakeSystem::with_physical_default("en1", "10.9.9.1", None);
        let route = RouteSpec::bypass_route(
            "203.0.113.7".parse().unwrap(),
            "10.9.9.1".parse().unwrap(),
            "en1",
        );
        system.add_route(&route).unwrap();
        let journal = TunJournal::new(
            "txn-0123456789abcdef",
            4242,
            "Mon Dec 24 00:00:00 2026",
            "utun7",
            vec![NativeTunAddress::v4()],
            vec![route],
        );
        write_journal(&path, &journal).unwrap();
        assert!(!enforce_deadline(&path, Some(200), &system, 100).unwrap());
        assert!(!enforce_deadline(&path, Some(200), &system, 200).unwrap());
        assert!(!path.exists());
        assert!(system.routes.lock().unwrap().is_empty());
    }
    #[cfg(test)]
    mod heartbeat_tests {
        use super::*;

        #[test]
        fn heartbeat_must_be_regular_fresh_and_not_a_symlink() {
            let dir = tempfile::tempdir().unwrap();
            let journal = dir.path().join("native-tun-journal.json");
            assert!(!watchdog_heartbeat_fresh(
                &journal,
                epoch_ms(),
                WATCHDOG_HEARTBEAT_MAX_AGE_MS
            ));
            write_watchdog_heartbeat(&journal, None).unwrap();
            let now = epoch_ms();
            assert!(watchdog_heartbeat_fresh(
                &journal,
                now,
                WATCHDOG_HEARTBEAT_MAX_AGE_MS
            ));
            assert!(!watchdog_heartbeat_fresh(
                &journal,
                now + 60_000,
                WATCHDOG_HEARTBEAT_MAX_AGE_MS
            ));

            let other = dir.path().join("other-journal.json");
            let heartbeat = watchdog_heartbeat_path(&other);
            let target = dir.path().join("target");
            std::fs::write(&target, b"x").unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(&target, &heartbeat).unwrap();
            assert!(write_watchdog_heartbeat(&other, Some(1)).is_err());
            assert!(!watchdog_heartbeat_fresh(
                &other,
                epoch_ms(),
                WATCHDOG_HEARTBEAT_MAX_AGE_MS
            ));

            let guarded = dir.path().join("guarded-journal.json");
            let future = epoch_ms() / 1000 + 60;
            write_watchdog_heartbeat(&guarded, Some(future)).unwrap();
            assert!(watchdog_heartbeat_allows_takeover(
                &guarded,
                epoch_ms(),
                WATCHDOG_HEARTBEAT_MAX_AGE_MS
            ));
            let expired = guarded.with_file_name("expired-journal.json");
            write_watchdog_heartbeat(&expired, Some(epoch_ms() / 1000 - 1)).unwrap();
            assert!(!watchdog_heartbeat_allows_takeover(
                &expired,
                epoch_ms(),
                WATCHDOG_HEARTBEAT_MAX_AGE_MS
            ));
        }
    }
}
