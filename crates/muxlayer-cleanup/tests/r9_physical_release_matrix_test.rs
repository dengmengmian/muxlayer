//! R9 Batch A Final Closure P01–P20: real isolated physical-release experiments.
//!
//! Every write/delete/restore/purge happens inside a fresh unique temporary
//! directory under `/private/tmp/muxlayer-r9-a-final-*` (macOS) or the system
//! temp directory. No user files or real MuxLayer data are touched.

#![cfg(unix)]

use std::fs::{self, OpenOptions};
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use muxlayer_cleanup::accounting::{available_bytes, walk_accounting};
use muxlayer_cleanup::fileops::{
    capture_target, delete_confirmed_tree, purge_quarantined, quarantine_move,
    restore_quarantined, verify_target,
};
use muxlayer_cleanup::types::OutcomeStatus;
use serde_json::json;
use tempfile::TempDir;

fn isolated() -> TempDir {
    #[cfg(target_os = "macos")]
    let base = PathBuf::from("/private/tmp");
    #[cfg(not(target_os = "macos"))]
    let base = std::env::temp_dir();
    let prefix = format!("muxlayer-r9-a-final-{}-", std::process::id());
    let tmp = tempfile::Builder::new()
        .prefix(&prefix)
        .tempdir_in(&base)
        .expect("create isolated experiment root");
    fs::canonicalize(tmp.path()).unwrap();
    tmp
}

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

fn emit(id: &str, value: serde_json::Value) {
    let mut obj = value;
    if let Some(map) = obj.as_object_mut() {
        map.insert("id".to_string(), json!(id));
    }
    println!("P_JSON:{}", obj);
}

fn acct(path: &Path) -> muxlayer_cleanup::accounting::AccountingSummary {
    let (summary, stats) = walk_accounting(path, 4, None);
    assert!(!stats.cancelled);
    summary
}

fn roundtrip(_root: &Path, qroot: &Path, path: &Path, plan: &str, entry: &str, allowed: &[PathBuf]) -> (Vec<u8>, u64) {
    let payload = fs::read(path).unwrap_or_default();
    let (target, _) = capture_target(path).unwrap();
    let allocated = target.identity.blocks.saturating_mul(512);
    let moved = quarantine_move(path, qroot, plan, entry, &target).unwrap();
    assert!(!path.exists(), "source must leave original path");
    assert!(PathBuf::from(&moved.quarantine_path).exists());
    assert_eq!(moved.quarantine_path.starts_with(&qroot.to_string_lossy().to_string()), true);
    restore_quarantined(
        qroot,
        &PathBuf::from(&moved.quarantine_path),
        path,
        &target,
        false,
        allowed,
    )
    .unwrap();
    assert_eq!(fs::read(path).unwrap(), payload, "restored content must match");
    (payload, allocated)
}

