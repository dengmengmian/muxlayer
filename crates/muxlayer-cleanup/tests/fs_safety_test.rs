use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use muxlayer_cleanup::fs_safety::{
    acquire_lock, delete_unit, normalize_absolute, probe_lock, read_lock_identity, unit_snapshot,
    LockError, LockState,
};
use muxlayer_cleanup::types::{FileIdentity, OutcomeStatus};
use tempfile::TempDir;

/// macOS's /tmp and /var are symlinks; real scan roots are canonicalized.
fn base(tmp: &TempDir) -> PathBuf {
    fs::canonicalize(tmp.path()).unwrap()
}

fn write(path: &Path, bytes: usize) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, vec![b'x'; bytes]).unwrap();
}

/// Synthetic incremental layout matching the verified Cargo 1.95 shape:
/// `<profile>/.cargo-lock`, `<profile>/incremental/<crate-hash>/s-<session>/...`.
fn make_unit(tmp: &TempDir) -> (PathBuf, PathBuf) {
    let profile = base(tmp).join("target/debug");
    fs::create_dir_all(profile.join("incremental")).unwrap();
    fs::write(profile.join(".cargo-lock"), b"").unwrap();
    let unit = profile.join("incremental/lab_alpha-abc123/s-session-1");
    write(&unit.join("abcabcabcabcabcabcabcabcaa.o"), 4096);
    write(&unit.join("dep-graph.bin"), 2048);
    (profile, unit)
}

#[test]
fn normalize_rejects_relative_parent_and_nul() {
    assert!(normalize_absolute(Path::new("relative/path")).is_err());
    assert!(normalize_absolute(Path::new("/a/../b")).is_err());
    assert_eq!(
        normalize_absolute(Path::new("/a/./b")).unwrap(),
        PathBuf::from("/a/b")
    );
    let nul = OsString::from_vec(b"/a/b\0c".to_vec());
    assert!(normalize_absolute(Path::new(&nul)).is_err());
    assert!(normalize_absolute(Path::new("")).is_err());
    assert_eq!(
        normalize_absolute(Path::new("/")).unwrap(),
        PathBuf::from("/")
    );
}

#[test]
fn valid_unit_snapshot_and_delete_only_that_unit() {
    let tmp = TempDir::new().unwrap();
    let (profile, unit) = make_unit(&tmp);
    let crate_dir = profile.join("incremental/lab_alpha-abc123");
    fs::write(crate_dir.join("s-session-1.lock"), b"").unwrap();
    fs::write(profile.join("lab_alpha"), b"binary").unwrap();
    fs::write(crate_dir.join("user-note.txt"), b"keep me").unwrap();
    let other = crate_dir.join("s-session-2");
    write(&other.join("defdefdefdefdefdefdefdefaa.o"), 1024);

    let snap = unit_snapshot(&unit).expect("valid unit");
    assert_eq!(snap.files.len(), 2);
    assert_eq!(snap.logical_bytes, 4096 + 2048);
    assert!(snap.allocated_bytes > 0);
    assert!(snap
        .files
        .iter()
        .any(|f| f.name == "abcabcabcabcabcabcabcabcaa.o"));
    assert!(snap.files.iter().any(|f| f.name == "dep-graph.bin"));

    let out = delete_unit(&unit, &snap, &|| false);
    assert_eq!(out.status, OutcomeStatus::Completed, "{out:?}");
    assert_eq!(out.files_deleted, 2);
    assert_eq!(
        out.freed_bytes,
        snap.files.iter().map(|f| f.blocks * 512).sum::<u64>()
    );
    assert!(!unit.exists(), "unit directory must be removed");
    // Everything else stays untouched.
    assert!(profile.join(".cargo-lock").exists());
    assert!(profile.join("lab_alpha").exists());
    assert!(crate_dir.join("s-session-1.lock").exists());
    assert!(crate_dir.join("user-note.txt").exists());
    assert!(other.join("defdefdefdefdefdefdefdefaa.o").exists());
}

