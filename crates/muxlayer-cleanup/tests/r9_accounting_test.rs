//! R9 Batch A space-release accuracy experiments (isolated temp dirs only).

use std::fs;
use std::path::{Path, PathBuf};

use muxlayer_cleanup::accounting::{available_bytes, walk_accounting};
use muxlayer_cleanup::fileops::{
    capture_target, delete_confirmed_tree, purge_quarantined, quarantine_move,
};
use muxlayer_cleanup::types::OutcomeStatus;
use tempfile::TempDir;

fn canon(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap()
}

fn make_clone(src: &Path, dst: &Path) -> bool {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("cp")
            .arg("-c")
            .arg(src)
            .arg(dst)
            .status()
            .map(|s| s.success() && dst.exists())
            .unwrap_or(false)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = (src, dst);
        false
    }
}

#[cfg(target_os = "macos")]
#[test]
fn apfs_clone_purge_reports_zero_freed_until_last_reference() {
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let qroot = root.join("quarantine");
    fs::create_dir_all(&qroot).unwrap();
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let original = home.join("original.bin");
    fs::write(&original, vec![7u8; 4 * 1024 * 1024]).unwrap();
    let cloned = home.join("clone.bin");
    if !make_clone(&original, &cloned) {
        eprintln!("skip: APFS clone unavailable on this filesystem");
        return;
    }
    // Sanity: the index/accounting layer detects the clone pair.
    let (acct, stats) = walk_accounting(&home, 2, None);
    assert!(stats.clone_attrs);
    assert_eq!(acct.clone_aliases, 1);
    assert!(acct.shared_bytes >= 4 * 1024 * 1024);
    assert!(acct.allocated_bytes < acct.attributed_bytes);

    let (target, _) = capture_target(&cloned).unwrap();
    let moved = quarantine_move(&cloned, &qroot, "p-clone", "e-clone", &target).unwrap();
    let qpath = PathBuf::from(&moved.quarantine_path);
    let before = available_bytes(&qroot).unwrap();

    let purged = purge_quarantined(
        &qroot,
        &qpath,
        target.identity.dev,
        target.identity.ino,
        "file",
        &|| false,
    )
    .unwrap();
    let after = available_bytes(&qroot).unwrap();
    assert_eq!(purged.status, OutcomeStatus::Completed);
    assert_eq!(purged.freed_bytes, 0, "deleting one clone must not claim freed blocks");
    assert!(purged.shared_hardlink_bytes >= 4 * 1024 * 1024);
    assert!(!qpath.exists());
    assert_eq!(fs::read(&original).unwrap().len(), 4 * 1024 * 1024);
    // The real free-space delta cannot show a 4 MiB release from one clone.
    let delta = after as i64 - before as i64;
    assert!(
        delta < 2 * 1024 * 1024,
        "observed delta {delta} contradicts freed_bytes=0"
    );

    // APFS keeps reporting SHARES_ALL_BLOCKS/refcnt on the surviving clone
    // after a peer is unlinked, so the last clone is reported conservatively
    // (0 estimated freed) instead of claiming an unprovable release. The
    // execution layer records the measured volume delta separately.
    let (target2, _) = capture_target(&original).unwrap();
    let moved2 = quarantine_move(&original, &qroot, "p-last", "e-last", &target2).unwrap();
    let purged2 = purge_quarantined(
        &qroot,
        &PathBuf::from(&moved2.quarantine_path),
        target2.identity.dev,
        target2.identity.ino,
        "file",
        &|| false,
    )
    .unwrap();
    assert_eq!(purged2.status, OutcomeStatus::Completed);
    assert_eq!(purged2.freed_bytes, 0, "unprovable clone release stays conservative");
    assert!(!original.exists());

    // A normal unshared file still reports its allocated bytes as freed.
    let normal = home.join("normal.bin");
    fs::write(&normal, vec![9u8; 1024 * 1024]).unwrap();
    let (target3, _) = capture_target(&normal).unwrap();
    let moved3 = quarantine_move(&normal, &qroot, "p-normal", "e-normal", &target3).unwrap();
    let purged3 = purge_quarantined(
        &qroot,
        &PathBuf::from(&moved3.quarantine_path),
        target3.identity.dev,
        target3.identity.ino,
        "file",
        &|| false,
    )
    .unwrap();
    assert_eq!(purged3.status, OutcomeStatus::Completed);
    assert!(purged3.freed_bytes >= 1024 * 1024);
}