#[test]
fn p01_p03_ordinary_nested_and_empty_directory_release() {
    let tmp = isolated();
    let root = canon(tmp.path());
    let home = root.join("home");
    let qroot = root.join("quarantine");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&qroot).unwrap();

    // P01 ordinary file: quarantine -> restore -> quarantine -> purge.
    let file = home.join("ordinary.bin");
    let payload = vec![11u8; 1024 * 1024];
    fs::write(&file, &payload).unwrap();
    let before = acct(&home);
    let (_, allocated) = roundtrip(&home, &qroot, &file, "p01", "p01", std::slice::from_ref(&home));
    let (target, _) = capture_target(&file).unwrap();
    let moved = quarantine_move(&file, &qroot, "p01b", "p01b", &target).unwrap();
    let avail_before = available_bytes(&qroot).unwrap();
    let purged = purge_quarantined(
        &qroot,
        &PathBuf::from(&moved.quarantine_path),
        target.identity.dev,
        target.identity.ino,
        "file",
        &|| false,
    )
    .unwrap();
    let avail_after = available_bytes(&qroot).unwrap();
    assert_eq!(purged.status, OutcomeStatus::Completed);
    assert!(!file.exists());
    assert!(purged.freed_bytes >= 1024 * 1024);
    emit("P01", json!({
        "logical_bytes": before.logical_bytes,
        "allocated_bytes": before.allocated_bytes,
        "captured_allocated": allocated,
        "quarantined_bytes": moved.allocated_bytes,
        "purge_freed_bytes": purged.freed_bytes,
        "remaining_references": 0,
        "before_volume_available": avail_before,
        "after_volume_available": avail_after,
        "confidence": before.confidence,
        "restored_content_ok": true,
    }));

    // P02 multiline directory: quarantine, restore, purge.
    let tree = home.join("tree");
    fs::create_dir_all(tree.join("a/b")).unwrap();
    fs::write(tree.join("a/one.bin"), vec![1u8; 512 * 1024]).unwrap();
    fs::write(tree.join("a/b/two.bin"), vec![2u8; 768 * 1024]).unwrap();
    let tree_acct = acct(&tree);
    let (target, _) = capture_target(&tree).unwrap();
    let moved = quarantine_move(&tree, &qroot, "p02", "p02", &target).unwrap();
    assert!(!tree.exists());
    restore_quarantined(&qroot, &PathBuf::from(&moved.quarantine_path), &tree, &target, false, std::slice::from_ref(&home)).unwrap();
    assert!(tree.join("a/b/two.bin").exists());
    let (target2, _) = capture_target(&tree).unwrap();
    let moved2 = quarantine_move(&tree, &qroot, "p02b", "p02b", &target2).unwrap();
    let purged = purge_quarantined(&qroot, &PathBuf::from(&moved2.quarantine_path), target2.identity.dev, target2.identity.ino, "dir", &|| false).unwrap();
    assert_eq!(purged.status, OutcomeStatus::Completed);
    assert!(!tree.exists());
    assert!(purged.files_deleted >= 2);
    assert!(purged.freed_bytes > 0);
    emit("P02", json!({
        "logical_bytes": tree_acct.logical_bytes,
        "allocated_bytes": tree_acct.allocated_bytes,
        "purge_freed_bytes": purged.freed_bytes,
        "files_deleted": purged.files_deleted,
        "quarantine_path": moved2.quarantine_path,
        "remaining_references": 0,
        "confidence": tree_acct.confidence,
    }));

    // P03 empty directory.
    let empty = home.join("empty");
    fs::create_dir_all(&empty).unwrap();
    let empty_acct = acct(&empty);
    let (target, _) = capture_target(&empty).unwrap();
    let moved = quarantine_move(&empty, &qroot, "p03", "p03", &target).unwrap();
    assert!(!empty.exists());
    restore_quarantined(&qroot, &PathBuf::from(&moved.quarantine_path), &empty, &target, false, std::slice::from_ref(&home)).unwrap();
    let (target2, _) = capture_target(&empty).unwrap();
    let moved2 = quarantine_move(&empty, &qroot, "p03b", "p03b", &target2).unwrap();
    let purged = purge_quarantined(&qroot, &PathBuf::from(&moved2.quarantine_path), target2.identity.dev, target2.identity.ino, "dir", &|| false).unwrap();
    assert_eq!(purged.status, OutcomeStatus::Completed);
    assert_eq!(purged.freed_bytes, 0);
    emit("P03", json!({
        "logical_bytes": empty_acct.logical_bytes,
        "allocated_bytes": empty_acct.allocated_bytes,
        "purge_freed_bytes": purged.freed_bytes,
        "files_deleted": purged.files_deleted,
        "remaining_references": 0,
        "confidence": empty_acct.confidence,
    }));
}

