use std::fs;
use std::os::unix::fs::symlink;

use muxlayer_cleanup::tree::{delete_tree, tree_snapshot};
use tempfile::TempDir;

#[test]
fn tree_snapshot_and_secure_delete_handles_dirs_files_and_symlinks() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let target = root.join("node_modules");
    fs::create_dir_all(target.join("pkg/bin")).unwrap();
    fs::write(target.join("pkg/index.js"), vec![1u8; 4096]).unwrap();
    fs::write(target.join("pkg/bin/tool"), b"#!/bin/sh\n").unwrap();
    let outside = root.join("outside.txt");
    fs::write(&outside, b"keep").unwrap();
    symlink(&outside, target.join("pkg/link")).unwrap();

    let snap = tree_snapshot(&target).unwrap();
    assert!(snap.files >= 2);
    assert!(snap.symlinks >= 1);
    assert!(snap.allocated_bytes >= 4096);

    let outcome = delete_tree(&target, &snap, &|| false);
    assert!(
        outcome.status == muxlayer_cleanup::types::OutcomeStatus::Completed,
        "{outcome:?}"
    );
    assert!(!target.exists());
    assert_eq!(
        fs::read(&outside).unwrap(),
        b"keep",
        "symlink target untouched"
    );
}

#[test]
fn tree_delete_refuses_if_content_changed_after_snapshot() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let target = root.join("node_modules");
    fs::create_dir_all(target.join("pkg")).unwrap();
    fs::write(target.join("pkg/index.js"), b"a").unwrap();
    let snap = tree_snapshot(&target).unwrap();
    fs::write(target.join("new-user-file.txt"), b"important").unwrap();

    let outcome = delete_tree(&target, &snap, &|| false);
    assert!(outcome.status != muxlayer_cleanup::types::OutcomeStatus::Completed);
    assert!(target.join("pkg/index.js").exists());
    assert!(target.join("new-user-file.txt").exists());
}

#[test]
fn tree_snapshot_rejects_symlink_root_and_unknown_special_files() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let real = root.join("real");
    fs::create_dir_all(&real).unwrap();
    fs::write(real.join("a"), b"x").unwrap();
    symlink(&real, root.join("link")).unwrap();
    assert!(tree_snapshot(&root.join("link")).is_err());
}

#[test]
fn hardlink_nlink_change_after_snapshot_still_deletes_with_live_accounting() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let target = root.join("node_modules");
    fs::create_dir_all(target.join("pkg")).unwrap();
    fs::write(target.join("pkg/file.bin"), vec![3u8; 8192]).unwrap();
    let snap = tree_snapshot(&target).unwrap();
    assert_eq!(snap.reclaimable_bytes, 8192);

    // External hardlink added after snapshot: deleting our link frees nothing
    // for that inode, and the external link must remain intact.
    let external = root.join("external.bin");
    fs::hard_link(target.join("pkg/file.bin"), &external).unwrap();
    let outcome = delete_tree(&target, &snap, &|| false);
    assert_eq!(
        outcome.status,
        muxlayer_cleanup::types::OutcomeStatus::Completed,
        "{outcome:?}"
    );
    assert_eq!(outcome.freed_bytes, 0, "external link retains blocks");
    assert_eq!(fs::read(&external).unwrap(), vec![3u8; 8192]);
    assert!(!target.exists());
}

#[test]
fn hardlink_sibling_removed_before_delete_counts_actual_freed_blocks() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let target = root.join("node_modules");
    let other = root.join("sibling");
    fs::create_dir_all(&target).unwrap();
    fs::create_dir_all(&other).unwrap();
    fs::write(other.join("linked.bin"), vec![4u8; 8192]).unwrap();
    fs::hard_link(other.join("linked.bin"), target.join("linked.bin")).unwrap();
    let snap = tree_snapshot(&target).unwrap();
    assert_eq!(snap.reclaimable_bytes, 0, "planned nlink=2 is conservative");
    assert_eq!(snap.shared_hardlink_bytes, 8192);
    // Sibling removed before execution (like another selected cleanup unit).
    fs::remove_file(other.join("linked.bin")).unwrap();
    let outcome = delete_tree(&target, &snap, &|| false);
    assert_eq!(
        outcome.status,
        muxlayer_cleanup::types::OutcomeStatus::Completed,
        "{outcome:?}"
    );
    assert_eq!(outcome.freed_bytes, 8192, "last link frees the blocks");
    assert_eq!(outcome.shared_hardlink_bytes, 0);
}

#[test]
fn cancelled_tree_delete_reports_consistent_deleted_and_remaining_counts() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let target = root.join("node_modules");
    fs::create_dir_all(target.join("pkg")).unwrap();
    for i in 0..30 {
        fs::write(target.join(format!("pkg/f{i:02}.txt")), b"x").unwrap();
    }
    let snap = tree_snapshot(&target).unwrap();
    let total = snap.files + snap.symlinks;
    assert_eq!(total, 30);
    // Cancel once a mid-list file has been removed (after snapshot checks).
    let probe = target.join("pkg/f10.txt");
    assert!(probe.exists());
    let cancel = || !probe.exists();
    let outcome = delete_tree(&target, &snap, &cancel);
    assert_ne!(
        outcome.status,
        muxlayer_cleanup::types::OutcomeStatus::Completed,
        "{outcome:?}"
    );
    assert!(
        outcome.files_deleted > 0 && outcome.files_deleted < total,
        "expected partial deletion: {outcome:?}"
    );
    assert_eq!(
        outcome.files_deleted + outcome.files_remaining,
        total,
        "deleted + remaining must equal snapshot total: {outcome:?}"
    );
    assert!(outcome.cancelled || outcome.reason_code.as_deref() == Some("CANCELLED"));
    assert!(target.exists());
}
