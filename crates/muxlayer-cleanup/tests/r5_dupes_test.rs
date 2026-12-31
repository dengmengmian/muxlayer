//! R5-C duplicate detection tests: staged detection, traps, hardlinks, verification.

use std::fs;
use std::io::{Seek, SeekFrom, Write};
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use muxlayer_cleanup::dupes::{
    quick_fingerprint, scan_duplicates, verify_duplicate_copy, verify_duplicate_keep, DupKeepRef,
    DupScanOptions,
};
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::types::ProtectionRule;

fn write(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn canon(p: &Path) -> PathBuf {
    fs::canonicalize(p).unwrap()
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

struct Lab {
    root: PathBuf,
    home: PathBuf,
    work: PathBuf,
    policy: ProtectionPolicy,
}

fn build() -> Lab {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    std::mem::forget(tmp);
    let home = root.join("home");
    let work = root.join("work");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&work).unwrap();

    // 1. same name, different content.
    write(&work.join("a/same.bin"), &pattern(40_960, 1));
    write(&work.join("b/same.bin"), &pattern(40_960, 2));
    // 2. same content, different names (100 KiB).
    let shared = pattern(100_000, 9);
    write(&work.join("c1/original.dat"), &shared);
    write(&work.join("c2/renamed.dat"), &shared);
    // 3. same size, different content.
    write(&work.join("x1/x.bin"), &pattern(65_536, 3));
    write(&work.join("x2/y.bin"), &pattern(65_536, 4));
    // 4. same head/tail, different middle.
    let mut h1 = vec![7u8; 100_000];
    let mut h2 = h1.clone();
    h2[50_000] = 8;
    h1[1] = 7;
    write(&work.join("h/h1.bin"), &h1);
    write(&work.join("h/h2.bin"), &h2);
    // 5. quick-fingerprint collision: same head/mid-sample/tail, differ outside samples.
    let mut q1 = vec![5u8; 120_000];
    let mut q2 = q1.clone();
    q1[20_000] = 11;
    q2[20_000] = 12;
    write(&work.join("q/q1.bin"), &q1);
    write(&work.join("q/q2.bin"), &q2);
    // 6. three identical copies (50 KiB).
    let three = pattern(51_200, 21);
    write(&work.join("g1/a.txt"), &three);
    write(&work.join("g2/b.txt"), &three);
    write(&work.join("g3/c.txt"), &three);
    // 7. bigger identical pair (2 MiB).
    let big = pattern(2 * 1024 * 1024, 33);
    write(&work.join("big1/movie.mp4"), &big);
    write(&work.join("big2/movie-copy.mp4"), &big);
    // 8. empty files never grouped.
    write(&work.join("e1/empty1"), b"");
    write(&work.join("e2/empty2"), b"");
    // 9. hardlink pair (same inode) -> hardlink group only.
    write(&work.join("hl/orig.bin"), &pattern(30_000, 44));
    fs::hard_link(work.join("hl/orig.bin"), work.join("hl/link.bin")).unwrap();
    // 10. symlink never counted.
    symlink(work.join("c1/original.dat"), work.join("c3-link.dat")).unwrap();
    // 11. package / .git / node_modules / target internals skipped.
    let inner = pattern(50_000, 55);
    write(&work.join("Package.app/Contents/a.bin"), &inner);
    write(&work.join("Package.app/Contents/b.bin"), &inner);
    write(&work.join("repo/.git/objects/a"), &inner);
    write(&work.join("repo/.git/objects/b"), &inner);
    write(&work.join("node_modules/pkg/a.js"), &inner);
    write(&work.join("node_modules/pkg/b.js"), &inner);
    write(&work.join("target/debug/a.o"), &inner);
    write(&work.join("target/debug/b.o"), &inner);
    // 12. database files skipped.
    write(&work.join("db1/data.sqlite"), &pattern(40_000, 66));
    write(&work.join("db2/data.sqlite"), &pattern(40_000, 66));
    // 13. protected files (.env / keys / user protected) never read or grouped.
    write(&work.join("secret1/.env"), b"SECRET=one\nSECRET=two\n");
    write(&work.join("secret2/.env"), b"SECRET=one\nSECRET=two\n");
    write(&work.join("secret1/id_rsa"), &pattern(30_000, 77));
    write(&work.join("secret2/id_rsa"), &pattern(30_000, 77));
    // 14. ~/Library contents identical but skipped.
    write(&home.join("Library/Caches/a.bin"), &pattern(60_000, 88));
    write(&work.join("twin-of-cache.bin"), &pattern(60_000, 88));
    // 15. user-protected file pair skipped.
    write(&work.join("keepme1/user.dat"), &pattern(45_000, 99));
    write(&work.join("keepme2/user.dat"), &pattern(45_000, 99));
    let rules = vec![ProtectionRule {
        id: "p1".into(),
        kind: "path".into(),
        value: work.join("keepme1").to_string_lossy().to_string(),
        note: None,
    }];
    let policy = ProtectionPolicy::new(&rules, &[]);
    Lab {
        root,
        home,
        work,
        policy,
    }
}

fn scan(lab: &Lab, min: u64) -> muxlayer_cleanup::dupes::DupScanResult {
    let opts = DupScanOptions {
        roots: vec![lab.root.to_string_lossy().into_owned()],
        min_size_bytes: min,
        max_size_bytes: None,
        max_candidates: 50_000,
        max_groups: 200,
    };
    scan_duplicates(&opts, Some(&lab.home), &lab.policy, &|| false, &|_| {})
}

fn group_for<'a>(
    r: &'a muxlayer_cleanup::dupes::DupScanResult,
    suffix: &str,
) -> Option<&'a muxlayer_cleanup::dupes::DupGroup> {
    r.groups
        .iter()
        .find(|g| g.copies.iter().any(|c| c.path.ends_with(suffix)))
}