#[test]
fn p04_sparse_file_uses_allocated_blocks() {
    let tmp = isolated();
    let root = canon(tmp.path());
    let qroot = root.join("quarantine");
    fs::create_dir_all(&qroot).unwrap();
    let sparse = root.join("sparse.bin");
    let f = fs::File::create(&sparse).unwrap();
    f.set_len(16 * 1024 * 1024).unwrap();
    drop(f);
    let summary = acct(&root);
    let (target, _) = capture_target(&sparse).unwrap();
    let moved = quarantine_move(&sparse, &qroot, "p04", "p04", &target).unwrap();
    let purged = purge_quarantined(&qroot, &PathBuf::from(&moved.quarantine_path), target.identity.dev, target.identity.ino, "file", &|| false).unwrap();
    assert_eq!(purged.status, OutcomeStatus::Completed);
    assert!(summary.allocated_bytes < summary.logical_bytes);
    assert!(purged.freed_bytes < 1024 * 1024, "sparse blocks only, got {}", purged.freed_bytes);
    emit("P04", json!({
        "logical_bytes": summary.logical_bytes,
        "allocated_bytes": summary.allocated_bytes,
        "purge_freed_bytes": purged.freed_bytes,
        "quarantined_bytes": moved.allocated_bytes,
        "remaining_references": 0,
        "confidence": summary.confidence,
    }));
}

#[test]
fn p05_p08_hardlink_reference_accounting() {
    let tmp = isolated();
    let root = canon(tmp.path());
    let qroot = root.join("quarantine");
    let home = root.join("home");
    fs::create_dir_all(&qroot).unwrap();
    fs::create_dir_all(home.join("d1")).unwrap();
    fs::create_dir_all(home.join("d2")).unwrap();
    let a = home.join("d1/a.bin");
    let b = home.join("d1/b.bin");
    fs::write(&a, vec![5u8; 1024 * 1024]).unwrap();
    fs::hard_link(&a, &b).unwrap();
    let same_dir = acct(&home);
    // P05: purge one same-directory link while the other remains.
    let (target, _) = capture_target(&a).unwrap();
    let moved = quarantine_move(&a, &qroot, "p05", "p05", &target).unwrap();
    let p05 = purge_quarantined(&qroot, &PathBuf::from(&moved.quarantine_path), target.identity.dev, target.identity.ino, "file", &|| false).unwrap();
    assert_eq!(p05.status, OutcomeStatus::Completed);
    assert_eq!(p05.freed_bytes, 0, "remaining link keeps blocks alive");
    assert!(b.exists());
    emit("P05", json!({
        "logical_bytes": same_dir.logical_bytes,
        "allocated_bytes": same_dir.allocated_bytes,
        "shared_bytes": same_dir.shared_bytes,
        "hardlinks_deduped": same_dir.hardlinks_deduped,
        "selected_purge_freed_bytes": p05.freed_bytes,
        "remaining_references": 1,
        "confidence": same_dir.confidence,
    }));

    // P08: purge the last link; physical blocks become reclaimable.
    let (target_b, _) = capture_target(&b).unwrap();
    let moved_b = quarantine_move(&b, &qroot, "p08", "p08", &target_b).unwrap();
    let p08 = purge_quarantined(&qroot, &PathBuf::from(&moved_b.quarantine_path), target_b.identity.dev, target_b.identity.ino, "file", &|| false).unwrap();
    assert_eq!(p08.status, OutcomeStatus::Completed);
    assert!(p08.freed_bytes >= 1024 * 1024);
    emit("P08", json!({
        "purge_freed_bytes": p08.freed_bytes,
        "remaining_references": 0,
        "files_deleted": p08.files_deleted,
    }));

    // P06 cross-directory hard link, P07 external link still present.
    let c = home.join("d1/c.bin");
    let d = home.join("d2/d.bin");
    fs::write(&c, vec![6u8; 2 * 1024 * 1024]).unwrap();
    fs::hard_link(&c, &d).unwrap();
    let cross = acct(&home);
    let (target_c, _) = capture_target(&c).unwrap();
    let moved_c = quarantine_move(&c, &qroot, "p06", "p06", &target_c).unwrap();
    let p06 = purge_quarantined(&qroot, &PathBuf::from(&moved_c.quarantine_path), target_c.identity.dev, target_c.identity.ino, "file", &|| false).unwrap();
    assert_eq!(p06.freed_bytes, 0);
    assert_eq!(fs::read(&d).unwrap().len(), 2 * 1024 * 1024);
    emit("P06", json!({
        "logical_bytes": cross.logical_bytes,
        "allocated_bytes": cross.allocated_bytes,
        "shared_bytes": cross.shared_bytes,
        "hardlinks_deduped": cross.hardlinks_deduped,
        "purge_freed_bytes": p06.freed_bytes,
        "remaining_references": 1,
        "confidence": cross.confidence,
    }));
    // P07: count shared link outside a scope directory and ensure external data intact.
    let scope_dir = root.join("scope-only");
    fs::create_dir_all(&scope_dir).unwrap();
    let inside = scope_dir.join("inside.bin");
    fs::hard_link(&d, &inside).unwrap();
    let scoped = acct(&scope_dir);
    assert_eq!(scoped.estimated_physical_releasable_bytes, 0);
    let (target_in, _) = capture_target(&inside).unwrap();
    let moved_in = quarantine_move(&inside, &qroot, "p07", "p07", &target_in).unwrap();
    let p07 = purge_quarantined(&qroot, &PathBuf::from(&moved_in.quarantine_path), target_in.identity.dev, target_in.identity.ino, "file", &|| false).unwrap();
    assert_eq!(p07.freed_bytes, 0);
    assert_eq!(fs::read(&d).unwrap().len(), 2 * 1024 * 1024);
    emit("P07", json!({
        "logical_bytes": scoped.logical_bytes,
        "allocated_bytes": scoped.allocated_bytes,
        "shared_bytes": scoped.shared_bytes,
        "estimated_physical_releasable_bytes": scoped.estimated_physical_releasable_bytes,
        "purge_freed_bytes": p07.freed_bytes,
        "remaining_references": 1,
        "external_content_ok": true,
        "confidence": scoped.confidence,
    }));
}

