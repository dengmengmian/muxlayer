//! R3–Final quarantine/restore/purge file-operation safety tests.

use std::fs;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

use muxlayer_cleanup::fileops::{
    capture_target, delete_confirmed_file, purge_quarantined, quarantine_move, remove_empty_dirs,
    restore_quarantined, verify_target,
};
use muxlayer_cleanup::types::OutcomeStatus;

fn canon(p: &std::path::Path) -> PathBuf {
    fs::canonicalize(p).unwrap()
}

#[test]
fn file_quarantine_restore_roundtrip_and_conflict() {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    let home = root.join("home");
    fs::create_dir_all(home.join("Library/Caches")).unwrap();
    let qroot = root.join("quarantine");
    fs::create_dir_all(&qroot).unwrap();
    let file = home.join("Library/Caches/com.example.app");
    fs::write(&file, b"cache-bytes-123456").unwrap();

    let (target, meta) = capture_target(&file).unwrap();
    assert_eq!(target.kind, "file");
    assert_eq!(meta.logical_bytes, 18);
    verify_target(&target).unwrap();

    let moved = quarantine_move(&file, &qroot, "plan-1", "entry-1", &target).unwrap();
    assert!(!file.exists(), "original must be gone after quarantine");
    let qpath = PathBuf::from(&moved.quarantine_path);
    assert!(qpath.exists());
    assert_eq!(qpath, qroot.join("plan-1/entry-1/com.example.app"));
    assert_eq!(moved.ino, target.identity.ino);
    assert_eq!(fs::read(&qpath).unwrap(), b"cache-bytes-123456");

    // Restore to original location.
    let restored = restore_quarantined(
        &qroot,
        &qpath,
        &file,
        &target,
        false,
        std::slice::from_ref(&home),
    )
    .unwrap();
    assert!(file.exists());
    assert!(!qpath.exists());
    assert_eq!(restored.ino, target.identity.ino);

    // Quarantine again, then create a conflicting file at original path.
    let (target2, _) = capture_target(&file).unwrap();
    let moved2 = quarantine_move(&file, &qroot, "plan-2", "entry-1", &target2).unwrap();
    fs::write(&file, b"new-user-file").unwrap();
    let err = restore_quarantined(
        &qroot,
        &PathBuf::from(&moved2.quarantine_path),
        &file,
        &target2,
        false,
        std::slice::from_ref(&home),
    )
    .unwrap_err();
    assert_eq!(err.kind, "restore_conflict");
    assert_eq!(fs::read(&file).unwrap(), b"new-user-file");
    assert!(PathBuf::from(&moved2.quarantine_path).exists());
    // Purge the quarantined copy; conflict file untouched.
    let purged = purge_quarantined(
        &qroot,
        &PathBuf::from(&moved2.quarantine_path),
        target2.identity.dev,
        target2.identity.ino,
        "file",
        &|| false,
    )
    .unwrap();
    assert_eq!(purged.status, OutcomeStatus::Completed);
    assert!(!PathBuf::from(&moved2.quarantine_path).exists());
    assert_eq!(fs::read(&file).unwrap(), b"new-user-file");
}

#[test]
fn restore_creates_missing_parents_only_under_allowed_roots() {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    let home = root.join("home");
    let qroot = root.join("quarantine");
    fs::create_dir_all(&qroot).unwrap();
    let nested_parent = home.join("Library/Caches/com.example.nested");
    fs::create_dir_all(&nested_parent).unwrap();
    let file = nested_parent.join("data.bin");
    fs::write(&file, b"nested").unwrap();
    let (target, _) = capture_target(&file).unwrap();
    let moved = quarantine_move(&file, &qroot, "p1", "e1", &target).unwrap();
    // Remove the parent tree to simulate a missing parent directory.
    fs::remove_dir_all(home.join("Library")).unwrap();

    // Creation is refused when no allowed root covers the parent.
    let err = restore_quarantined(
        &qroot,
        &PathBuf::from(&moved.quarantine_path),
        &file,
        &target,
        true,
        &[root.join("other-root")],
    )
    .unwrap_err();
    assert_eq!(err.kind, "parent_forbidden");
    assert!(PathBuf::from(&moved.quarantine_path).exists());

    // With the home root allowed the parent chain is recreated safely.
    let restored = restore_quarantined(
        &qroot,
        &PathBuf::from(&moved.quarantine_path),
        &file,
        &target,
        true,
        std::slice::from_ref(&home),
    )
    .unwrap();
    assert!(restored.created_parent);
    assert_eq!(fs::read(&file).unwrap(), b"nested");
}

#[test]
fn directory_quarantine_and_purge_with_symlink_inside() {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    let home = root.join("home");
    let qroot = root.join("quarantine");
    fs::create_dir_all(&qroot).unwrap();
    let outside = root.join("outside-secret.txt");
    fs::write(&outside, b"do-not-touch").unwrap();
    let dir = home.join("Library/Caches/com.example.dir");
    fs::create_dir_all(dir.join("sub")).unwrap();
    fs::write(dir.join("sub/a.bin"), vec![7u8; 8192]).unwrap();
    symlink(&outside, dir.join("escape-link")).unwrap();

    let (target, meta) = capture_target(&dir).unwrap();
    assert_eq!(target.kind, "dir");
    assert_eq!(meta.files, 2, "one file + one symlink");
    let moved = quarantine_move(&dir, &qroot, "p-dir", "e-dir", &target).unwrap();
    assert!(!dir.exists());
    assert!(PathBuf::from(&moved.quarantine_path)
        .join("sub/a.bin")
        .exists());
    // Symlink target never followed/moved.
    assert_eq!(fs::read(&outside).unwrap(), b"do-not-touch");

    let purged = purge_quarantined(
        &qroot,
        &PathBuf::from(&moved.quarantine_path),
        target.identity.dev,
        target.identity.ino,
        "dir",
        &|| false,
    )
    .unwrap();
    assert_eq!(purged.status, OutcomeStatus::Completed);
    assert!(purged.freed_bytes >= 8192);
    assert!(!PathBuf::from(&moved.quarantine_path).exists());
    assert_eq!(fs::read(&outside).unwrap(), b"do-not-touch");
}

