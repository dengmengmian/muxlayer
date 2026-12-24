//! Independent journal watchdog for the native TUN helper.
//!
//! The helper holds an exclusive advisory lock on `<journal>.lock` for its
//! entire lifetime. This module runs in a separate launchd-supervised process
//! and only acts when that lock is free while a journal still exists: the
//! previous helper died without cleanup. Recovery is the same conditional,
//! ownership-checked `recover_journal` used at helper start, so a third-party
//! route change is reported as a conflict rather than overwritten.

use std::fs::{File, OpenOptions};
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
    let text = String::from_utf8_lossy(&output.stdout);
    let parts: Vec<&str> = text.split_whitespace().collect();
    if !output.status.success()
        || parts.len() < 2
        || parts.last().is_some_and(|s| s.starts_with('Z'))
    {
        return false;
    }
    parts[..parts.len() - 1].join(" ") == started.trim()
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
    let lock_held = try_acquire_journal_lock(journal_path)?.is_none();
    match deadline_action(now_secs, deadline_epoch, Some(journal.owner_pid), lock_held) {
        DeadlineAction::ForceStopOwner { owner_pid } => {
            if process_matches_started(owner_pid, &journal.owner_started) {
                let result = unsafe { libc::kill(owner_pid as i32, libc::SIGTERM) };
                if result == 0 {
                    eprintln!(
                        "muxlayer-tun-watchdog: test window deadline reached; signalled helper pid {owner_pid}"
                    );
                    return Ok(true);
                }
                eprintln!(
                    "muxlayer-tun-watchdog: deadline SIGTERM to pid {owner_pid} failed: {}",
                    std::io::Error::last_os_error()
                );
            } else {
                eprintln!(
                    "muxlayer-tun-watchdog: deadline owner pid {owner_pid} identity does not match journal; refusing to signal"
                );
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

/// One watchdog pass. Never creates or modifies anything when no journal
/// exists, and never interferes while the helper holds its lifetime lock.
pub fn run_once(
    journal_path: &Path,
    system: &dyn NativeSystem,
) -> Result<WatchdogOutcome, MeshError> {
    if std::fs::symlink_metadata(journal_path)
        .map(|meta| meta.file_type().is_symlink())
        .unwrap_or(false)
    {
        return Err(MeshError::with_context(
            ErrorCode::ControlUnauthorized,
            format!(
                "journal {} is a symlink; watchdog refuses to follow it",
                journal_path.display()
            ),
        ));
    }
    if !journal_path.exists() {
        return Ok(WatchdogOutcome::NoJournal);
    }
    let Some(_lock) = try_acquire_journal_lock(journal_path)? else {
        return Ok(WatchdogOutcome::HelperActive);
    };
    // Re-check under the lock: the helper may have cleaned up just before we
    // acquired it.
    if !journal_path.exists() {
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
}
