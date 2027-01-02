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
use std::sync::{Mutex, OnceLock};

fn test_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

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
        protection_revision: 0,
        configuration_revision: 0,
    };
    let scopes = vec![DeriveScope {
        scope_fingerprint: spec.scope_fingerprint.clone(),
        root: root_s,
    }];
    derive_views(&db.conn, &scopes, &opts, None).unwrap()
}

#[test]
fn derived_disk_and_snapshot_match_index_without_filesystem_enumeration() {
    let _guard = test_lock();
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
    let _guard = test_lock();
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
    let _guard = test_lock();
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

fn derive_multi(
    db: &IndexDb,
    scopes: &[(&std::path::Path, &ScopeSpec)],
    generation: u64,
) -> muxlayer_index::derive::DerivedViews {
    let opts = DeriveOptions {
        scope_fingerprint: "multi-test".to_string(),
        scope_kind: "directories".to_string(),
        scope_label_key: "cleanup.scope.directories".to_string(),
        roots: scopes.iter().map(|(r, _)| r.to_string_lossy().into_owned()).collect(),
        roots_display: scopes.iter().map(|(r, _)| r.to_string_lossy().into_owned()).collect(),
        volume_ids: Vec::new(),
        exclusions: Vec::new(),
        home: Some(scopes[0].0.to_path_buf()),
        generation,
        snapshot_min_bytes: 0,
        record_limit: 10_000,
        snapshot_id: "multi-snap".to_string(),
        now_ms: 1_700_000_000_000,
        coverage_partial: false,
        permission_denied: 0,
        partial_reason: None,
        protection_revision: 0,
        configuration_revision: 0,
    };
    let ds: Vec<_> = scopes
        .iter()
        .map(|(r, s)| DeriveScope {
            scope_fingerprint: s.scope_fingerprint.clone(),
            root: r.to_string_lossy().into_owned(),
        })
        .collect();
    derive_views(&db.conn, &ds, &opts, None).unwrap()
}

#[test]
fn high_bit_file_identities_are_preserved_and_not_zeroed() {
    let _guard = test_lock();
    let tmp = TempDir::new().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let root = base.join("root");
    fs::create_dir_all(&root).unwrap();
    let a = root.join("a.bin");
    fs::write(&a, vec![1u8; 512]).unwrap();
    fs::hard_link(&a, root.join("b.bin")).unwrap();
    let db_path = base.join("identity.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
    let data_scope =
        muxlayer_index::query::data_scope_id(&db.conn, &spec.scope_fingerprint).unwrap();
    let ids: Vec<i64> = db
        .conn
        .prepare("SELECT id FROM index_file_objects WHERE scope_id = ?1 ORDER BY id")
        .unwrap()
        .query_map([data_scope], |r| r.get::<_, i64>(0))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert_eq!(ids.len(), 1, "hardlink pair shares one file object");
    let hi: u64 = 0x8000_0000_0000_0001;
    let lo: u64 = 0xFFFF_FFFF_FFFF_FFFE;
    db.conn
        .execute(
            "UPDATE index_file_objects SET meta = meta | 1, identity_hi = ?1, identity_lo = ?2 WHERE id = ?3",
            rusqlite::params![hi as i64, lo as i64, ids[0]],
        )
        .unwrap();
    // Also set a directory identity with the high bit set.
    db.conn
        .execute(
            "UPDATE index_directories SET identity_known = 1, identity_hi = ?1, identity_lo = ?2 WHERE scope_id = ?3",
            rusqlite::params![0xFFFF_FFFF_FFFF_FFFFu64 as i64, 0x8000_0000_0000_0000u64 as i64, data_scope],
        )
        .unwrap();
    let views = derive_multi(&db, &[(&root, &spec)], 9);
    assert_eq!(views.snapshot.files.len(), 2);
    for f in &views.snapshot.files {
        assert_eq!(f.ino, lo, "low 64 bits must round-trip without clamping");
        assert_eq!(f.ino_hi, hi, "high 64 bits must be preserved");
    }
    assert!(views.snapshot.dirs.iter().all(|d| {
        d.ino == 0x8000_0000_0000_0000 && d.ino_hi == 0xFFFF_FFFF_FFFF_FFFF
    }));
    let _ = muxlayer_index::derive::verify_inventory_version(&db.conn, &views.inventory_version)
        .unwrap();
}

#[test]
fn windows_128bit_identities_are_distinct_and_cross_scope_hardlinks_dedupe_physically() {
    let _guard = test_lock();
    let tmp = TempDir::new().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let r1 = base.join("r1");
    let r2 = base.join("r2");
    let r3 = base.join("r3");
    for r in [&r1, &r2, &r3] {
        fs::create_dir_all(r).unwrap();
        fs::write(r.join("a.bin"), vec![9u8; 1024]).unwrap();
    }
    let db_path = base.join("multi.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let s1 = ScopeSpec::for_root(&r1);
    let s2 = ScopeSpec::for_root(&r2);
    let s3 = ScopeSpec::for_root(&r3);
    build_full_index(&mut db, &s1, 2, None, "{}", None).unwrap();
    build_full_index(&mut db, &s2, 2, None, "{}", None).unwrap();
    build_full_index(&mut db, &s3, 2, None, "{}", None).unwrap();
    let scopes: [(&std::path::Path, &ScopeSpec); 3] = [(&r1, &s1), (&r2, &s2), (&r3, &s3)];
    for (idx, (_, s)) in scopes.iter().enumerate() {
        let key = muxlayer_index::query::data_scope_id(&db.conn, &s.scope_fingerprint).unwrap();
        let id: i64 = db
            .conn
            .query_row(
                "SELECT id FROM index_file_objects WHERE scope_id = ?1 LIMIT 1",
                [key],
                |row| row.get(0),
            )
            .unwrap();
        db.conn
            .execute(
                "UPDATE index_file_objects SET meta = meta | 1 | 8, identity_hi = ?1, identity_lo = 100, nlink = 2 WHERE id = ?2",
                rusqlite::params![(idx + 1) as i64, id],
            )
            .unwrap();
        db.conn
            .execute(
                "UPDATE index_scopes SET volume_id = 'winvol:7' WHERE scope_fingerprint = ?1",
                [&s.scope_fingerprint],
            )
            .unwrap();
    }
    let views = derive_multi(&db, &scopes, 11);
    let per_file = views.snapshot.files[0].allocated;
    assert!(per_file > 0);
    assert_eq!(views.disk.nodes[0].file_count, 3, "hi=1/2/3 stay distinct");
    assert_eq!(views.disk.nodes[0].allocated_bytes, 3 * per_file);
    assert_eq!(views.snapshot.files.len(), 3);

    // Same Windows object (volume + hi + lo) across three scopes: all paths
    // remain visible, physical bytes/count are attributed once globally.
    for (_, s) in &scopes {
        let key = muxlayer_index::query::data_scope_id(&db.conn, &s.scope_fingerprint).unwrap();
        db.conn
            .execute(
                "UPDATE index_file_objects SET identity_hi = 5, identity_lo = 200 WHERE scope_id = ?1",
                [key],
            )
            .unwrap();
    }
    let views = derive_multi(&db, &scopes, 12);
    assert_eq!(views.disk.nodes[0].file_count, 1);
    assert_eq!(views.disk.nodes[0].allocated_bytes, per_file);
    assert_eq!(views.snapshot.files.len(), 3);
    assert!(
        muxlayer_index::derive::verify_inventory_version(&db.conn, &views.inventory_version)
            .unwrap()
    );
    // A new published generation invalidates the previously captured version.
    build_full_index(&mut db, &s1, 2, None, "{}", None).unwrap();
    assert!(
        !muxlayer_index::derive::verify_inventory_version(&db.conn, &views.inventory_version)
            .unwrap()
    );
}

#[test]
fn file_categories_are_invariant_across_scan_roots() {
    let _guard = test_lock();
    let tmp = TempDir::new().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap().join("base");
    let cache_dir = base.join("Users/u/Library/Caches/App");
    let log_dir = base.join("Users/u/Library/Logs");
    let project_dir = base.join("Users/u/project");
    let target_dir = project_dir.join("target");
    fs::create_dir_all(&cache_dir).unwrap();
    fs::create_dir_all(&log_dir).unwrap();
    fs::create_dir_all(project_dir.join(".git")).unwrap();
    fs::create_dir_all(&target_dir).unwrap();
    fs::write(cache_dir.join("cache.bin"), vec![1u8; 8192]).unwrap();
    fs::write(log_dir.join("run.log"), vec![2u8; 4096]).unwrap();
    fs::write(target_dir.join("debug.bin"), vec![3u8; 2048]).unwrap();

    let cat_idx = |key: &str| {
        muxlayer_cleanup::disk::CATEGORY_KEYS
            .iter()
            .position(|k| *k == key)
            .unwrap()
    };
    let caches = cat_idx("caches");
    let logs = cat_idx("logs");
    let dev = cat_idx("dev_projects");
    let other = cat_idx("other");

    // Category rules backed by the absolute path (caches/logs) must be
    // identical no matter which root indexed the same file.
    for root in [
        base.clone(),
        base.join("Users/u/Library"),
        base.join("Users/u/Library/Caches"),
        cache_dir.clone(),
        base.join("Users/u/Library/Logs"),
        log_dir.clone(),
    ] {
        let db_path = tmp.path().join(format!(
            "derive-{}.sqlite",
            root.to_string_lossy().replace('/', "_")
        ));
        let mut db = IndexDb::open(&db_path).unwrap();
        let spec = ScopeSpec::for_root(&root);
        build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
        let views = derive_for(&root, &db, &spec, 0);
        for (parent, want) in [(&cache_dir, caches), (&log_dir, logs)] {
            if !parent.starts_with(&root) {
                continue;
            }
            let node = views
                .disk
                .nodes
                .iter()
                .find(|n| std::path::Path::new(&n.path) == parent.as_path())
                .unwrap_or_else(|| {
                    panic!(
                        "node for {} missing under root {}",
                        parent.display(),
                        root.display()
                    )
                });
            assert!(
                node.categories[want] > 0,
                "category {} for {} under root {} was {:?}",
                muxlayer_cleanup::disk::CATEGORY_KEYS[want],
                parent.display(),
                root.display(),
                node.categories
            );
        }
    }

    // Repo-context classification: when `.git` is visible inside the scanned
    // root the file is classified as dev project at every root that includes
    // the marker; when the scan root starts below the marker, the missing
    // context must degrade conservatively (other), never guess dev.
    for (root, expected) in [
        (base.clone(), dev),
        (project_dir.clone(), dev),
        (target_dir.clone(), other),
        (project_dir.join("target"), other),
    ] {
        let db_path = tmp.path().join(format!(
            "derive-dev-{}.sqlite",
            root.to_string_lossy().replace('/', "_")
        ));
        let mut db = IndexDb::open(&db_path).unwrap();
        let spec = ScopeSpec::for_root(&root);
        build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
        let views = derive_for(&root, &db, &spec, 0);
        let node = views
            .disk
            .nodes
            .iter()
            .find(|n| std::path::Path::new(&n.path) == target_dir.as_path())
            .unwrap_or_else(|| {
                panic!(
                    "target node missing for root {}",
                    root.display()
                )
            });
        assert!(
            node.categories[expected] > 0,
            "expected {} for {} under root {}, got {:?}",
            muxlayer_cleanup::disk::CATEGORY_KEYS[expected],
            target_dir.display(),
            root.display(),
            node.categories
        );
        if expected == other {
            assert_eq!(
                node.categories[dev], 0,
                "must not guess dev category when repo marker is outside scan root"
            );
        }
    }
}
