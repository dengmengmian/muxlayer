//! A3.1 streaming provisional preview: bounded data is available from the
//! real enumeration stream before the persistent generation is published, and
//! the observer receives snapshots from the production full-build path.

use std::fs;
use std::sync::Mutex;

use muxlayer_cleanup::inventory::{DirScanEntry, EntryKind};
use muxlayer_index::db::IndexDb;
use muxlayer_index::preview::ProvisionalPreview;
use muxlayer_index::query;
use muxlayer_index::sync::{build_full_index_with_coverage_observer, CoverageContext};
use muxlayer_index::writer::{FullScanWriter, ScopeSpec};
use tempfile::TempDir;

fn fixture(tmp: &TempDir) -> std::path::PathBuf {
    let root = fs::canonicalize(tmp.path()).unwrap().join("root");
    fs::create_dir_all(root.join("project/node_modules/dep")).unwrap();
    fs::create_dir_all(root.join("data")).unwrap();
    fs::create_dir_all(root.join(".hidden")).unwrap();
    fs::write(root.join("project/Cargo.toml"), b"[package]\nname=\"x\"\n").unwrap();
    fs::write(root.join("project/src.rs"), vec![1u8; 8 * 1024]).unwrap();
    fs::write(
        root.join("project/node_modules/dep/index.js"),
        vec![2u8; 96 * 1024],
    )
    .unwrap();
    fs::write(root.join("data/big.bin"), vec![3u8; 512 * 1024]).unwrap();
    fs::write(root.join(".hidden/secret.txt"), b"hidden").unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("data/big.bin"), root.join("data/link")).unwrap();
    root
}

fn entry(name: &str, kind: EntryKind, logical: u64, allocated: u64) -> DirScanEntry {
    DirScanEntry {
        name: name.into(),
        kind,
        dev: 1,
        ino: 7,
        ino_hi: 0,
        identity_known: true,
        nlink: 1,
        nlink_known: true,
        logical_bytes: logical,
        allocated_bytes: allocated,
        allocated_known: true,
        mtime_ns: Some(1_700_000_000_000_000_000),
        ctime_ns: Some(1_700_000_000_000_000_000),
        flags: 0,
        dataless: false,
        clone_id: 0,
        clone_known: false,
        clone_ref_count: 0,
        ext_flags: 0,
    }
}

#[test]
fn writer_exposes_provisional_preview_before_generation_is_published() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path().join("root");
    fs::create_dir_all(&root).unwrap();
    let mut db = IndexDb::open(tmp.path().join("index.sqlite").as_path()).unwrap();
    let spec = ScopeSpec::for_root(&root);
    let mut writer = FullScanWriter::begin(&mut db, &spec).unwrap();
    writer
        .ingest_batch(
            &root,
            &[
                entry("Cargo.toml", EntryKind::File, 120, 4096),
                entry("node_modules", EntryKind::Dir, 0, 0),
            ],
        )
        .unwrap();
    writer
        .ingest_batch(
            &root.join("node_modules"),
            &[entry("pkg.js", EntryKind::File, 200_000, 200_704)],
        )
        .unwrap();
    let preview = writer.preview_snapshot(3);
    assert_eq!(preview.state, "provisional");
    assert_eq!(preview.scope, root.to_string_lossy());
    assert_eq!(preview.files, 2);
    assert_eq!(preview.dirs, 1);
    assert_eq!(preview.entries, 3);
    assert_eq!(preview.permission_denied, 3);
    assert_eq!(
        preview.top_files[0].path,
        root.join("node_modules/pkg.js").to_string_lossy()
    );
    assert!(
        preview
            .projects
            .iter()
            .any(|p| p.path == root.to_string_lossy()
                && p.markers.contains(&"Cargo.toml".to_string()))
    );
    assert!(preview
        .cache_categories
        .iter()
        .any(|c| c.key == "node_modules" && c.files == 1));
    // No active generation exists yet: preview came from the in-flight stream.
    writer.rollback();
    let active: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(*) FROM index_scopes WHERE scope_fingerprint = ?1 AND active_generation > 0",
            [&spec.scope_fingerprint],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(active, 0);
}