#[test]
fn stale_identity_and_symlink_targets_are_rejected() {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    let qroot = root.join("quarantine");
    fs::create_dir_all(&qroot).unwrap();
    let file = root.join("report.txt");
    fs::write(&file, b"v1").unwrap();
    let (target, _) = capture_target(&file).unwrap();
    // Same inode, different size/mtime before move.
    fs::write(&file, b"version-two-longer").unwrap();
    let err = quarantine_move(&file, &qroot, "p", "e", &target).unwrap_err();
    assert_eq!(err.kind, "changed");
    assert!(file.exists());

    // File replaced by a new inode.
    fs::remove_file(&file).unwrap();
    fs::write(&file, b"v1").unwrap();
    let err = quarantine_move(&file, &qroot, "p", "e", &target).unwrap_err();
    assert_eq!(err.kind, "changed");

    // Symlink target rejected by capture.
    let link = root.join("link");
    symlink(&file, &link).unwrap();
    let err = capture_target(&link).unwrap_err();
    assert_eq!(err.kind, "symlink_not_allowed");

    // Symlink parent escape: replace parent dir with a symlink after capture.
    let dir = root.join("victim");
    fs::create_dir_all(&dir).unwrap();
    let inner = dir.join("a.txt");
    fs::write(&inner, b"inside").unwrap();
    let (dtarget, _) = capture_target(&inner).unwrap();
    fs::rename(&dir, root.join("victim-real")).unwrap();
    let elsewhere = root.join("elsewhere");
    fs::create_dir_all(&elsewhere).unwrap();
    fs::write(elsewhere.join("a.txt"), b"inside").unwrap();
    symlink(&elsewhere, &dir).unwrap();
    let err = quarantine_move(&inner, &qroot, "p", "e", &dtarget).unwrap_err();
    assert!(matches!(err.kind, "symlink" | "changed" | "not_found"));
    assert_eq!(fs::read(elsewhere.join("a.txt")).unwrap(), b"inside");
    assert!(root.join("victim-real/a.txt").exists());
}

#[test]
fn hardlinked_file_purge_reports_zero_freed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    let qroot = root.join("quarantine");
    fs::create_dir_all(&qroot).unwrap();
    let file = root.join("linked.bin");
    fs::write(&file, vec![1u8; 16384]).unwrap();
    let other = root.join("other-link.bin");
    fs::hard_link(&file, &other).unwrap();
    let (target, _) = capture_target(&file).unwrap();
    let moved = quarantine_move(&file, &qroot, "p", "e", &target).unwrap();
    assert!(other.exists());
    let purged = purge_quarantined(
        &qroot,
        &PathBuf::from(&moved.quarantine_path),
        target.identity.dev,
        target.identity.ino,
        "file",
        &|| false,
    )
    .unwrap();
    assert_eq!(purged.status, OutcomeStatus::Completed);
    assert_eq!(purged.freed_bytes, 0);
    assert!(purged.shared_hardlink_bytes > 0);
    assert!(other.exists());
}

#[test]
fn purge_rejects_path_outside_quarantine_root() {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    let qroot = root.join("quarantine");
    fs::create_dir_all(&qroot).unwrap();
    let victim = root.join("victim.txt");
    fs::write(&victim, b"precious").unwrap();
    let st = fs::symlink_metadata(&victim).unwrap();
    use std::os::unix::fs::MetadataExt;
    let err =
        purge_quarantined(&qroot, &victim, st.dev(), st.ino(), "file", &|| false).unwrap_err();
    assert_eq!(err.kind, "invalid_path");
    assert!(victim.exists());

    // Traversal inside quarantine root is rejected too.
    let sneaky = qroot.join("../victim.txt");
    let err =
        purge_quarantined(&qroot, &sneaky, st.dev(), st.ino(), "file", &|| false).unwrap_err();
    assert_eq!(err.kind, "invalid_path");
    assert!(victim.exists());
}

#[test]
fn delete_confirmed_file_checks_identity_and_empty_dirs_cleanup() {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    let qroot = root.join("quarantine");
    fs::create_dir_all(&qroot).unwrap();
    let f = root.join("x.bin");
    fs::write(&f, b"x").unwrap();
    let (target, _) = capture_target(&f).unwrap();
    let moved = quarantine_move(&f, &qroot, "pdel", "edel", &target).unwrap();
    let qpath = PathBuf::from(&moved.quarantine_path);
    remove_empty_dirs(&qroot, &["pdel", "edel"]);
    assert!(qpath.exists());
    let res = purge_quarantined(
        &qroot,
        &qpath,
        target.identity.dev,
        target.identity.ino,
        "file",
        &|| false,
    )
    .unwrap();
    assert_eq!(res.status, OutcomeStatus::Completed);
    remove_empty_dirs(&qroot, &["pdel", "edel"]);
    assert!(!qroot.join("pdel/edel").exists());
    assert!(!qroot.join("pdel").exists());

    // Direct delete helper refuses changed files.
    let g = root.join("g.bin");
    fs::write(&g, b"abc").unwrap();
    let (gt, _) = capture_target(&g).unwrap();
    fs::write(&g, b"abcdef").unwrap();
    let err = delete_confirmed_file(&g, &gt, &|| false).unwrap_err();
    assert_eq!(err.kind, "changed");
    assert!(g.exists());
}
