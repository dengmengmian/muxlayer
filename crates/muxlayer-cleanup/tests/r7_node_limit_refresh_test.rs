//! R7 closure tests: navigation-node cap decoupled from scan completeness,
//! snapshot record-cap honesty, and incremental refresh plan/commit semantics
//! (cancel safety, no pre-commit mutation, exact recorded totals + explicit
//! baseline-aggregate basis).

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::Path;

use muxlayer_cleanup::disk::{disk_children, scan_disk_scope, DiskScanOptions};
use muxlayer_cleanup::snapshot::{
    apply_incremental_refresh, incremental_refresh, plan_incremental_refresh, validate_snapshot,
    ScanSnapshot, SnapshotCollectOptions,
};

fn write(path: &Path, len: usize) {
    if let Some(p) = path.parent() {
        fs::create_dir_all(p).unwrap();
    }
    fs::write(path, vec![b'x'; len]).unwrap();
}

fn total_allocated(root: &Path) -> u64 {
    fn walk(p: &Path, out: &mut u64) {
        let meta = fs::symlink_metadata(p).unwrap();
        if meta.is_file() {
            *out += meta.blocks() * 512;
        } else if meta.is_dir() {
            for e in fs::read_dir(p).unwrap().flatten() {
                walk(&e.path(), out);
            }
        }
    }
    let mut out = 0;
    walk(root, &mut out);
    out
}

fn scan_with(
    root: &Path,
    tree_limit: Option<usize>,
    record_limit: usize,
) -> muxlayer_cleanup::disk::DiskScanOutput {
    let canon = fs::canonicalize(root).unwrap();
    let opts = DiskScanOptions {
        exclusions: Vec::new(),
        tree_node_limit: tree_limit,
        snapshot: Some(SnapshotCollectOptions {
            min_record_bytes: 1,
            home: Some(canon.clone()),
            exclusions: Vec::new(),
            scope_kind: "directories".into(),
            scope_label_key: "cleanup.scope.directories".into(),
            scope_fingerprint: "fp-node-test".into(),
            roots_display: vec![canon.to_string_lossy().into_owned()],
            volume_ids: Vec::new(),
            generation: 3,
            record_limit,
        }),
        home: Some(canon),
        scope_kind: "directories".into(),
        scope_label_key: "cleanup.scope.directories".into(),
        scope_fingerprint: "fp-node-test".into(),
        roots_display: vec![root.to_string_lossy().into_owned()],
        volume_ids: Vec::new(),
        volumes_discovered: 1,
        skipped_volumes: Vec::new(),
        root_label: None,
    };
    scan_disk_scope(&[root.to_path_buf()], &opts, &|| false, &|_| {})
}