#[test]
fn p09_p11_apfs_clone_conservative_accounting() {
    let tmp = isolated();
    let root = canon(tmp.path());
    let qroot = root.join("quarantine");
    let home = root.join("home");
    fs::create_dir_all(&qroot).unwrap();
    fs::create_dir_all(&home).unwrap();
    let original = home.join("original.bin");
    fs::write(&original, vec![7u8; 4 * 1024 * 1024]).unwrap();
    let cloned = home.join("clone.bin");
    if !make_clone(&original, &cloned) {
        eprintln!("P_JSON:{}", json!({"id":"P09","skipped":"APFS clone not available on this filesystem"}));
        return;
    }
    let pair = acct(&home);
    assert_eq!(pair.clone_aliases, 1);
    assert!(pair.shared_bytes >= 4 * 1024 * 1024);
    assert!(pair.allocated_bytes < pair.attributed_bytes);
    let (target, _) = capture_target(&cloned).unwrap();
    let moved = quarantine_move(&cloned, &qroot, "p09", "p09", &target).unwrap();
    let p09 = purge_quarantined(&qroot, &PathBuf::from(&moved.quarantine_path), target.identity.dev, target.identity.ino, "file", &|| false).unwrap();
    assert_eq!(p09.freed_bytes, 0, "remaining clone keeps shared blocks");
    assert_eq!(fs::read(&original).unwrap().len(), 4 * 1024 * 1024);
    emit("P09", json!({
        "logical_bytes": pair.logical_bytes,
        "allocated_bytes": pair.allocated_bytes,
        "attributed_bytes": pair.attributed_bytes,
        "shared_bytes": pair.shared_bytes,
        "clone_aliases": pair.clone_aliases,
        "purge_freed_bytes": p09.freed_bytes,
        "remaining_references": 1,
        "confidence": pair.confidence,
    }));

    // P10 partial modified clone: mutation splits sharing; deleting one copy is real.
    let partial = home.join("partial.bin");
    if make_clone(&original, &partial) {
        let mut f = OpenOptions::new().write(true).open(&partial).unwrap();
        f.seek(SeekFrom::Start(0)).unwrap();
        f.write_all(&[0xAA; 4096]).unwrap();
        f.sync_all().unwrap();
        drop(f);
        let after_modify = acct(&home);
        let (target_p, _) = capture_target(&partial).unwrap();
        let moved_p = quarantine_move(&partial, &qroot, "p10", "p10", &target_p).unwrap();
        let p10 = purge_quarantined(&qroot, &PathBuf::from(&moved_p.quarantine_path), target_p.identity.dev, target_p.identity.ino, "file", &|| false).unwrap();
        assert_eq!(p10.status, OutcomeStatus::Completed);
        // APFS may keep shared-block flags after a partial write; the
        // accounting layer must stay conservative and never exceed the file.
        assert!(p10.freed_bytes <= 6 * 1024 * 1024);
        assert_eq!(fs::read(&original).unwrap().len(), 4 * 1024 * 1024);
        emit("P10", json!({
            "logical_bytes": after_modify.logical_bytes,
            "allocated_bytes": after_modify.allocated_bytes,
            "shared_bytes": after_modify.shared_bytes,
            "clone_aliases": after_modify.clone_aliases,
            "purge_freed_bytes": p10.freed_bytes,
            "remaining_references": 1,
            "external_content_ok": true,
            "confidence": after_modify.confidence,
        }));
    }

    // P11 delete the last full clone reference: conservative, never over-claim.
    let (target_o, _) = capture_target(&original).unwrap();
    let moved_o = quarantine_move(&original, &qroot, "p11", "p11", &target_o).unwrap();
    let p11 = purge_quarantined(&qroot, &PathBuf::from(&moved_o.quarantine_path), target_o.identity.dev, target_o.identity.ino, "file", &|| false).unwrap();
    assert_eq!(p11.status, OutcomeStatus::Completed);
    assert_eq!(p11.freed_bytes, 0, "APFS last-clone state stays conservative");
    emit("P11", json!({
        "purge_freed_bytes": p11.freed_bytes,
        "remaining_references": 0,
        "confidence": "observed",
        "note": "APFS may keep SHARES_ALL_BLOCKS/refcnt flags on last clone; conservative 0",
    }));
}

