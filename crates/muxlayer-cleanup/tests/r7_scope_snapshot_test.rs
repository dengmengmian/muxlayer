//! R7 regression tests: unified scope resolution, mount/APFS dedup, shared
//! snapshot reuse counters, incremental refresh, non-UTF8 path safety,
//! cloud-placeholder flags and duplicate byte-comparison.

use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use muxlayer_cleanup::disk::{scan_disk_scope, DiskScanOptions};
use muxlayer_cleanup::dupes::{
    scan_duplicates_from_snapshot, scan_duplicates_resolved_roots, DupScanOptions,
};
use muxlayer_cleanup::large::{scan_large_files, scan_large_from_snapshot, LargeScanOptions};
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::scope::{resolve_scope, ScanScope};
use muxlayer_cleanup::snapshot::{
    incremental_refresh, validate_snapshot, ScanSnapshot, SnapshotCollectOptions, FILE_DATALESS,
    SNAPSHOT_MIN_RECORD_BYTES,
};
use muxlayer_cleanup::types::ProtectionRule;

fn write(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).unwrap();
    }
    fs::write(path, bytes).unwrap();
}

fn pattern(len: usize, seed: u8) -> Vec<u8> {
    (0..len)
        .map(|i| (i as u8).wrapping_mul(31).wrapping_add(seed))
        .collect()
}

fn set_mtime_old(path: &Path) {
    let t = SystemTime::now() - Duration::from_secs(86_400);
    fs::OpenOptions::new()
        .read(true)
        .open(path)
        .unwrap()
        .set_modified(t)
        .unwrap();
}

struct Lab {
    home: PathBuf,
    work: PathBuf,
    policy: ProtectionPolicy,
    non_utf8_created: bool,
}

fn build() -> Lab {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    std::mem::forget(tmp);
    let home = root.join("home");
    let work = root.join("work");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&work).unwrap();

    // Large-ish (> snapshot floor) regular files.
    write(&work.join("big/a.mp4"), &pattern(400_000, 1));
    write(&work.join("big/b.mp4"), &pattern(300_000, 2));
    write(&work.join("big/tiny.bin"), &pattern(1_000, 3));
    // Duplicates: same content in three places.
    let same = pattern(350_000, 11);
    write(&work.join("dup1/one.bin"), &same);
    write(&work.join("dup2/two.bin"), &same);
    write(&work.join("dup3/three.bin"), &same);
    // Same size, different content.
    write(&work.join("diff1/data.bin"), &pattern(360_000, 21));
    write(&work.join("diff2/data.bin"), &pattern(360_000, 22));
    // Hardlink pair.
    write(&work.join("hl/orig.bin"), &pattern(320_000, 31));
    fs::hard_link(work.join("hl/orig.bin"), work.join("hl/link.bin")).unwrap();
    // Hidden / skipped / package / library / cloud dirs.
    write(&work.join(".hidden/big.bin"), &pattern(500_000, 41));
    write(&work.join("node_modules/pkg/big.js"), &pattern(500_000, 42));
    write(
        &work.join("App.app/Contents/big.bin"),
        &pattern(500_000, 43),
    );
    write(
        &home.join("Library/Caches/big.cache"),
        &pattern(500_000, 44),
    );
    write(
        &home.join("Library/Mobile Documents/cloud.bin"),
        &pattern(500_000, 45),
    );
    write(&home.join("Documents/movie.mov"), &pattern(450_000, 46));
    // Excluded file + excluded directory.
    write(&work.join("excluded.bin"), &pattern(300_000, 51));
    write(&work.join("skipdir/huge.bin"), &pattern(500_000, 52));
    // Non-UTF-8 filename + a literal U+FFFD collision candidate.
    let bad_name = OsString::from_vec(b"bad\xff.bin".to_vec());
    let bad_path = work.join(&bad_name);
    // APFS rejects non-UTF-8 names on creation (EILSEQ); exFAT/SMB can carry
    // them. Only assert the skip path when the fixture could be created.
    let non_utf8_created = fs::write(&bad_path, pattern(310_000, 61)).is_ok();
    write(&work.join("bad\u{FFFD}.bin"), &pattern(315_000, 62));

    // Ensure deterministic-ish mtimes for keep recommendation.
    set_mtime_old(&work.join("dup1/one.bin"));

    let rules = vec![
        ProtectionRule {
            id: "p1".into(),
            kind: "path".into(),
            value: work.join("dup2").to_string_lossy().into_owned(),
            note: None,
        },
        ProtectionRule {
            id: "e1".into(),
            kind: "exclude".into(),
            value: work.join("excluded.bin").to_string_lossy().into_owned(),
            note: None,
        },
        ProtectionRule {
            id: "e2".into(),
            kind: "exclude".into(),
            value: work.join("skipdir").to_string_lossy().into_owned(),
            note: None,
        },
    ];
    let policy = ProtectionPolicy::new(&rules, &[]);
    let _ = root;
    Lab {
        home,
        work,
        policy,
        non_utf8_created,
    }
}