#[cfg(target_os = "macos")]
#[test]
fn clone_tree_delete_is_conservative_when_external_reference_remains() {
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let outside = root.join("outside");
    let tree = root.join("tree");
    fs::create_dir_all(&outside).unwrap();
    fs::create_dir_all(&tree).unwrap();
    let original = outside.join("orig.bin");
    fs::write(&original, vec![3u8; 2 * 1024 * 1024]).unwrap();
    let clone = tree.join("clone.bin");
    if !make_clone(&original, &clone) {
        eprintln!("skip: APFS clone unavailable on this filesystem");
        return;
    }
    let (target, _) = capture_target(&tree).unwrap();
    let result = delete_confirmed_tree(&tree, &target, &|| false).unwrap();
    assert_eq!(result.status, OutcomeStatus::Completed);
    assert_eq!(result.freed_bytes, 0, "external clone reference keeps blocks alive");
    assert!(original.exists());

    // Both clone and original inside the same tree: blocks are freed once.
    let pair = root.join("pair");
    fs::create_dir_all(&pair).unwrap();
    let a = pair.join("a.bin");
    fs::write(&a, vec![5u8; 2 * 1024 * 1024]).unwrap();
    let b = pair.join("b.bin");
    if !make_clone(&a, &b) {
        return;
    }
    let (target2, _) = capture_target(&pair).unwrap();
    let result2 = delete_confirmed_tree(&pair, &target2, &|| false).unwrap();
    assert_eq!(result2.status, OutcomeStatus::Completed);
    assert!(result2.freed_bytes > 0);
    assert!(
        result2.freed_bytes <= 3 * 1024 * 1024,
        "clone pair physical bytes must be counted once, got {}",
        result2.freed_bytes
    );
}

#[test]
fn hardlink_tree_delete_distinguishes_internal_and_external_links() {
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    // External link: the shared blocks stay alive after deleting the tree.
    let outside = root.join("outside.bin");
    fs::write(&outside, vec![1u8; 1024 * 1024]).unwrap();
    let tree = root.join("tree-ext");
    fs::create_dir_all(&tree).unwrap();
    fs::hard_link(&outside, tree.join("link.bin")).unwrap();
    let (target, _) = capture_target(&tree).unwrap();
    let res = delete_confirmed_tree(&tree, &target, &|| false).unwrap();
    assert_eq!(res.freed_bytes, 0);
    assert!(outside.exists());

    // Internal links: all links removed with the tree -> physical bytes freed.
    let tree2 = root.join("tree-int");
    fs::create_dir_all(&tree2).unwrap();
    let a = tree2.join("a.bin");
    fs::write(&a, vec![2u8; 1024 * 1024]).unwrap();
    fs::hard_link(&a, tree2.join("b.bin")).unwrap();
    let (target2, _) = capture_target(&tree2).unwrap();
    let res2 = delete_confirmed_tree(&tree2, &target2, &|| false).unwrap();
    assert!(res2.freed_bytes > 0);
    assert!(res2.freed_bytes <= 2 * 1024 * 1024);
}

#[test]
fn sparse_file_purge_reports_zero_allocated_release() {
    let tmp = TempDir::new().unwrap();
    let root = canon(tmp.path());
    let qroot = root.join("quarantine");
    fs::create_dir_all(&qroot).unwrap();
    let file = root.join("sparse.bin");
    let f = fs::File::create(&file).unwrap();
    f.set_len(16 * 1024 * 1024).unwrap();
    drop(f);
    let (target, _) = capture_target(&file).unwrap();
    let moved = quarantine_move(&file, &qroot, "p-sparse", "e-sparse", &target).unwrap();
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
    assert!(purged.freed_bytes < 1024 * 1024, "sparse file must not report logical size");
}