#[test]
fn full_build_observer_receives_real_streaming_preview() {
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let mut db = IndexDb::open(tmp.path().join("index.sqlite").as_path()).unwrap();
    let spec = ScopeSpec::for_root(&root);
    let seen: Mutex<Vec<ProvisionalPreview>> = Mutex::new(Vec::new());
    let observer = |p: ProvisionalPreview| {
        seen.lock().unwrap().push(p);
    };
    let report = build_full_index_with_coverage_observer(
        &mut db,
        &spec,
        4,
        None,
        "{}",
        None,
        &[],
        &CoverageContext::default(),
        Some(&observer),
    )
    .unwrap();
    let previews = seen.into_inner().unwrap();
    assert!(
        !previews.is_empty(),
        "observer must receive at least one preview"
    );
    assert!(previews.iter().all(|p| p.state == "provisional"));
    assert!(previews.windows(2).all(|w| w[0].sequence < w[1].sequence));
    let last = previews.last().unwrap();
    assert_eq!(last.files, report.counters.files);
    assert_eq!(last.dirs, report.counters.dirs);
    assert_eq!(last.entries, report.counters.entries);
    assert!(last
        .top_files
        .iter()
        .any(|f| f.path.ends_with("data/big.bin")));
    assert!(last
        .top_directories
        .iter()
        .any(|d| d.path.ends_with("project")));
    assert!(last
        .cache_categories
        .iter()
        .any(|c| c.key == "node_modules" && c.files == 1));
    assert!(last
        .projects
        .iter()
        .any(|p| p.path.ends_with("project") && p.markers.contains(&"Cargo.toml".to_string())));
}

#[test]
fn hinted_clone_accounting_matches_sql_reconciliation() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap().join("root");
    fs::create_dir_all(&root).unwrap();
    let mut db = IndexDb::open(tmp.path().join("index.sqlite").as_path()).unwrap();
    let spec = ScopeSpec::for_root(&root);
    let mut writer = FullScanWriter::begin(&mut db, &spec).unwrap();
    let mut clone_a = entry("a.bin", EntryKind::File, 1024 * 1024, 1024 * 1024);
    clone_a.ino = 101;
    clone_a.clone_id = 77;
    clone_a.clone_known = true;
    clone_a.clone_ref_count = 2;
    clone_a.ext_flags = 0x41;
    let mut clone_b = entry("b.bin", EntryKind::File, 1024 * 1024, 1024 * 1024);
    clone_b.ino = 102;
    clone_b.clone_id = 77;
    clone_b.clone_known = true;
    clone_b.clone_ref_count = 2;
    clone_b.ext_flags = 0x41;
    let mut plain1 = entry("p1.bin", EntryKind::File, 100_000, 131_072);
    plain1.ino = 103;
    let mut plain2 = entry("p2.bin", EntryKind::File, 50_000, 65_536);
    plain2.ino = 104;
    writer
        .ingest_batch(&root, &[clone_a, clone_b, plain1, plain2])
        .unwrap();
    let report = writer.finish("{}", None).unwrap();
    let acct = report.accounting.clone();
    assert_eq!(acct.files, 4);
    assert_eq!(acct.clone_aliases, 1);
    assert_eq!(acct.allocated_bytes, 1024 * 1024 + 131_072 + 65_536);
    assert_eq!(acct.shared_bytes, 1024 * 1024);
    assert_eq!(acct.confidence, "observed");
    // Recompute via the non-hinted SQL reconciliation path and compare.
    db.conn.execute("DELETE FROM index_accounting", []).unwrap();
    let recomputed = query::summary(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(&acct).unwrap(),
        serde_json::to_value(&recomputed).unwrap(),
        "clone accounting hint path must match SQL fallback"
    );
}