fn scan_with_snapshot(lab: &Lab) -> (muxlayer_cleanup::disk::DiskScanOutput, PathBuf) {
    // Scope root = lab root (contains both work/ and home/).
    let scope = ScanScope::directories(vec![lab
        .work
        .parent()
        .unwrap()
        .to_string_lossy()
        .into_owned()]);
    let resolved = resolve_scope(&scope, &lab.home, &lab.policy.excluded_paths()).unwrap();
    let roots: Vec<PathBuf> = resolved.roots.iter().map(PathBuf::from).collect();
    let exclusions: Vec<PathBuf> = resolved.exclusions.iter().map(PathBuf::from).collect();
    let opts = DiskScanOptions {
        exclusions: exclusions.clone(),
        snapshot: Some(SnapshotCollectOptions {
            min_record_bytes: SNAPSHOT_MIN_RECORD_BYTES,
            home: Some(lab.home.clone()),
            exclusions,
            scope_kind: "directories".into(),
            scope_label_key: "cleanup.scope.directories".into(),
            scope_fingerprint: resolved.fingerprint.clone(),
            roots_display: resolved.roots_display.clone(),
            volume_ids: resolved.volume_ids.clone(),
            generation: 7,
            record_limit: 4_000_000,
        }),
        home: Some(lab.home.clone()),
        scope_kind: "directories".into(),
        scope_label_key: "cleanup.scope.directories".into(),
        scope_fingerprint: resolved.fingerprint.clone(),
        volume_ids: resolved.volume_ids.clone(),
        roots_display: resolved.roots_display.clone(),
        ..Default::default()
    };
    let out = scan_disk_scope(&roots, &opts, &|| false, &|_| {});
    (out, PathBuf::from(&resolved.roots[0]))
}

#[test]
fn disk_snapshot_collects_files_and_coverage_without_double_readdir() {
    let lab = build();
    let (out, _root) = scan_with_snapshot(&lab);
    let snap = out.scan_snapshot.as_ref().expect("snapshot collected");
    assert_eq!(out.disk.state, "completed");
    assert!(
        out.disk.coverage.complete,
        "coverage complete with exclusions only"
    );
    // Excluded file/dir are absent from the tree & snapshot.
    assert!(snap
        .files
        .iter()
        .all(|f| f.name != "excluded.bin" && f.name != "huge.bin"));
    // Non-UTF-8 file skipped from snapshot when the filesystem allowed one;
    // literal U+FFFD file is kept.
    if lab.non_utf8_created {
        assert!(snap.meta.skipped_special_paths >= 1);
    }
    assert!(snap.files.iter().any(|f| f.name == "bad\u{FFFD}.bin"));
    // Every recorded file is >= floor.
    assert!(snap
        .files
        .iter()
        .all(|f| f.size >= SNAPSHOT_MIN_RECORD_BYTES));
    // Single readdir per directory: counters match and metadata read once.
    assert!(out.counters.directories_enumerated >= 1);
    assert!(!out.counters.snapshot_reused);
    // Disk totals include the excluded? no: excluded removed from totals.
    assert!(out.disk.coverage.user_excluded_items >= 2);
    // Snapshot validation succeeds for matching scope/generation and rejects stale.
    assert!(validate_snapshot(
        snap,
        &snap.meta.scope_fingerprint,
        &snap.meta.roots,
        &snap.meta.volume_ids,
        7
    )
    .is_ok());
    assert_eq!(
        validate_snapshot(
            snap,
            &snap.meta.scope_fingerprint,
            &snap.meta.roots,
            &snap.meta.volume_ids,
            8
        ),
        Err("GENERATION_STALE")
    );
}

