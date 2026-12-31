use std::fs;

use muxlayer_cleanup::access;
use muxlayer_cleanup::dupes::{scan_duplicates_from_snapshot, DupScanOptions};
use muxlayer_cleanup::large::{scan_large_from_snapshot, LargeScanOptions};
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_index::db::IndexDb;
use muxlayer_index::derive::{derive_views, DeriveOptions, DeriveScope};
use muxlayer_index::sync::build_full_index;
use muxlayer_index::writer::ScopeSpec;
use tempfile::TempDir;

fn fixture() -> (TempDir, std::path::PathBuf) {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap().join("root");
    fs::create_dir_all(root.join("a")).unwrap();
    fs::create_dir_all(root.join("b")).unwrap();
    fs::create_dir_all(root.join("c")).unwrap();
    let content = vec![7u8; 1024];
    fs::write(root.join("a/dup1.txt"), &content).unwrap();
    fs::write(root.join("b/dup2.txt"), &content).unwrap();
    fs::write(root.join("a/note.md"), b"hello").unwrap();
    fs::write(root.join("c/large.bin"), vec![3u8; 8192]).unwrap();
    fs::hard_link(root.join("a/dup1.txt"), root.join("c/dup1-link.txt")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("a/dup1.txt"), root.join("a/link")).unwrap();
    (tmp, root)
}

fn derive_for(root: &std::path::Path, db: &IndexDb, spec: &ScopeSpec, min_bytes: u64) -> muxlayer_index::derive::DerivedViews {
    let root_s = root.to_string_lossy().into_owned();
    let opts = DeriveOptions {
        scope_fingerprint: format!("test-scope:{root_s}"),
        scope_kind: "directories".to_string(),
        scope_label_key: "cleanup.scope.directories".to_string(),
        roots: vec![root_s.clone()],
        roots_display: vec![root_s.clone()],
        volume_ids: Vec::new(),
        exclusions: Vec::new(),
        home: Some(root.to_path_buf()),
        generation: 7,
        snapshot_min_bytes: min_bytes,
        record_limit: 10_000,
        snapshot_id: "test-snap".to_string(),
        now_ms: 1_700_000_000_000,
        coverage_partial: false,
        permission_denied: 0,
        partial_reason: None,
    };
    let scopes = vec![DeriveScope {
        scope_fingerprint: spec.scope_fingerprint.clone(),
        root: root_s,
    }];
    derive_views(&db.conn, &scopes, &opts, None).unwrap()
}