#[test]
fn navigation_node_cap_never_truncates_traversal_totals_or_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    write(&root.join("a.bin"), 1000);
    write(&root.join("sub1/f1.bin"), 2000);
    write(&root.join("sub1/f2.bin"), 3000);
    write(&root.join("sub2/nested/f3.bin"), 4000);
    write(&root.join("sub3/f4.bin"), 5000);
    write(&root.join("sub4/f5.bin"), 6000);
    write(&root.join("pkg.app/Contents/f.bin"), 7000);
    let canonical = fs::canonicalize(&root).unwrap();
    let expected_alloc = total_allocated(&canonical);
    let expected_logical: u64 = 1000 + 2000 + 3000 + 4000 + 5000 + 6000 + 7000;

    // Cap navigation materialisation at 4 nodes: 7 directories/packages exist.
    let out = scan_with(&root, Some(4), 4_000_000);
    let disk = &out.disk;
    assert_eq!(disk.state, "completed");
    assert!(
        disk.coverage.complete,
        "filesystem scan completeness preserved"
    );
    assert_eq!(disk.coverage.partial_reason, None);
    assert!(disk.coverage.tree_truncated, "tree cap disclosed");
    assert_eq!(disk.coverage.tree_nodes_materialized, 4);
    assert_eq!(disk.coverage.tree_nodes_omitted, 3);
    assert!(!disk.coverage.snapshot_truncated);
    assert_eq!(disk.nodes.len(), 4, "navigation nodes stay bounded");
    assert_eq!(disk.total_files, 7, "files enumerated past the tree cap");
    assert_eq!(disk.total_dirs, 7, "directories counted past the tree cap");
    assert_eq!(disk.total_allocated_bytes, expected_alloc);
    assert_eq!(disk.total_logical_bytes, expected_logical);
    assert_eq!(
        disk.coverage.total_allocated_bytes, expected_alloc,
        "coverage totals equal the full traversal"
    );

    // The shared snapshot is complete and reusable: every file is recorded.
    let snap = out.scan_snapshot.as_ref().expect("snapshot collected");
    assert!(snap.meta.complete, "snapshot complete despite tree cap");
    assert_eq!(snap.meta.partial_reason, None);
    assert!(!snap.meta.snapshot_record_truncated);
    // Package internals are counted in totals but deliberately not recorded
    // as individual snapshot file records (module-skipped packages).
    assert_eq!(snap.meta.recorded_files, 6);
    assert_eq!(snap.files.len(), 6);
    assert_eq!(snap.meta.files_total, 7);
    let roots = vec![canonical.to_string_lossy().into_owned()];
    assert_eq!(
        validate_snapshot(snap, "fp-node-test", &roots, &[], 3),
        Ok(()),
        "complete snapshot stays reusable for large/dupes"
    );

    // UI can still browse what was materialised and node totals include the
    // omitted descendants (root still shows the whole tree total).
    let view = disk_children(disk, disk.root_id, 0, 50, "size").unwrap();
    assert!(view.children.len() <= 4);
    assert_eq!(view.node.allocated_bytes, expected_alloc);
    assert_eq!(view.node.file_count, 7);
    assert_eq!(view.node.dir_count, 7);

    // Negative control: without the cap nothing is omitted and totals match.
    let full = scan_with(&root, None, 4_000_000);
    assert!(!full.disk.coverage.tree_truncated);
    assert_eq!(full.disk.coverage.tree_nodes_omitted, 0);
    assert_eq!(full.disk.coverage.tree_nodes_materialized, 7);
    assert_eq!(full.disk.nodes.len(), 7);
    assert_eq!(full.disk.total_files, 7);
    assert_eq!(full.disk.total_allocated_bytes, expected_alloc);
}

#[test]
fn snapshot_record_cap_is_honest_partial_and_not_reusable_while_scan_stays_complete() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    for i in 0..5 {
        write(&root.join(format!("f{i}.bin")), 1024);
    }
    let out = scan_with(&root, None, 2);
    let disk = &out.disk;
    // Filesystem traversal itself completed over all 5 files.
    assert_eq!(disk.state, "completed");
    assert!(disk.coverage.complete, "scan counting is complete");
    assert_eq!(disk.total_files, 5);
    assert!(disk.coverage.snapshot_truncated);
    assert!(disk.errors.truncated);
    let snap = out.scan_snapshot.as_ref().unwrap();
    assert!(!snap.meta.complete);
    assert_eq!(
        snap.meta.partial_reason.as_deref(),
        Some("snapshot_record_limit_truncated")
    );
    assert!(snap.meta.snapshot_record_truncated);
    assert_eq!(snap.files.len(), 2);
    assert_eq!(snap.meta.recorded_files, 2);
    let cov = snap.coverage_from_meta();
    assert!(!cov.complete);
    assert!(cov.snapshot_truncated);
    let canon = fs::canonicalize(&root).unwrap();
    let roots = vec![canon.to_string_lossy().into_owned()];
    assert_eq!(
        validate_snapshot(snap, "fp-node-test", &roots, &[], 3),
        Err("SNAPSHOT_PARTIAL"),
        "incomplete snapshot must never be reused as complete"
    );
}