#[test]
fn staged_detection_groups_and_negative_samples() {
    let lab = build();
    let r = scan(&lab, 16_384);
    assert_eq!(r.state, "completed");
    assert!(!r.cancelled);

    // 100 KiB same content different names.
    let g = group_for(&r, "c1/original.dat").expect("c1/c2 duplicate group");
    assert_eq!(g.copies.len(), 2);
    assert!(g.copies.iter().any(|c| c.path.ends_with("c2/renamed.dat")));
    assert_eq!(g.size_bytes, 100_000);
    assert_eq!(g.keep_index, 0);
    assert!(g.copies[g.keep_index].recommended_keep);
    assert!(g.reclaimable_estimated_bytes > 0);
    assert!(g.reclaimable_estimated_bytes < g.total_allocated_bytes);
    assert!(g.clone_uncertain);

    // 3 copies group.
    let three = group_for(&r, "g1/a.txt").expect("three-copy group");
    assert_eq!(three.copies.len(), 3);
    assert_eq!(
        three.reclaimable_estimated_bytes,
        three.total_allocated_bytes - three.copies[three.keep_index].allocated_bytes
    );
    assert_eq!(
        three.copies.iter().filter(|c| c.recommended_keep).count(),
        1
    );

    // 2 MiB pair.
    let big = group_for(&r, "big1/movie.mp4").expect("big pair group");
    assert_eq!(big.copies.len(), 2);

    // Negative: same name different content / same size different content.
    assert!(group_for(&r, "a/same.bin").is_none());
    assert!(group_for(&r, "x1/x.bin").is_none());
    // Negative: head/tail same, middle differs (quick sample catches mid).
    assert!(group_for(&r, "h/h1.bin").is_none());
    // Quick-fingerprint collision: identical quick fp but full hash differs.
    let qfp1 = quick_fingerprint(&lab.work.join("q/q1.bin")).unwrap();
    let qfp2 = quick_fingerprint(&lab.work.join("q/q2.bin")).unwrap();
    assert_eq!(qfp1, qfp2, "test fixture must collide on quick fingerprint");
    assert!(
        group_for(&r, "q/q1.bin").is_none(),
        "full hash must separate collision"
    );
    // Empty files excluded.
    assert_eq!(r.groups.iter().filter(|g| g.size_bytes == 0).count(), 0);
    // Skipped internals.
    for suffix in [
        "Package.app/Contents/a.bin",
        ".git/objects/a",
        "node_modules/pkg/a.js",
        "target/debug/a.o",
        "db1/data.sqlite",
        ".env",
        "id_rsa",
        "keepme1/user.dat",
        "twin-of-cache.bin",
        "c3-link.dat",
    ] {
        assert!(
            group_for(&r, suffix).is_none(),
            "{suffix} must not be in a duplicate group"
        );
    }
    // Hardlinks reported separately, never in duplicate groups.
    assert_eq!(r.hardlink_groups.len(), 1);
    let hl = &r.hardlink_groups[0];
    assert_eq!(hl.paths.len(), 2);
    assert!(hl.note.contains("硬链接"));
    assert!(group_for(&r, "hl/orig.bin").is_none());
    assert!(group_for(&r, "hl/link.bin").is_none());

    // Counts and totals consistency.
    let count: u32 = r.groups.iter().map(|g| g.copies.len() as u32).sum();
    assert_eq!(r.duplicate_file_count, count);
    assert_eq!(
        r.reclaimable_estimated_bytes,
        r.groups
            .iter()
            .map(|g| g.reclaimable_estimated_bytes)
            .sum::<u64>()
    );
    // Sorted by reclaimable desc.
    for w in r.groups.windows(2) {
        assert!(w[0].reclaimable_estimated_bytes >= w[1].reclaimable_estimated_bytes);
    }
    assert!(r.bytes_hashed >= 2 * 2 * 1024 * 1024);

    // Group id uniqueness.
    let mut ids = std::collections::HashSet::new();
    for g in &r.groups {
        assert!(ids.insert(g.id.clone()));
    }
}