#[test]
fn derived_disk_and_snapshot_match_index_without_filesystem_enumeration() {
    let (_tmp, root) = fixture();
    let db_path = root.parent().unwrap().join("derive.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    let report = build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();

    // Reset metrics after the inventory build; derivation must not enumerate
    // any directory on the filesystem.
    access::set_diagnostic(true);
    access::reset();
    let views = derive_for(&root, &db, &spec, 0);
    let snap = access::snapshot();
    assert_eq!(
        snap.consumer_directory_visits.get("disk").copied().unwrap_or(0),
        0,
        "disk derivation must not enumerate directories: {snap:?}"
    );
    assert_eq!(snap.directory_enumeration_sessions, 0);
    assert!(snap.index_rows_read > 0, "index reads must be recorded");

    // Disk tree: root + a/b/c; hardlinked object counted once physically.
    assert_eq!(views.disk.nodes.len(), 4, "root + a + b + c");
    let root_node = &views.disk.nodes[0];
    assert_eq!(root_node.file_count, 4, "dup1(+hardlink), dup2, note, large");
    assert_eq!(root_node.symlink_count, 1);
    assert_eq!(views.disk.total_files, 4);
    assert_eq!(views.disk.total_dirs, 3);
    assert_eq!(views.disk.errors.permission_denied, 0);
    assert!(views.disk.total_allocated_bytes >= 1024 + 1024 + 8192);
    assert_eq!(
        views.disk.nodes.iter().filter(|n| n.parent == Some(0)).count(),
        3
    );
    // Shared snapshot keeps every path record (hardlink alias included).
    assert_eq!(views.snapshot.files.len(), 5);
    assert_eq!(views.snapshot.dirs.len(), 4);
    assert_eq!(views.snapshot.meta.files_total, report.counters.files);
    assert!(views.snapshot.dirs.iter().any(|d| d.path.ends_with("/a")));
    // Derived snapshot must be reusable by the existing large/dupes snapshot
    // validation (same scope, roots, volume set and generation).
    let root_s = root.to_string_lossy().into_owned();
    assert!(muxlayer_cleanup::snapshot::validate_snapshot(
        &views.snapshot,
        &format!("test-scope:{root_s}"),
        &[root_s.clone()],
        &[],
        7,
    )
    .is_ok());
    assert!(views.snapshot.files.iter().any(|f| f.name == "dup1-link.txt" && f.nlink == 2));

    // Large + duplicates consume the derived snapshot without re-walking.
    access::reset();
    let policy = ProtectionPolicy::new(&[], &[]);
    let large = scan_large_from_snapshot(
        &views.snapshot,
        &LargeScanOptions {
            roots: vec![root.to_string_lossy().into_owned()],
            min_size_bytes: 4096,
            max_size_bytes: None,
            limit: 100,
            include_protected: true,
        },
        Some(&root),
        &policy,
        &|| false,
        &|_| {},
    );
    assert_eq!(large.state, "completed");
    assert_eq!(large.files.len(), 1);
    assert!(large.files[0].path.ends_with("c/large.bin"));

    let dupes = scan_duplicates_from_snapshot(
        &views.snapshot,
        &DupScanOptions {
            roots: vec![root.to_string_lossy().into_owned()],
            min_size_bytes: 1,
            max_size_bytes: None,
            max_candidates: 100,
            max_groups: 20,
        },
        Some(&root),
        &policy,
        &|| false,
        &|_| {},
    );
    assert_eq!(dupes.state, "completed");
    assert_eq!(dupes.groups.len(), 1, "one duplicate content group");
    let copies = &dupes.groups[0].copies;
    assert_eq!(copies.len(), 2, "dup1/dup2 objects; hardlink alias is not a copy");
    assert!(copies.iter().any(|c| c.path.ends_with("a/dup1.txt")
        || c.hardlink_paths.iter().any(|p| p.ends_with("a/dup1.txt"))));
    assert!(copies.iter().any(|c| c.path.ends_with("b/dup2.txt")));
    assert!(copies.iter().any(|c| c.path.ends_with("c/dup1-link.txt")
        || c.hardlink_paths.iter().any(|p| p.ends_with("c/dup1-link.txt"))));
    let snap2 = access::snapshot();
    assert_eq!(
        snap2.directory_enumeration_sessions, 0,
        "large/dupes derived from snapshot must not enumerate directories"
    );
}

#[test]
fn derived_snapshot_respects_min_size_and_summary_generation() {
    let (_tmp, root) = fixture();
    let db_path = root.parent().unwrap().join("derive-min.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
    let views = derive_for(&root, &db, &spec, 2048);
    // Only large.bin (8192) is recorded at this floor.
    assert_eq!(views.snapshot.files.len(), 1);
    assert_eq!(views.snapshot.files[0].name, "large.bin");
    assert_eq!(views.snapshot.meta.min_recorded_size_bytes, 2048);
    assert_eq!(views.generations.len(), 1);
    assert!(views.generations[0].1 > 0);
    // Disk totals are independent of the snapshot floor.
    assert_eq!(views.disk.total_files, 4);
}

#[test]
fn package_and_system_metadata_subtrees_follow_disk_and_snapshot_semantics() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap().join("root");
    fs::create_dir_all(root.join("My.app/Contents")).unwrap();
    fs::create_dir_all(root.join(".Spotlight-V100/nested")).unwrap();
    fs::write(root.join("My.app/Contents/app.bin"), vec![1u8; 4096]).unwrap();
    fs::write(root.join(".Spotlight-V100/nested/index.db"), vec![2u8; 2048]).unwrap();
    fs::write(root.join("plain.txt"), b"ok").unwrap();
    let db_path = root.parent().unwrap().join("pkg.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
    let views = derive_for(&root, &db, &spec, 0);
    // Disk: package node is a visible leaf with aggregate counts; its child
    // directory is not materialised. System metadata subtree is skipped.
    let pkg = views
        .disk
        .nodes
        .iter()
        .find(|n| n.name == "My.app")
        .expect("package node");
    assert!(pkg.package);
    assert!(pkg.children.is_empty(), "package children must not be materialised");
    assert_eq!(pkg.file_count, 1);
    assert_eq!(pkg.dir_count, 1);
    assert!(!views.disk.nodes.iter().any(|n| n.name == "Contents"));
    assert!(!views.disk.nodes.iter().any(|n| n.name == ".Spotlight-V100"));
    assert!(!views.disk.nodes.iter().any(|n| n.name == "nested"));
    assert_eq!(views.disk.total_files, 2, "package file + plain.txt; spotlight skipped");
    // Snapshot: package and system metadata subtrees are not recorded.
    assert!(!views.snapshot.dirs.iter().any(|d| d.path.contains("My.app")));
    assert!(!views.snapshot.dirs.iter().any(|d| d.path.contains(".Spotlight")));
    assert!(!views.snapshot.files.iter().any(|f| f.name == "app.bin"));
    assert!(!views.snapshot.files.iter().any(|f| f.name == "index.db"));
    assert!(views.snapshot.files.iter().any(|f| f.name == "plain.txt"));
}