fn build_snapshot(root: &Path) -> ScanSnapshot {
    let canon = fs::canonicalize(root).unwrap();
    let opts = DiskScanOptions {
        exclusions: Vec::new(),
        snapshot: Some(SnapshotCollectOptions {
            min_record_bytes: 256,
            home: Some(canon.clone()),
            exclusions: Vec::new(),
            scope_kind: "directories".into(),
            scope_label_key: "cleanup.scope.directories".into(),
            scope_fingerprint: "fp-refresh".into(),
            roots_display: vec![canon.to_string_lossy().into_owned()],
            volume_ids: Vec::new(),
            generation: 1,
            record_limit: 4_000_000,
        }),
        home: Some(canon),
        scope_kind: "directories".into(),
        scope_label_key: "cleanup.scope.directories".into(),
        scope_fingerprint: "fp-refresh".into(),
        roots_display: vec![root.to_string_lossy().into_owned()],
        volume_ids: Vec::new(),
        volumes_discovered: 1,
        skipped_volumes: Vec::new(),
        root_label: None,
        tree_node_limit: None,
    };
    let out = scan_disk_scope(&[root.to_path_buf()], &opts, &|| false, &|_| {});
    let snap = out.scan_snapshot.expect("snapshot");
    // Sanity: this test needs at least one sub-threshold file to prove
    // baseline totals are not recomputed from records.
    assert!(snap.meta.files_total > snap.meta.recorded_files);
    snap
}

fn snapshot_signature(snap: &ScanSnapshot) -> (u64, u64, usize, usize, u64, u64) {
    (
        snap.meta.version,
        snap.meta.recorded_files,
        snap.files.len(),
        snap.dirs.len(),
        snap.meta.total_allocated_bytes,
        snap.meta.total_logical_bytes,
    )
}