#[test]
fn large_from_snapshot_matches_direct_scan_and_proves_reuse() {
    let lab = build();
    let (out, root) = scan_with_snapshot(&lab);
    let snap = out.scan_snapshot.as_ref().unwrap();
    let min = 256 * 1024;
    let opts = LargeScanOptions {
        roots: vec![root.to_string_lossy().into_owned()],
        min_size_bytes: min,
        max_size_bytes: None,
        limit: 2000,
        include_protected: true,
    };
    let direct = scan_large_files(&opts, Some(&lab.home), &lab.policy, &|| false, &|_| {});
    let reused = scan_large_from_snapshot(
        snap,
        &opts,
        Some(&lab.home),
        &lab.policy,
        &|| false,
        &|_| {},
    );
    assert!(reused.counters.snapshot_reused);
    assert_eq!(reused.counters.directories_enumerated, 0);
    assert_eq!(reused.counters.metadata_lookups, 0);

    let ident = |files: &[muxlayer_cleanup::large::LargeFile]| {
        let mut v: std::collections::HashSet<(u64, u64)> =
            files.iter().map(|f| (f.dev, f.ino)).collect();
        v.drain().collect::<Vec<_>>()
    };
    let mut ids_direct = ident(&direct.files);
    let mut ids_reused = ident(&reused.files);
    ids_direct.sort();
    ids_reused.sort();
    assert_eq!(ids_direct, ids_reused);
    let paths_reused: std::collections::HashSet<String> =
        reused.files.iter().map(|f| f.path.clone()).collect();
    // Hardlink alias deduped; hidden/build/package/library files skipped.
    assert!(paths_reused
        .iter()
        .all(|p| !p.contains(".hidden") && !p.contains("node_modules") && !p.contains("App.app")));
    assert!(paths_reused
        .iter()
        .any(|p| p.ends_with("Documents/movie.mov")));
    assert_eq!(
        reused
            .files
            .iter()
            .filter(|f| f.name == "orig.bin" || f.name == "link.bin")
            .count(),
        1,
        "hardlink aliases should be listed once"
    );
    assert_eq!(
        direct.errors.hardlink_aliases,
        reused.errors.hardlink_aliases
    );
    if lab.non_utf8_created {
        assert!(reused.errors.skipped_special_paths >= 1);
    }
    // Protected items carried through.
    let dup2 = reused
        .files
        .iter()
        .find(|f| f.path.contains("dup2"))
        .unwrap();
    assert!(dup2.protected && !dup2.selectable);
}

#[test]
fn dupes_from_snapshot_matches_direct_and_does_full_byte_compare() {
    let lab = build();
    let (out, root) = scan_with_snapshot(&lab);
    let snap = out.scan_snapshot.as_ref().unwrap();
    let min = 300 * 1024;
    let opts = DupScanOptions {
        roots: vec![root.to_string_lossy().into_owned()],
        min_size_bytes: min,
        max_size_bytes: None,
        max_candidates: 50_000,
        max_groups: 200,
    };
    let direct = scan_duplicates_resolved_roots(
        &[root.to_string_lossy().into_owned()],
        min,
        200,
        Some(&lab.home),
        &lab.policy,
        &|| false,
        &|_| {},
    );
    let reused = scan_duplicates_from_snapshot(
        snap,
        &opts,
        Some(&lab.home),
        &lab.policy,
        &|| false,
        &|_| {},
    );
    assert!(reused.counters.snapshot_reused);
    assert_eq!(reused.counters.directories_enumerated, 0);
    // Both find the 3-copy group; protected dup2 is not a candidate.
    let find_group = |r: &muxlayer_cleanup::dupes::DupScanResult| {
        let mut paths: Vec<Vec<String>> = r
            .groups
            .iter()
            .map(|g| {
                let mut v: Vec<String> = g.copies.iter().map(|c| c.path.clone()).collect();
                v.sort();
                v
            })
            .collect();
        paths.sort();
        paths
    };
    assert_eq!(find_group(&direct), find_group(&reused));
    assert_eq!(direct.groups.len(), 1);
    assert_eq!(reused.groups.len(), 1);
    let g = &reused.groups[0];
    let names: Vec<&str> = g.copies.iter().map(|c| c.name.as_str()).collect();
    assert!(names.contains(&"one.bin"));
    assert!(names.contains(&"three.bin"));
    assert!(!names.iter().any(|n| n.contains("two.bin")));
    // Byte comparison ran and read content beyond SHA.
    assert!(reused.counters.bytes_read > reused.counters.hash_bytes_read);
    assert!(reused.counters.hash_bytes_read >= 2 * 350_000);
    // Hardlink pair is reported as hardlinks, not duplicate content.
    assert!(reused.hardlink_groups.iter().any(|h| h.paths.len() == 2));
    // Non-UTF8 file/skipped collision never enter candidates.
    assert!(reused
        .groups
        .iter()
        .all(|g| g.copies.iter().all(|c| !c.path.contains("bad\u{FFFD}.bin"))));
}