#[test]
fn min_size_and_root_guards() {
    let lab = build();
    // Default-like 4 MiB threshold finds nothing (largest pair is 2 MiB).
    let r = scan(&lab, 4 * 1024 * 1024);
    assert!(r.groups.is_empty());
    assert!(r.hardlink_groups.is_empty());
    // Zero-byte never included even with min 0.
    let r0 = scan(&lab, 0);
    assert_eq!(r0.groups.iter().filter(|g| g.size_bytes == 0).count(), 0);
    assert!(group_for(&r0, "g1/a.txt").is_some());

    // Root inside ~/Library is refused.
    let opts = DupScanOptions {
        roots: vec![lab
            .home
            .join("Library/Caches")
            .to_string_lossy()
            .into_owned()],
        min_size_bytes: 0,
        max_size_bytes: None,
        max_candidates: 1000,
        max_groups: 10,
    };
    let bad = scan_duplicates(&opts, Some(&lab.home), &lab.policy, &|| false, &|_| {});
    assert_eq!(bad.state, "failed");
    assert!(bad.invalid_roots.iter().any(|m| m.contains("Library")));

    // System root refused.
    let opts = DupScanOptions {
        roots: vec!["/".into()],
        ..Default::default()
    };
    let bad2 = scan_duplicates(&opts, Some(&lab.home), &lab.policy, &|| false, &|_| {});
    assert_eq!(bad2.state, "failed");
}