#[test]
fn incremental_refresh_cancel_and_plan_never_mutate_snapshot() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    write(&root.join("d1/f1.bin"), 300);
    write(&root.join("d1/f2.bin"), 300);
    write(&root.join("d2/g1.bin"), 300);
    write(&root.join("d2/small.txt"), 10);
    let mut snap = build_snapshot(&root);
    let before = snapshot_signature(&snap);
    // Mutate the filesystem so a refresh has real work to do.
    write(&root.join("d1/f1.bin"), 400);
    fs::remove_file(root.join("d1/f2.bin")).unwrap();
    write(&root.join("d1/f3.bin"), 500);
    fs::remove_dir_all(root.join("d2")).unwrap();
    fs::create_dir_all(root.join("d3")).unwrap();
    write(&root.join("d3/h1.bin"), 600);

    // Immediate cancel.
    assert_eq!(
        plan_incremental_refresh(&snap, &[], Some(&root), &|| true).err(),
        Some("cancelled")
    );
    assert_eq!(snapshot_signature(&snap), before);
    // Cancel after some entries were already inspected still leaves nothing
    // committed / no mutation.
    let calls = std::cell::Cell::new(0u32);
    let err = plan_incremental_refresh(&snap, &[], Some(&root), &|| {
        let c = calls.get();
        calls.set(c + 1);
        c >= 3
    })
    .err();
    assert_eq!(err, Some("cancelled"));
    assert_eq!(snapshot_signature(&snap), before);

    // A successful plan is also purely read-only until apply.
    let plan = plan_incremental_refresh(&snap, &[], Some(&root), &|| false).unwrap();
    assert_eq!(snapshot_signature(&snap), before);
    let stats = apply_incremental_refresh(&mut snap, plan);
    assert_eq!(
        stats.added_files, 2,
        "f3 + h1 recorded (small files ignored)"
    );
    assert_eq!(stats.removed_files, 2, "f2 + g1 removed");
    assert_eq!(stats.updated_files, 1, "f1 size changed");
    assert_eq!(stats.added_dirs, 1, "d3 added");
    assert_eq!(stats.removed_dirs, 1, "d2 removed");
    assert_eq!(stats.version, 2);
    assert_eq!(stats.dirs_enumerated, 3, "root + changed d1 + new dir d3");

    // Exact recorded aggregates updated.
    assert_eq!(snap.meta.version, 2);
    assert_eq!(snap.meta.incremental_refresh_count, 1);
    assert_eq!(snap.meta.recorded_files, 3);
    assert_eq!(snap.meta.recorded_logical_bytes, 400 + 500 + 600);
    let expected_alloc: u64 = snap.files.iter().map(|f| f.allocated).sum();
    assert_eq!(snap.meta.recorded_allocated_bytes, expected_alloc);
    let mut names: Vec<&str> = snap.files.iter().map(|f| f.name.as_str()).collect();
    names.sort();
    assert_eq!(names, vec!["f1.bin", "f3.bin", "h1.bin"]);
    let f1 = snap.files.iter().find(|f| f.name == "f1.bin").unwrap();
    assert_eq!(f1.size, 400);
    assert!(snap
        .dirs
        .iter()
        .any(|d| !d.removed && d.path.ends_with("/d3")));
    assert!(snap
        .dirs
        .iter()
        .any(|d| d.removed && d.path.ends_with("/d2")));

    // Baseline totals stay on the baseline scan basis and the basis is marked.
    assert_eq!(snap.meta.totals_basis, "baseline_after_incremental_refresh");
    assert_eq!(before.4, snap.meta.total_allocated_bytes);
    assert_eq!(before.5, snap.meta.total_logical_bytes);
    assert_eq!(snap.meta.files_total, 4, "baseline file count unchanged");
    let cov = snap.coverage_from_meta();
    assert_eq!(cov.totals_basis, "baseline_after_incremental_refresh");
    assert_eq!(cov.recorded_files, 3);
    assert_eq!(cov.recorded_logical_bytes, 1500);
    assert_eq!(cov.recorded_allocated_bytes, expected_alloc);
    assert_eq!(cov.files_checked, snap.meta.files_total);

    // New generation validates and the refreshed snapshot is reusable.
    snap.meta.generation = 2;
    let canon = fs::canonicalize(&root).unwrap();
    let roots = vec![canon.to_string_lossy().into_owned()];
    assert_eq!(
        validate_snapshot(&snap, "fp-refresh", &roots, &[], 2),
        Ok(())
    );
    assert!(snap.find_dir(&canon.join("d3").to_string_lossy()).is_some());
    assert!(snap.find_dir(&canon.join("d2").to_string_lossy()).is_none());
}

#[test]
fn incremental_refresh_wrapper_still_updates_and_second_refresh_is_noop() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    write(&root.join("a/f.bin"), 300);
    write(&root.join("a/small.txt"), 10);
    let mut snap = build_snapshot(&root);
    write(&root.join("a/f.bin"), 350);
    let s1 = incremental_refresh(&mut snap, &[], Some(&root), &|| false).unwrap();
    assert_eq!(s1.updated_files, 1);
    let version = snap.meta.version;
    let s2 = incremental_refresh(&mut snap, &[], Some(&root), &|| false).unwrap();
    assert_eq!(s2.added_files + s2.removed_files + s2.updated_files, 0);
    assert_eq!(snap.meta.version, version + 1);
    assert_eq!(snap.meta.recorded_files, 1);
}