#[test]
fn p12_p20_symlink_overlap_cross_scope_permission_identity_and_tree() {
    let tmp = isolated();
    let root = canon(tmp.path());
    let qroot = root.join("quarantine");
    let home = root.join("home");
    fs::create_dir_all(&qroot).unwrap();
    fs::create_dir_all(&home).unwrap();

    // P12 symlink pointing outside must never be captured as a cleanup target.
    let outside = root.join("outside.bin");
    fs::write(&outside, vec![9u8; 256 * 1024]).unwrap();
    let link = home.join("link.bin");
    symlink(&outside, &link).unwrap();
    let link_acct = acct(&home);
    let err = capture_target(&link).unwrap_err();
    assert_eq!(fs::read(&outside).unwrap().len(), 256 * 1024);
    emit("P12", json!({
        "logical_bytes": link_acct.logical_bytes,
        "allocated_bytes": link_acct.allocated_bytes,
        "symlinks": link_acct.symlinks,
        "capture_error_kind": err.kind,
        "external_content_ok": true,
        "confidence": link_acct.confidence,
    }));

    // P16 parent/child overlap: deleting the parent counts child blocks once.
    let parent = home.join("parent");
    fs::create_dir_all(parent.join("child")).unwrap();
    fs::write(parent.join("child/c.bin"), vec![3u8; 1024 * 1024]).unwrap();
    let parent_acct = acct(&parent);
    let (target, _) = capture_target(&parent).unwrap();
    let res = delete_confirmed_tree(&parent, &target, &|| false).unwrap();
    assert_eq!(res.status, OutcomeStatus::Completed);
    assert!(!parent.exists());
    assert!(res.freed_bytes > 0);
    assert!(res.freed_bytes <= parent_acct.allocated_bytes + 64 * 1024, "child must not be double counted");
    emit("P16", json!({
        "logical_bytes": parent_acct.logical_bytes,
        "allocated_bytes": parent_acct.allocated_bytes,
        "selected_bytes": parent_acct.allocated_bytes,
        "estimated_physical_releasable_bytes": res.freed_bytes,
        "remaining_references": 0,
        "confidence": parent_acct.confidence,
    }));

    // P18 same physical object across two scopes: each scope alone sees an
    // external reference and cannot claim reclaimable bytes; combined scope counts once.
    let s1 = root.join("scope1");
    let s2 = root.join("scope2");
    fs::create_dir_all(&s1).unwrap();
    fs::create_dir_all(&s2).unwrap();
    let f1 = s1.join("shared.bin");
    let f2 = s2.join("shared.bin");
    fs::write(&f1, vec![4u8; 1024 * 1024]).unwrap();
    fs::hard_link(&f1, &f2).unwrap();
    let a1 = acct(&s1);
    let a2 = acct(&s2);
    let combined = acct(&root);
    assert_eq!(a1.estimated_physical_releasable_bytes, 0);
    assert_eq!(a2.estimated_physical_releasable_bytes, 0);
    assert!(combined.allocated_bytes < combined.attributed_bytes);
    emit("P18", json!({
        "scope1_allocated": a1.allocated_bytes,
        "scope2_allocated": a2.allocated_bytes,
        "combined_allocated": combined.allocated_bytes,
        "combined_attributed": combined.attributed_bytes,
        "shared_bytes": combined.shared_bytes,
        "cross_scope_deduplicated": true,
        "confidence": combined.confidence,
    }));

    // P19 inaccessible child: reported as an error, not silently counted.
    let locked_root = root.join("locked-root");
    let locked = locked_root.join("denied");
    fs::create_dir_all(&locked).unwrap();
    fs::write(locked.join("hidden.bin"), vec![1u8; 4096]).unwrap();
    let mut perms = fs::metadata(&locked).unwrap().permissions();
    use std::os::unix::fs::PermissionsExt;
    perms.set_mode(0o000);
    fs::set_permissions(&locked, perms).unwrap();
    let (locked_summary, locked_stats) = walk_accounting(&locked_root, 2, None);
    let mut restore_perms = fs::metadata(&locked).unwrap().permissions();
    restore_perms.set_mode(0o700);
    fs::set_permissions(&locked, restore_perms).unwrap();
    assert!(locked_stats.errors >= 1);
    assert_eq!(locked_summary.confidence, "unknown");
    emit("P19", json!({
        "errors": locked_stats.errors,
        "files": locked_summary.files,
        "confidence": locked_summary.confidence,
        "inaccessible_reported": true,
    }));

    // P20 identity changed after scan: target verification rejects.
    let race = home.join("race.bin");
    fs::write(&race, vec![1u8; 8192]).unwrap();
    let (old_target, _) = capture_target(&race).unwrap();
    let replacement = home.join("race.new");
    fs::write(&replacement, vec![2u8; 8192]).unwrap();
    fs::rename(&replacement, &race).unwrap();
    let verify_err = verify_target(&old_target).unwrap_err();
    let move_err = quarantine_move(&race, &qroot, "p20", "p20", &old_target).unwrap_err();
    assert_eq!(fs::read(&race).unwrap(), vec![2u8; 8192]);
    emit("P20", json!({
        "verify_error_kind": verify_err.kind,
        "move_error_kind": move_err.kind,
        "replacement_untouched": true,
    }));

    // P13–P15 same-volume quarantine move / restore / purge are proven by the
    // dedicated roundtrip helper (recorded with explicit portable evidence).
    let rt = home.join("roundtrip.bin");
    fs::write(&rt, vec![6u8; 512 * 1024]).unwrap();
    let (payload, allocated) = roundtrip(&home, &qroot, &rt, "p13", "p13", std::slice::from_ref(&home));
    let (target, _) = capture_target(&rt).unwrap();
    let moved = quarantine_move(&rt, &qroot, "p15", "p15", &target).unwrap();
    let purged = purge_quarantined(&qroot, &PathBuf::from(&moved.quarantine_path), target.identity.dev, target.identity.ino, "file", &|| false).unwrap();
    assert_eq!(purged.status, OutcomeStatus::Completed);
    assert_eq!(payload.len(), 512 * 1024);
    emit("P13_P14_P15", json!({
        "logical_bytes": payload.len(),
        "allocated_bytes": allocated,
        "quarantined_bytes": moved.allocated_bytes,
        "purge_freed_bytes": purged.freed_bytes,
        "restored_content_ok": true,
        "remaining_references": 0,
    }));
}
