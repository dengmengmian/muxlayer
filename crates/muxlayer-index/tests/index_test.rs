use std::fs;
use std::path::Path;

use muxlayer_index::db::{open_or_recover, IndexDb};
use muxlayer_index::incremental::DirtyDir;
use muxlayer_index::query::{self, top_directories, top_files};
use muxlayer_index::sync::{build_full_index, sync_scope, SyncRequest};
use muxlayer_index::writer::{CursorUpdate, ScopeSpec};
use tempfile::TempDir;

fn fixture(tmp: &TempDir) -> std::path::PathBuf {
    let root = fs::canonicalize(tmp.path()).unwrap().join("root");
    fs::create_dir_all(root.join("a/b")).unwrap();
    fs::create_dir_all(root.join("c")).unwrap();
    fs::write(root.join("a/one.bin"), vec![1u8; 64 * 1024]).unwrap();
    fs::write(root.join("a/b/two.bin"), vec![2u8; 128 * 1024]).unwrap();
    fs::write(root.join("c/中文 文件.bin"), vec![3u8; 32 * 1024]).unwrap();
    fs::hard_link(root.join("a/one.bin"), root.join("c/one-hard.bin")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(root.join("a/one.bin"), root.join("a/link")).unwrap();
    root
}

#[test]
fn full_index_builds_queries_and_accounting() {
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let db_path = tmp.path().join("index.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    let report = build_full_index(&mut db, &spec, 4, None, "{}", None).unwrap();
    assert_eq!(report.counters.files, 4);
    assert_eq!(report.counters.dirs, 3); // a, a/b, c
    assert!(report.counters.symlinks >= 1);
    assert_eq!(report.accounting.confidence, "observed");
    // Hardlink object counted once physically; directory entries counted 4.
    assert_eq!(report.accounting.files, 3);
    assert_eq!(report.accounting.hardlinks_deduped, 1);
    assert!(report.accounting.shared_bytes > 0);

    let summary = query::summary(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_eq!(summary.files, 3);
    assert_eq!(summary.allocated_bytes, report.accounting.allocated_bytes);

    let dirs = top_directories(&db.conn, &spec.scope_fingerprint, 10).unwrap();
    assert!(!dirs.is_empty());
    assert!(dirs[0].total_allocated >= 128 * 1024);

    let files = top_files(&db.conn, &spec.scope_fingerprint, 10).unwrap();
    assert_eq!(files.first().unwrap().name, "two.bin");

    let scope = query::load_scope(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    let root_dir = scope.root_dir_id;
    let page = query::list_children(&db.conn, &spec.scope_fingerprint, root_dir, 0, 10, "size").unwrap();
    assert_eq!(page.total, 2);
    assert_eq!(page.rows[0].name, "a");

    let page2 = query::page_files(&db.conn, &spec.scope_fingerprint, 0, 2, 0).unwrap();
    assert_eq!(page2.rows.len(), 2);
    assert_eq!(page2.total, 3, "unique file objects (hardlink counted once)");

    let b_dir = query::resolve_dir_path(&db.conn, &spec.scope_fingerprint, &root.join("a/b"))
        .unwrap()
        .unwrap();
    let b_children = query::list_children(&db.conn, &spec.scope_fingerprint, b_dir, 0, 10, "name").unwrap();
    assert_eq!(b_children.rows[0].name, "two.bin");
}

#[test]
fn no_change_sync_is_fast_incremental_and_preserves_generation() {
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let db_path = tmp.path().join("index.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    let full = build_full_index(&mut db, &spec, 4, None, "{}", None).unwrap();
    let cursor = CursorUpdate {
        journal_kind: "fsevents".into(),
        journal_id: "vol1".into(),
        cursor: 42,
        valid_from: 1,
    };
    let req = SyncRequest {
        scope: spec.clone(),
        full_rebuild: false,
        dirty: vec![],
        events_lost: false,
        coverage_json: "{}".into(),
        cursor: Some(cursor),
        concurrency: 4,
        exclude_paths: Vec::new(),
    };
    let out = sync_scope(&mut db, &req, None).unwrap();
    assert_eq!(out.mode, "incremental");
    assert!(out.generation > full.generation);
    assert_eq!(out.incremental.unwrap().entries_added, 0);
    assert_eq!(out.accounting.files, full.accounting.files);
    let stored = muxlayer_index::incremental::load_cursor(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_eq!(stored.cursor, 42);
}

#[test]
fn cancellation_rolls_back_and_keeps_previous_snapshot() {
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let db_path = tmp.path().join("index.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    let first = build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
    // Add another file so a rebuild would differ, then cancel before/walk.
    fs::write(root.join("c/new.bin"), vec![9u8; 4096]).unwrap();
    let cancel = || true;
    let err = build_full_index(&mut db, &spec, 2, Some(&cancel), "{}", None);
    assert!(err.is_err());
    let summary = query::summary(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_eq!(summary.files, first.accounting.files);
    let scope = query::load_scope(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_eq!(scope.active_generation, first.generation);
}

#[test]
fn dropping_writer_without_commit_rolls_back_uncommitted_generation() {
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let db_path = tmp.path().join("index.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    let first = build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
    {
        let writer = muxlayer_index::writer::FullScanWriter::begin(&mut db, &spec).unwrap();
        // Abrupt "crash": drop without finish/commit.
        drop(writer);
    }
    let summary = query::summary(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_eq!(summary.files, first.accounting.files);
    let scope = query::load_scope(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_eq!(scope.active_generation, first.generation);
}

#[test]
fn migration_preserves_unrelated_tables_and_reset_only_clears_index() {
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("app.sqlite");
    {
        let conn = rusqlite::Connection::open(&db_path).unwrap();
        conn.execute_batch(
            "CREATE TABLE cleanup_settings (key TEXT PRIMARY KEY, value TEXT);
             INSERT INTO cleanup_settings VALUES ('dev_roots', '[\"/x\"]');
             CREATE TABLE cleanup_history (id TEXT PRIMARY KEY, note TEXT);
             INSERT INTO cleanup_history VALUES ('h1', 'keep me');",
        )
        .unwrap();
    }
    let mut db = IndexDb::open(&db_path).unwrap();
    assert_eq!(db.schema_version().unwrap(), 1);
    let root = fixture(&tmp);
    let spec = ScopeSpec::for_root(&root);
    build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
    db.reset().unwrap();
    let stats = db.stats().unwrap();
    assert_eq!(stats.files, 0);
    let settings: String = db
        .conn
        .query_row(
            "SELECT value FROM cleanup_settings WHERE key='dev_roots'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(settings, "[\"/x\"]");
    let history: String = db
        .conn
        .query_row("SELECT note FROM cleanup_history WHERE id='h1'", [], |r| r.get(0))
        .unwrap();
    assert_eq!(history, "keep me");
}

#[test]
fn corrupt_database_is_moved_aside_and_recreated() {
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("broken.sqlite");
    fs::write(&db_path, b"this is not a sqlite database at all, definitely garbage").unwrap();
    let (_db, recovered) = open_or_recover(&db_path).unwrap();
    assert!(recovered);
    assert!(db_path.exists());
    assert!(tmp.path().join("broken.sqlite.corrupt").exists());
    let check = rusqlite::Connection::open(&db_path).unwrap();
    let tables: i64 = check
        .query_row(
            "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name LIKE 'index_%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(tables >= 5);
}

#[test]
fn wal_reader_sees_previous_snapshot_while_writer_uncommitted() {
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let db_path = tmp.path().join("index.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    let first = build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
    let writer = muxlayer_index::writer::FullScanWriter::begin(&mut db, &spec).unwrap();
    // Uncommitted rebuild wiped rows inside the transaction only; a separate
    // reader connection must still see the previous committed snapshot.
    let reader = IndexDb::open_reader(&db_path).unwrap();
    let stats = muxlayer_index::schema::table_stats(&reader).unwrap();
    assert!(stats.files > 0);
    let stored: Option<String> = reader
        .query_row(
            "SELECT summary_json FROM index_accounting WHERE scope_fingerprint = ?1 AND generation = ?2",
            rusqlite::params![spec.scope_fingerprint, first.generation],
            |r| r.get(0),
        )
        .ok();
    assert!(stored.is_some());
    drop(writer);
}

#[test]
fn scope_outside_root_dirty_is_ignored() {
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let db_path = tmp.path().join("index.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
    let out = sync_scope(
        &mut db,
        &SyncRequest {
            scope: spec.clone(),
            full_rebuild: false,
            dirty: vec![DirtyDir::new(Path::new("/definitely/not/in/root").to_path_buf(), "test")],
            events_lost: false,
            coverage_json: "{}".into(),
            cursor: None,
            concurrency: 2,
            exclude_paths: Vec::new(),
        },
        None,
    )
    .unwrap();
    assert_eq!(out.mode, "incremental");
}

#[test]
fn missing_scope_falls_back_to_full() {
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let db_path = tmp.path().join("index.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec {
        root: root.clone(),
        scope_fingerprint: "custom-scope".into(),
    };
    let out = sync_scope(
        &mut db,
        &SyncRequest {
            scope: spec.clone(),
            full_rebuild: false,
            dirty: vec![DirtyDir::new(root.clone(), "test")],
            events_lost: false,
            coverage_json: "{}".into(),
            cursor: None,
            concurrency: 2,
            exclude_paths: Vec::new(),
        },
        None,
    )
    .unwrap();
    assert_eq!(out.mode, "full");
    assert!(out.fell_back_to_full);
    assert!(out.full.is_some());
}

#[test]
fn excluded_paths_are_not_indexed_or_reintroduced_by_incremental() {
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let excluded = root.join("selfdata");
    fs::create_dir_all(&excluded).unwrap();
    fs::write(excluded.join("index.sqlite"), vec![1u8; 4096]).unwrap();
    let db_path = tmp.path().join("exclude-index.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    let report = muxlayer_index::sync::build_full_index_with_excludes(
        &mut db,
        &spec,
        4,
        None,
        "{}",
        None,
        std::slice::from_ref(&excluded),
    )
    .unwrap();
    assert!(report.counters.entries > 0);
    let dump = query::dump_entries(&db.conn, &spec.scope_fingerprint).unwrap();
    assert!(
        !dump.iter().any(|e| e.path.contains("selfdata")),
        "excluded subtree must not be indexed"
    );
    // Incremental parent refresh must not re-add the excluded subtree.
    fs::write(root.join("a/new.bin"), vec![2u8; 1024]).unwrap();
    fs::write(excluded.join("index.sqlite"), vec![1u8; 8192]).unwrap();
    let out = sync_scope(
        &mut db,
        &SyncRequest {
            scope: spec.clone(),
            full_rebuild: false,
            dirty: vec![DirtyDir::recursive(root.clone(), "test")],
            events_lost: false,
            coverage_json: "{}".into(),
            cursor: None,
            concurrency: 2,
            exclude_paths: vec![excluded.clone()],
        },
        None,
    )
    .unwrap();
    assert_eq!(out.mode, "incremental");
    let dump = query::dump_entries(&db.conn, &spec.scope_fingerprint).unwrap();
    assert!(dump.iter().any(|e| e.path.ends_with("a/new.bin")));
    assert!(!dump.iter().any(|e| e.path.contains("selfdata")));
}