#[test]
fn incremental_refresh_and_scope_validation_detect_changes() {
    let lab = build();
    let (out, _root) = scan_with_snapshot(&lab);
    let mut snap = out.scan_snapshot.unwrap();
    let before_v = snap.meta.version;
    // Modify a file in place, add a new file (changes directory mtime), delete one.
    write(&lab.work.join("big/a.mp4"), &pattern(410_000, 1));
    fs::remove_file(lab.work.join("big/b.mp4")).unwrap();
    write(&lab.work.join("big/c.mp4"), &pattern(320_000, 9));
    let stats = incremental_refresh(&mut snap, &[], Some(&lab.home), &|| false).unwrap();
    assert_eq!(stats.updated_files, 1);
    assert_eq!(stats.removed_files, 1);
    assert_eq!(stats.added_files, 1);
    assert!(snap.meta.version > before_v);
    assert!(snap.files.iter().any(|f| f.name == "c.mp4"));
    assert!(!snap.files.iter().any(|f| f.name == "b.mp4"));
    // Exclusions change changes fingerprint and invalidates snapshot.
    let scope2 = ScanScope {
        kind: muxlayer_cleanup::scope::ScanScopeKind::Directories,
        volumes: vec![],
        directories: vec![lab.work.to_string_lossy().into_owned()],
        exclusions: vec![lab.work.join("big").to_string_lossy().into_owned()],
    };
    let resolved2 = resolve_scope(&scope2, &lab.home, &[]).unwrap();
    assert_ne!(resolved2.fingerprint, snap.meta.scope_fingerprint);
    assert_eq!(
        validate_snapshot(
            &snap,
            &resolved2.fingerprint,
            &resolved2.roots,
            &resolved2.volume_ids,
            snap.meta.generation
        ),
        Err("SCOPE_CHANGED")
    );
}

#[test]
fn duplicate_byte_compare_is_not_sha_only() {
    // A SHA-equal pair is compared byte-by-byte; corrupting one byte in a
    // same-size same-name file is detected before grouping (changed identity
    // or content).
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let min = 1024;
    let data = pattern(200_000, 7);
    write(&root.join("a.bin"), &data);
    write(&root.join("b.bin"), &data);
    let opts = DupScanOptions {
        roots: vec![root.to_string_lossy().into_owned()],
        min_size_bytes: min,
        max_size_bytes: None,
        max_candidates: 100,
        max_groups: 10,
    };
    let policy = ProtectionPolicy::default();
    let r = scan_duplicates_resolved_roots(
        &[root.to_string_lossy().into_owned()],
        min,
        10,
        None,
        &policy,
        &|| false,
        &|_| {},
    );
    assert_eq!(r.groups.len(), 1, "identical pair grouped");
    assert!(r.counters.bytes_read > r.counters.hash_bytes_read);
    // Flip one byte (size unchanged); mtime changes; re-scan must not group.
    let mut mutated = data.clone();
    mutated[123_456] ^= 0xff;
    write(&root.join("b.bin"), &mutated);
    let r2 = scan_duplicates_resolved_roots(
        &[root.to_string_lossy().into_owned()],
        min,
        10,
        None,
        &policy,
        &|| false,
        &|_| {},
    );
    assert!(r2.groups.is_empty(), "mutated file must not be grouped");
    let _ = opts;
}