#[test]
fn multi_root_cancel_in_last_root_never_reports_completed() {
    use std::cell::Cell;
    use std::rc::Rc;

    let tmp = tempfile::tempdir().unwrap();
    let r1 = tmp.path().join("r1");
    let r2 = tmp.path().join("r2");
    fs::create_dir_all(&r1).unwrap();
    write(&r2.join("f.bin"), 1024);
    let r1 = fs::canonicalize(&r1).unwrap();
    let r2 = fs::canonicalize(&r2).unwrap();
    let roots_display = vec![
        r1.to_string_lossy().into_owned(),
        r2.to_string_lossy().into_owned(),
    ];
    let opts = DiskScanOptions {
        exclusions: Vec::new(),
        tree_node_limit: None,
        snapshot: Some(SnapshotCollectOptions {
            min_record_bytes: 256,
            home: Some(r1.clone()),
            exclusions: Vec::new(),
            scope_kind: "directories".into(),
            scope_label_key: "cleanup.scope.directories".into(),
            scope_fingerprint: "fp-multi-cancel".into(),
            roots_display: roots_display.clone(),
            volume_ids: Vec::new(),
            generation: 1,
            record_limit: 4_000_000,
        }),
        home: Some(r1.clone()),
        scope_kind: "directories".into(),
        scope_label_key: "cleanup.scope.directories".into(),
        scope_fingerprint: "fp-multi-cancel".into(),
        roots_display,
        volume_ids: Vec::new(),
        volumes_discovered: 1,
        skipped_volumes: Vec::new(),
        root_label: None,
    };
    let calls = Rc::new(Cell::new(0u32));
    let calls_cb = calls.clone();
    // Call 1: multi-root loop before r1; call 2: before r2; call 3: inside r2.
    let cancel = move || {
        let c = calls_cb.get() + 1;
        calls_cb.set(c);
        c >= 3
    };
    let out = scan_disk_scope(&[r1, r2], &opts, &cancel, &|_| {});
    assert!(calls.get() >= 3, "cancel must be requested inside r2");
    assert_eq!(out.disk.state, "cancelled");
    assert!(!out.disk.coverage.complete);
    assert_eq!(
        out.disk.coverage.partial_reason.as_deref(),
        Some("scan_cancelled")
    );
    if let Some(snap) = out.scan_snapshot.as_ref() {
        assert_eq!(snap.meta.state, "cancelled");
        assert!(!snap.meta.complete);
    }
}

#[test]
fn refresh_aborts_honestly_on_permission_and_missing_root() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    write(&root.join("sub/a.bin"), 300);
    write(&root.join("sub/small.txt"), 10);
    let snap = build_snapshot(&root);

    // Permission-denied directory must abort instead of dropping its records.
    let sub = root.join("sub");
    let orig_mode = fs::metadata(&sub).unwrap().permissions().mode();
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o0)).unwrap();
    let err = plan_incremental_refresh(&snap, &[], Some(&root), &|| false).err();
    fs::set_permissions(&sub, fs::Permissions::from_mode(orig_mode)).unwrap();
    assert_eq!(err, Some("permission_partial"));

    // A vanished/unmounted root must abort, never clear the snapshot.
    fs::remove_dir_all(&root).unwrap();
    let err = plan_incremental_refresh(&snap, &[], Some(tmp.path()), &|| false).err();
    assert_eq!(err, Some("ROOT_UNAVAILABLE"));
}

#[test]
fn refresh_rejects_truncated_snapshot_and_does_not_record_new_packages() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    write(&root.join("sub/a.bin"), 300);
    write(&root.join("sub/small.txt"), 10);
    let snap = build_snapshot(&root);

    // Package directory introduced after the scan stays an aggregate leaf in
    // snapshot records, matching a full rescan.
    write(&root.join("editor.band/inside.bin"), 500);
    let plan = plan_incremental_refresh(&snap, &[], Some(&root), &|| false).unwrap();
    let mut refreshed = snap.clone();
    let stats = apply_incremental_refresh(&mut refreshed, plan);
    assert_eq!(stats.added_dirs, 0);
    assert_eq!(stats.added_files, 0);
    assert!(!refreshed.files.iter().any(|f| f.name == "inside.bin"));

    // A record-truncated snapshot is not refreshable.
    let truncated = scan_with(&root, None, 1).scan_snapshot.expect("snapshot");
    assert!(truncated.meta.snapshot_record_truncated);
    let err = plan_incremental_refresh(&truncated, &[], Some(&root), &|| false).err();
    assert_eq!(err, Some("SNAPSHOT_PARTIAL"));
}