#[test]
fn snapshot_rejects_unknown_symlink_subdir_and_non_utf8_contents() {
    // Unknown file
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    fs::write(unit.join("notes.txt"), b"user data").unwrap();
    assert!(
        unit_snapshot(&unit).is_err(),
        "unknown file must reject unit"
    );

    // User `.rmeta` with a non-Cargo name must reject the unit; only exact
    // `metadata.rmeta` is part of the verified Cargo 1.95 structure.
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    fs::write(unit.join("user-notes.rmeta"), b"user data").unwrap();
    assert!(
        unit_snapshot(&unit).is_err(),
        "non-metadata rmeta must reject"
    );

    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    fs::write(unit.join("metadata.rmeta"), b"cargo metadata").unwrap();
    assert!(
        unit_snapshot(&unit).is_ok(),
        "exact metadata.rmeta is valid"
    );

    // Human-readable short .o name must be rejected (not extension-only).
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    fs::write(unit.join("short.o"), b"user object").unwrap();
    assert!(unit_snapshot(&unit).is_err(), "short .o stem must reject");

    // Non-whitelisted .bin name
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    fs::write(unit.join("custom.bin"), b"user data").unwrap();
    assert!(
        unit_snapshot(&unit).is_err(),
        "only exact Cargo .bin names are allowed"
    );

    // Symlink inside unit pointing outside
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    let secret = base(&tmp).join("secret.txt");
    fs::write(&secret, b"secret").unwrap();
    symlink(&secret, unit.join("evilbbbbbbbbbbbbbbbbbbbbbb.o")).unwrap();
    assert!(unit_snapshot(&unit).is_err(), "symlink must reject unit");
    assert!(secret.exists());

    // Nested subdirectory
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    fs::create_dir_all(unit.join("sub")).unwrap();
    fs::write(unit.join("sub/x.o"), b"x").unwrap();
    assert!(
        unit_snapshot(&unit).is_err(),
        "subdirectory must reject unit"
    );

    // Non-UTF-8 file name. APFS rejects creating invalid UTF-8 names (EILSEQ);
    // the guard is still kept for filesystems that allow them.
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    let bad = OsString::from_vec(b"bad\xff\xfe.o".to_vec());
    match fs::write(unit.join(&bad), b"x") {
        Ok(()) => assert!(
            unit_snapshot(&unit).is_err(),
            "non-UTF-8 name must reject unit"
        ),
        Err(e) => assert_eq!(e.raw_os_error(), Some(92), "unexpected create error: {e}"),
    }

    // Empty unit
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    fs::remove_file(unit.join("abcabcabcabcabcabcabcabcaa.o")).unwrap();
    fs::remove_file(unit.join("dep-graph.bin")).unwrap();
    assert!(unit_snapshot(&unit).is_err(), "empty unit must be rejected");
}

#[test]
fn snapshot_rejects_non_session_names_and_unit_symlink() {
    let tmp = TempDir::new().unwrap();
    let profile = base(&tmp).join("target/debug");
    fs::create_dir_all(profile.join("incremental/crate-x")).unwrap();
    fs::write(profile.join(".cargo-lock"), b"").unwrap();
    let bad = profile.join("incremental/crate-x/not-a-session");
    write(&bad.join("aaaaaaaaaaaaaaaaaaaaaaaaaa.o"), 10);
    assert!(unit_snapshot(&bad).is_err());

    // Unit path replaced by symlink to a real directory
    let real = base(&tmp).join("real-unit");
    write(&real.join("aaaaaaaaaaaaaaaaaaaaaaaaaa.o"), 10);
    let link = profile.join("incremental/crate-x/s-link");
    symlink(&real, &link).unwrap();
    assert!(unit_snapshot(&link).is_err());
}