#[test]
fn cancellation_and_truncation() {
    let lab = build();
    let opts = DupScanOptions {
        roots: vec![lab.root.to_string_lossy().into_owned()],
        min_size_bytes: 16_384,
        max_size_bytes: None,
        max_candidates: 1000,
        max_groups: 1,
    };
    let r = scan_duplicates(&opts, Some(&lab.home), &lab.policy, &|| false, &|_| {});
    assert!(r.truncated, "max_groups=1 truncates");
    assert_eq!(r.groups.len(), 1);

    let calls = std::cell::Cell::new(0u32);
    let opts2 = DupScanOptions {
        min_size_bytes: 16_384,
        ..opts.clone()
    };
    let c = scan_duplicates(
        &opts2,
        Some(&lab.home),
        &lab.policy,
        &|| {
            let n = calls.get();
            calls.set(n + 1);
            n > 5
        },
        &|_| {},
    );
    assert!(c.cancelled);
    assert_eq!(c.state, "cancelled");
}

#[test]
fn execution_verification_detects_changed_and_tampered_copies() {
    let lab = build();
    let r = scan(&lab, 16_384);
    let g = group_for(&r, "c1/original.dat").expect("group");
    let keep = &g.copies[g.keep_index];
    let other = &g.copies[1 - g.keep_index];
    let keep_ref = DupKeepRef {
        path: keep.path.clone(),
        identity: keep.identity.clone(),
        sha256: g.sha256.clone(),
        size_bytes: keep.size_bytes,
    };
    // Baseline passes.
    verify_duplicate_keep(&keep_ref, &|| false).unwrap();
    verify_duplicate_copy(Path::new(&other.path), &other.identity, &g.sha256, &|| {
        false
    })
    .unwrap();
    // Cancellation propagates.
    assert_eq!(
        verify_duplicate_copy(Path::new(&other.path), &other.identity, &g.sha256, &|| true)
            .unwrap_err(),
        "cancelled"
    );

    // Tamper the candidate: same size, same mtime restored, different content.
    let p = PathBuf::from(&other.path);
    let original_mtime = fs::symlink_metadata(&p).unwrap().modified().unwrap();
    let mut f = fs::OpenOptions::new().write(true).open(&p).unwrap();
    f.seek(SeekFrom::Start(0)).unwrap();
    f.write_all(&pattern(other.size_bytes as usize, 200))
        .unwrap();
    f.flush().unwrap();
    drop(f);
    fs::OpenOptions::new()
        .read(true)
        .open(&p)
        .unwrap()
        .set_modified(original_mtime)
        .unwrap();
    let meta = fs::symlink_metadata(&p).unwrap();
    use std::os::unix::fs::MetadataExt;
    assert_eq!(meta.len(), other.identity.size, "same size");
    assert_eq!(meta.mtime(), other.identity.mtime_ns / 1_000_000_000);
    let err = verify_duplicate_copy(Path::new(&other.path), &other.identity, &g.sha256, &|| {
        false
    })
    .unwrap_err();
    assert_eq!(
        err, "hash_mismatch",
        "full hash verification must catch same-stat tampering"
    );

    // Delete keep copy -> verification fails with changed.
    fs::remove_file(&keep.path).unwrap();
    assert_eq!(
        verify_duplicate_keep(&keep_ref, &|| false).unwrap_err(),
        "changed"
    );

    // Tamper keep copy content (same size) -> hash_mismatch.
    let g2 = group_for(&r, "g1/a.txt").unwrap();
    let k2 = &g2.copies[g2.keep_index];
    let kp = PathBuf::from(&k2.path);
    let m = fs::symlink_metadata(&kp).unwrap().modified().unwrap();
    let mut f = fs::OpenOptions::new().write(true).open(&kp).unwrap();
    f.seek(SeekFrom::Start(100)).unwrap();
    f.write_all(&[0xEE, 0xFF, 0xAA]).unwrap();
    f.flush().unwrap();
    drop(f);
    fs::OpenOptions::new()
        .read(true)
        .open(&kp)
        .unwrap()
        .set_modified(m)
        .unwrap();
    let ref2 = DupKeepRef {
        path: k2.path.clone(),
        identity: k2.identity.clone(),
        sha256: g2.sha256.clone(),
        size_bytes: k2.size_bytes,
    };
    let err = verify_duplicate_keep(&ref2, &|| false).unwrap_err();
    assert_eq!(err, "hash_mismatch");
}