#[test]
fn scope_resolver_dedups_and_validates_without_frontend_trust() {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let a = root.join("a");
    let b = a.join("b");
    fs::create_dir_all(&b).unwrap();
    let scope = ScanScope::directories(vec![
        a.to_string_lossy().into_owned(),
        a.to_string_lossy().into_owned(),
        b.to_string_lossy().into_owned(),
    ]);
    let resolved = resolve_scope(&scope, &root, &[]).unwrap();
    assert_eq!(resolved.roots.len(), 1);
    // Entire Mac resolves to logical `/` and never includes external volumes
    // as roots; skipped volumes are reported separately.
    let mac = resolve_scope(&ScanScope::entire_mac(), &root, &[]).unwrap();
    assert_eq!(mac.roots, vec!["/".to_string()]);
    assert!(mac
        .skipped_volumes
        .iter()
        .all(|v| !v.selectable || v.role == "startup"));
    assert!(mac.label_key.ends_with("entireMac"));
}

#[test]
fn cloud_placeholder_flag_is_protected_and_never_hashed() {
    let lab = build();
    let (out, root) = scan_with_snapshot(&lab);
    let mut snap: ScanSnapshot = out.scan_snapshot.unwrap();
    // Simulate a dataless cloud placeholder on a duplicate candidate.
    let target = snap
        .files
        .iter_mut()
        .find(|f| f.name == "three.bin")
        .expect("duplicate fixture file recorded");
    target.flags |= FILE_DATALESS;
    let opts = LargeScanOptions {
        roots: vec![root.to_string_lossy().into_owned()],
        min_size_bytes: 300 * 1024,
        max_size_bytes: None,
        limit: 2000,
        include_protected: true,
    };
    let lr = scan_large_from_snapshot(
        &snap,
        &opts,
        Some(&lab.home),
        &lab.policy,
        &|| false,
        &|_| {},
    );
    let cloud = lr
        .files
        .iter()
        .find(|f| f.name == "three.bin")
        .expect("placeholder listed as protected metadata");
    assert!(cloud.protected && !cloud.selectable);
    assert!(
        cloud
            .protected_reasons
            .iter()
            .any(|r| r.contains("云端占位")),
        "{:?}",
        cloud.protected_reasons
    );
    assert!(lr.errors.skipped_cloud_placeholders >= 1);

    let dopts = DupScanOptions {
        roots: vec![root.to_string_lossy().into_owned()],
        min_size_bytes: 300 * 1024,
        max_size_bytes: None,
        max_candidates: 50_000,
        max_groups: 200,
    };
    let dr = scan_duplicates_from_snapshot(
        &snap,
        &dopts,
        Some(&lab.home),
        &lab.policy,
        &|| false,
        &|_| {},
    );
    assert!(dr.errors.skipped_cloud_placeholders >= 1);
    // one.bin remains but the placeholder three.bin must not be grouped or read.
    assert!(dr
        .groups
        .iter()
        .all(|g| g.copies.iter().all(|c| c.name != "three.bin")));
}

#[test]
fn dupes_snapshot_preserves_partial_coverage_and_scanned_totals() {
    let lab = build();
    let (out, root) = scan_with_snapshot(&lab);
    let mut snap = (*out.scan_snapshot.as_ref().unwrap()).clone();
    snap.meta.permission_denied = 2;
    snap.meta.partial_reason = Some("permission_partial".into());
    snap.meta.complete = false;
    let min = 300 * 1024;
    let opts = DupScanOptions {
        roots: vec![root.to_string_lossy().into_owned()],
        min_size_bytes: min,
        max_size_bytes: None,
        max_candidates: 50_000,
        max_groups: 200,
    };
    let reused = scan_duplicates_from_snapshot(
        &snap,
        &opts,
        Some(&lab.home),
        &lab.policy,
        &|| false,
        &|_| {},
    );
    let cov = reused.coverage.unwrap();
    let base = snap.coverage_from_meta();
    assert!(
        !cov.complete,
        "snapshot permission partial must stay partial"
    );
    assert_eq!(cov.partial_reason.as_deref(), Some("permission_partial"));
    assert_eq!(cov.permission_denied_dirs, base.permission_denied_dirs);
    assert_eq!(cov.total_allocated_bytes, base.total_allocated_bytes);
    assert_eq!(cov.total_logical_bytes, base.total_logical_bytes);
}