#[test]
fn delete_skips_when_snapshot_changed_modified_added_replaced_or_moved() {
    // Modified file content
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    let snap = unit_snapshot(&unit).unwrap();
    fs::write(
        unit.join("abcabcabcabcabcabcabcabcaa.o"),
        b"changed content",
    )
    .unwrap();
    let out = delete_unit(&unit, &snap, &|| false);
    assert_eq!(out.status, OutcomeStatus::Skipped, "{out:?}");
    assert_eq!(out.files_deleted, 0);
    assert!(unit.exists());
    assert!(unit.join("abcabcabcabcabcabcabcabcaa.o").exists());

    // New file added after snapshot
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    let snap = unit_snapshot(&unit).unwrap();
    fs::write(unit.join("newccccccccccccccccccccccc.o"), b"new").unwrap();
    let out = delete_unit(&unit, &snap, &|| false);
    assert_eq!(out.status, OutcomeStatus::Skipped, "{out:?}");
    assert!(unit.join("newccccccccccccccccccccccc.o").exists());
    assert!(unit.join("abcabcabcabcabcabcabcabcaa.o").exists());

    // Directory removed
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    let snap = unit_snapshot(&unit).unwrap();
    fs::remove_dir_all(&unit).unwrap();
    let out = delete_unit(&unit, &snap, &|| false);
    assert_eq!(out.status, OutcomeStatus::Skipped, "{out:?}");
    assert_eq!(out.files_deleted, 0);

    // Directory renamed after snapshot
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    let snap = unit_snapshot(&unit).unwrap();
    let moved = unit.with_file_name("s-moved");
    fs::rename(&unit, &moved).unwrap();
    let out = delete_unit(&unit, &snap, &|| false);
    assert_eq!(out.status, OutcomeStatus::Skipped, "{out:?}");
    assert!(moved.exists());

    // Directory replaced by fresh directory with identical-looking files
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    let snap = unit_snapshot(&unit).unwrap();
    fs::remove_dir_all(&unit).unwrap();
    write(&unit.join("abcabcabcabcabcabcabcabcaa.o"), 4096);
    write(&unit.join("dep-graph.bin"), 2048);
    let out = delete_unit(&unit, &snap, &|| false);
    assert_eq!(out.status, OutcomeStatus::Skipped, "{out:?}");
    assert!(
        unit.join("abcabcabcabcabcabcabcabcaa.o").exists(),
        "replacement directory must not be deleted"
    );
}

#[test]
fn delete_replaces_no_symlink_and_never_follows_escape() {
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    let snap = unit_snapshot(&unit).unwrap();
    // Replace the whole unit dir with a symlink to an external directory.
    let victim = base(&tmp).join("victim");
    write(&victim.join("victimdddddddddddddddddddd.o"), 100);
    fs::remove_dir_all(&unit).unwrap();
    symlink(&victim, &unit).unwrap();
    let out = delete_unit(&unit, &snap, &|| false);
    assert_eq!(out.status, OutcomeStatus::Skipped, "{out:?}");
    assert!(victim.join("victimdddddddddddddddddddd.o").exists());
    assert!(unit.symlink_metadata().unwrap().file_type().is_symlink());
}

#[test]
fn switching_one_file_to_symlink_after_snapshot_is_not_followed() {
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    let snap = unit_snapshot(&unit).unwrap();
    let victim = base(&tmp).join("victimdddddddddddddddddddd.o");
    write(&victim, 500);
    fs::remove_file(unit.join("abcabcabcabcabcabcabcabcaa.o")).unwrap();
    symlink(&victim, unit.join("abcabcabcabcabcabcabcabcaa.o")).unwrap();
    let out = delete_unit(&unit, &snap, &|| false);
    assert_ne!(out.status, OutcomeStatus::Completed, "{out:?}");
    assert_eq!(out.files_deleted, 0);
    assert!(victim.exists(), "symlink target must never be touched");
    assert!(
        fs::symlink_metadata(unit.join("abcabcabcabcabcabcabcabcaa.o"))
            .unwrap()
            .file_type()
            .is_symlink()
    );
}