#[test]
fn nested_roots_do_not_duplicate_candidates_or_inflate_reclaimable() {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    let work = root.join("work");
    let data = pattern(90_000, 21);
    write(&work.join("a/one.bin"), &data);
    write(&work.join("sub/b/two.bin"), &data);
    let policy = ProtectionPolicy::new(&[], &[]);
    let opts = DupScanOptions {
        roots: vec![
            work.to_string_lossy().into_owned(),
            work.join("sub").to_string_lossy().into_owned(),
        ],
        min_size_bytes: 0,
        ..Default::default()
    };
    let res = scan_duplicates(&opts, Some(&root), &policy, &|| false, &|_| {});
    let group = res
        .groups
        .iter()
        .find(|g| g.copies.iter().any(|c| c.path.ends_with("one.bin")))
        .expect("duplicate group");
    assert_eq!(
        group.copies.len(),
        2,
        "nested root must not add a second copy entry"
    );
    assert!(group.reclaimable_estimated_bytes <= 100_000);
}

#[test]
fn hardlinked_object_grouped_with_independent_content_copy() {
    let tmp = tempfile::tempdir().unwrap();
    let root = canon(tmp.path());
    let work = root.join("work");
    let data = pattern(70_000, 91);
    write(&work.join("a/orig.bin"), &data);
    write(&work.join("c/copy.bin"), &data);
    fs::create_dir_all(work.join("b")).unwrap();
    fs::hard_link(work.join("a/orig.bin"), work.join("b/alias.bin")).unwrap();
    let policy = ProtectionPolicy::new(&[], &[]);
    let opts = DupScanOptions {
        roots: vec![work.to_string_lossy().into_owned()],
        min_size_bytes: 0,
        ..Default::default()
    };
    let res = scan_duplicates(&opts, Some(&root), &policy, &|| false, &|_| {});
    let group = res
        .groups
        .iter()
        .find(|g| {
            g.copies.iter().any(|c| {
                c.path.ends_with("orig.bin")
                    || c.hardlink_paths.iter().any(|p| p.ends_with("orig.bin"))
            })
        })
        .expect("hardlinked object must still form a duplicate group with independent copy");
    assert_eq!(
        group.copies.len(),
        2,
        "hardlink alias must not be counted as an independent copy: {:?}",
        group.copies.iter().map(|c| &c.path).collect::<Vec<_>>()
    );
    assert!(
        group.copies.iter().any(|c| c.path.ends_with("alias.bin")
            && c.hardlink_paths.iter().any(|p| p.ends_with("orig.bin"))
            || c.path.ends_with("orig.bin")
                && c.hardlink_paths.iter().any(|p| p.ends_with("alias.bin"))),
        "group must expose hardlink relationship: {:?}",
        group
            .copies
            .iter()
            .map(|c| (&c.path, &c.hardlink_paths))
            .collect::<Vec<_>>()
    );
    let expected_reclaim: u64 = group
        .copies
        .iter()
        .enumerate()
        .filter(|(i, _)| *i != group.keep_index)
        .filter(|(_, c)| c.identity.nlink <= 1)
        .map(|(_, c)| c.allocated_bytes)
        .sum();
    assert_eq!(group.reclaimable_estimated_bytes, expected_reclaim);
    assert_eq!(res.duplicate_file_count, 2);
    // The two aliases still appear in the hardlink explanation group.
    assert!(res
        .hardlink_groups
        .iter()
        .any(|h| h.paths.iter().any(|p| p.ends_with("orig.bin"))
            && h.paths.iter().any(|p| p.ends_with("alias.bin"))));
}