#[test]
fn hardlinked_file_is_not_counted_as_freed_and_external_link_survives() {
    let tmp = TempDir::new().unwrap();
    let profile = base(&tmp).join("target/debug");
    fs::create_dir_all(profile.join("incremental/crate-x/s-h")).unwrap();
    fs::write(profile.join(".cargo-lock"), b"").unwrap();
    let unit = profile.join("incremental/crate-x/s-h");
    write(&unit.join("aaaaaaaaaaaaaaaaaaaaaaaaaa.o"), 8192);
    let external = base(&tmp).join("external-link");
    fs::hard_link(unit.join("aaaaaaaaaaaaaaaaaaaaaaaaaa.o"), &external).unwrap();
    let snap = unit_snapshot(&unit).unwrap();
    assert_eq!(snap.files[0].nlink, 2);
    let out = delete_unit(&unit, &snap, &|| false);
    assert_eq!(out.status, OutcomeStatus::Completed, "{out:?}");
    assert_eq!(out.freed_bytes, 0);
    assert_eq!(out.shared_hardlink_bytes, snap.files[0].blocks * 512);
    assert!(external.exists());
    assert_eq!(fs::read(&external).unwrap().len(), 8192);
}

#[test]
fn deletion_stops_when_cancelled_before_start() {
    let tmp = TempDir::new().unwrap();
    let (_p, unit) = make_unit(&tmp);
    let snap = unit_snapshot(&unit).unwrap();
    let out = delete_unit(&unit, &snap, &|| true);
    assert_eq!(out.status, OutcomeStatus::Cancelled, "{out:?}");
    assert_eq!(out.files_deleted, 0);
    assert!(unit.join("abcabcabcabcabcabcabcabcaa.o").exists());
}

#[test]
fn lock_probe_and_identity_on_synthetic_lock() {
    let tmp = TempDir::new().unwrap();
    let profile = base(&tmp).join("profile");
    fs::create_dir_all(&profile).unwrap();
    // Missing lock -> Unknown, never Idle.
    assert!(matches!(probe_lock(&profile), LockState::Unknown(_)));
    assert!(read_lock_identity(&profile.join(".cargo-lock")).is_none());

    let lock = profile.join(".cargo-lock");
    fs::write(&lock, b"").unwrap();
    let identity = match probe_lock(&profile) {
        LockState::Idle(id) => id,
        other => panic!("expected Idle, got {other:?}"),
    };
    assert!(identity.regular);
    assert!(identity.ino > 0);
    assert_eq!(read_lock_identity(&lock).unwrap().ino, identity.ino);

    // Lock file replaced by directory -> Unknown.
    fs::remove_file(&lock).unwrap();
    fs::create_dir(&lock).unwrap();
    assert!(matches!(probe_lock(&profile), LockState::Unknown(_)));
    let mut expected = identity.clone();
    expected.ino = expected.ino.wrapping_add(1);
    assert!(matches!(
        acquire_lock(&lock, &expected),
        Err(LockError::IdentityMismatch(_)) | Err(LockError::Io(_))
    ));
}

#[test]
fn lock_guard_excludes_second_acquire_until_dropped() {
    let tmp = TempDir::new().unwrap();
    let profile = base(&tmp).join("profile");
    fs::create_dir_all(&profile).unwrap();
    let lock = profile.join(".cargo-lock");
    fs::write(&lock, b"").unwrap();
    let identity: FileIdentity = match probe_lock(&profile) {
        LockState::Idle(id) => id,
        other => panic!("expected Idle, got {other:?}"),
    };
    let guard = acquire_lock(&lock, &identity).expect("acquire");
    assert!(matches!(probe_lock(&profile), LockState::Building));
    assert!(matches!(
        acquire_lock(&lock, &identity),
        Err(LockError::Busy)
    ));
    guard.unlock();
    assert!(matches!(probe_lock(&profile), LockState::Idle(_)));
}
