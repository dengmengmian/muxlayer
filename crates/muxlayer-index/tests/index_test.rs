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

    // Full-build accounting is produced via the in-memory hint path; deleting
    // the cached summary forces the SQL-side reconciliation path and both must
    // agree on every field (hard links, entry counts, shared/reclaimable bytes).
    db.conn.execute("DELETE FROM index_accounting", []).unwrap();
    let recomputed = query::summary(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_eq!(
        serde_json::to_value(&summary).unwrap(),
        serde_json::to_value(&recomputed).unwrap(),
        "hinted full-build accounting must match SQL reconciliation"
    );

    let dirs = top_directories(&db.conn, &spec.scope_fingerprint, 10).unwrap();
    assert!(!dirs.is_empty());
    assert!(dirs[0].total_allocated >= 128 * 1024);

    let files = top_files(&db.conn, &spec.scope_fingerprint, 10).unwrap();
    assert_eq!(files.first().unwrap().name, "two.bin");
    let linked = files
        .iter()
        .find(|f| f.nlink == 2)
        .expect("hard-linked object present in top files");
    assert_eq!(linked.entry_count, 2, "sparse link count must be populated");
    assert!(linked.path.ends_with("one.bin") || linked.path.ends_with("one-hard.bin"));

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
        coverage_context: Default::default(),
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
    assert_eq!(db.schema_version().unwrap(), muxlayer_index::schema::SCHEMA_VERSION);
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
            coverage_context: Default::default(),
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
            coverage_context: Default::default(),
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
            coverage_context: Default::default(),
        },
        None,
    )
    .unwrap();
    assert_eq!(out.mode, "incremental");
    let dump = query::dump_entries(&db.conn, &spec.scope_fingerprint).unwrap();
    assert!(dump.iter().any(|e| e.path.ends_with("a/new.bin")));
    assert!(!dump.iter().any(|e| e.path.contains("selfdata")));
}

#[test]
fn full_build_stores_real_coverage_and_records_errors() {
    use muxlayer_index::sync::{sync_scope, CoverageContext};
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let denied = root.join("a/denied");
    fs::create_dir_all(&denied).unwrap();
    fs::write(denied.join("secret.bin"), vec![7u8; 4096]).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&denied, fs::Permissions::from_mode(0o000)).unwrap();
    }
    let db_path = tmp.path().join("coverage.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    let outcome = sync_scope(
        &mut db,
        &SyncRequest {
            scope: spec.clone(),
            full_rebuild: true,
            dirty: Vec::new(),
            events_lost: false,
            coverage_json: "{}".into(),
            cursor: None,
            concurrency: 2,
            exclude_paths: Vec::new(),
            coverage_context: CoverageContext {
                scope_kind: "directories".into(),
                roots_display: vec![root.to_string_lossy().into_owned()],
                volume_ids: Vec::new(),
                exclusions: Vec::new(),
            },
        },
        None,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&denied, fs::Permissions::from_mode(0o755));
    }
    let cov = outcome.coverage.expect("coverage record must be stored");
    assert_eq!(cov.scope_kind, "directories");
    assert!(cov.enumerated_directories >= 3, "dirs enumerated: {}", cov.enumerated_directories);
    assert_eq!(cov.observed_files, 4);
    assert_eq!(cov.unique_file_objects, 3);
    assert!(cov.observed_symlinks >= 1);
    assert_eq!(cov.excluded_count, 0);
    assert!(cov.coverage_state == "complete" || cov.coverage_state == "partial");
    #[cfg(unix)]
    assert!(
        cov.permission_denied >= 1 && cov.coverage_state == "partial",
        "unreadable directory must be recorded as partial coverage: {:?}",
        cov
    );
    // Stored generation row must carry the same non-empty coverage JSON.
    let stored: String = db
        .conn
        .query_row(
            "SELECT coverage_json FROM index_generations WHERE id = ?1",
            [outcome.generation],
            |r| r.get(0),
        )
        .unwrap();
    assert!(stored.contains("coverageState"), "coverage_json was: {stored}");
    assert!(stored.contains("uniqueFileObjects"));
}

#[test]
fn deferred_indexes_are_restored_after_aborted_build_and_missing_indexes_heal_on_open() {
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let db_path = tmp.path().join("idx.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    // Fresh build: deferred indexes are dropped during ingest and recreated
    // by finish.
    build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
    // Rebuild path keeps them; an aborted fresh-style begin must not leave
    // them missing either.
    {
        let writer = muxlayer_index::writer::FullScanWriter::begin(&mut db, &spec).unwrap();
        drop(writer);
    }
    for (name, _) in muxlayer_index::schema::DEFERRED_INDEXES {
        let found: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name=?1",
                [name],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(found, 1, "index {name} must exist after rollback");
    }
    // Simulate an index left missing by an interrupted build/repair: opening
    // the database again must restore it from the schema catalog.
    db.conn
        .execute_batch("DROP INDEX IF EXISTS idx_index_file_scope_allocated;")
        .unwrap();
    drop(db);
    let db = IndexDb::open(&db_path).unwrap();
    for (name, _) in muxlayer_index::schema::DEFERRED_INDEXES {
        let found: i64 = db
            .conn
            .query_row(
                "SELECT COUNT(*) FROM sqlite_master WHERE type='index' AND name=?1",
                [name],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(found, 1, "index {name} must be healed on open");
    }
}

#[test]
fn canonical_scopes_deduplicates_nested_roots() {
    use muxlayer_index::query::{canonical_scopes, ScopeInfo};
    let scope = |fp: &str, root: &str, updated_ms: i64| ScopeInfo {
        scope_fingerprint: fp.to_string(),
        root_path: std::path::PathBuf::from(root),
        volume_id: "dev:1".to_string(),
        journal_kind: "fsevents".to_string(),
        active_generation: 1,
        root_dir_id: 1,
        updated_ms,
        storage_key: String::new(),
    };
    let scopes = vec![
        scope("a", "/Users/mengmian", 1),
        scope("b", "/Users", 2),
        scope("c", "/Volumes/Ext", 3),
        scope("d", "/Users2", 4),
        scope("e", "/Users", 5),
    ];
    let kept = canonical_scopes(scopes);
    let roots: Vec<String> = kept
        .iter()
        .map(|s| s.root_path.to_string_lossy().into_owned())
        .collect();
    assert!(roots.contains(&"/Users".to_string()));
    assert!(roots.contains(&"/Volumes/Ext".to_string()));
    assert!(roots.contains(&"/Users2".to_string()));
    assert!(!roots.contains(&"/Users/mengmian".to_string()));
    assert_eq!(
        roots.iter().filter(|r| r.as_str() == "/Users").count(),
        1,
        "duplicate root entries collapse to the newest one"
    );
}

#[test]
fn full_rebuild_publishes_via_staging_key_and_reclaims_old_rows() {
    use muxlayer_index::sync::sync_scope;
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let db_path = tmp.path().join("rebuild.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    let first = build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
    let scope = query::load_scope(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_eq!(scope.storage_key, spec.scope_fingerprint, "fresh build uses public key");
    fs::write(root.join("c/added.bin"), vec![5u8; 8192]).unwrap();
    let out = sync_scope(
        &mut db,
        &SyncRequest {
            scope: spec.clone(),
            full_rebuild: true,
            dirty: Vec::new(),
            events_lost: false,
            coverage_json: "{}".into(),
            cursor: None,
            concurrency: 2,
            exclude_paths: Vec::new(),
            coverage_context: Default::default(),
        },
        None,
    )
    .unwrap();
    assert_eq!(out.mode, "full");
    assert!(out.generation > first.generation);
    let scope = query::load_scope(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_ne!(scope.storage_key, spec.scope_fingerprint, "rebuild publishes a staging key");
    let summary = query::summary(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_eq!(summary.files, 4);
    let entries = query::dump_entries(&db.conn, &spec.scope_fingerprint).unwrap();
    assert!(entries.iter().any(|e| e.path.ends_with("c/added.bin")));
    // Only the active storage key remains in the data tables.
    let keys: i64 = db
        .conn
        .query_row(
            "SELECT COUNT(DISTINCT scope_id) FROM index_file_objects",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(keys, 1, "retired generation rows must be reclaimed");
    // Incremental refresh keeps working against the swapped storage key.
    fs::write(root.join("c/added2.bin"), vec![6u8; 4096]).unwrap();
    let out2 = sync_scope(
        &mut db,
        &SyncRequest {
            scope: spec.clone(),
            full_rebuild: false,
            dirty: vec![DirtyDir::new(root.join("c"), "test")],
            events_lost: false,
            coverage_json: "{}".into(),
            cursor: None,
            concurrency: 2,
            exclude_paths: Vec::new(),
            coverage_context: Default::default(),
        },
        None,
    )
    .unwrap();
    assert_eq!(out2.mode, "incremental");
    let summary = query::summary(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_eq!(summary.files, 5);
}

#[test]
fn delete_scope_data_removes_staging_keyed_scope_rows() {
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let db_path = tmp.path().join("prune.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
    // Force a staging-key publish, then delete the public scope.
    let out = sync_scope(
        &mut db,
        &SyncRequest {
            scope: spec.clone(),
            full_rebuild: true,
            dirty: Vec::new(),
            events_lost: false,
            coverage_json: "{}".into(),
            cursor: None,
            concurrency: 2,
            exclude_paths: Vec::new(),
            coverage_context: Default::default(),
        },
        None,
    )
    .unwrap();
    assert_eq!(out.mode, "full");
    let scope = query::load_scope(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert!(!scope.storage_key.is_empty());
    muxlayer_index::writer::delete_scope_data(&db.conn, &spec.scope_fingerprint).unwrap();
    assert!(query::load_scope(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .is_none());
    for table in [
        "index_directories",
        "index_directory_entries",
        "index_file_objects",
        "index_directory_aggregates",
    ] {
        let count: i64 = db
            .conn
            .query_row(&format!("SELECT COUNT(*) FROM {table}"), [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0, "{table} must be empty after scope deletion");
    }
    assert_eq!(
        query::summary(&db.conn, &spec.scope_fingerprint).unwrap().is_none(),
        true
    );
}


#[test]
fn staging_rebuild_then_root_identity_change_forces_full_rescan() {
    use muxlayer_index::sync::sync_scope;
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let db_path = tmp.path().join("staging-identity.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
    // Force a staging-key publish so the live rows are no longer keyed by the
    // public fingerprint.
    let out = sync_scope(
        &mut db,
        &SyncRequest {
            scope: spec.clone(),
            full_rebuild: true,
            dirty: Vec::new(),
            events_lost: false,
            coverage_json: "{}".into(),
            cursor: None,
            concurrency: 2,
            exclude_paths: Vec::new(),
            coverage_context: Default::default(),
        },
        None,
    )
    .unwrap();
    assert_eq!(out.mode, "full");
    let scope = query::load_scope(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_ne!(scope.storage_key, spec.scope_fingerprint);
    // Replace the root directory with a different inode at the same path.
    let backup = tmp.path().join("root-old");
    fs::rename(&root, &backup).unwrap();
    fs::create_dir_all(&root).unwrap();
    fs::write(root.join("fresh.bin"), vec![4u8; 4096]).unwrap();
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
            coverage_context: Default::default(),
        },
        None,
    )
    .unwrap();
    assert_eq!(out.mode, "full", "root identity change must not be applied incrementally after staging rebuild");
    assert!(out.fell_back_to_full);
    let entries = query::dump_entries(&db.conn, &spec.scope_fingerprint).unwrap();
    assert!(entries.iter().any(|e| e.path.ends_with("fresh.bin")));
    assert!(!entries.iter().any(|e| e.path.ends_with("a/one.bin")));
}

#[cfg(unix)]
#[test]
fn incremental_unreadable_directory_marks_coverage_partial() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let db_path = tmp.path().join("partial.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
    let denied = root.join("a/b");
    fs::set_permissions(&denied, fs::Permissions::from_mode(0o000)).unwrap();
    let out = sync_scope(
        &mut db,
        &SyncRequest {
            scope: spec.clone(),
            full_rebuild: false,
            dirty: vec![DirtyDir::new(denied.clone(), "test")],
            events_lost: false,
            coverage_json: "{}".into(),
            cursor: None,
            concurrency: 2,
            exclude_paths: Vec::new(),
            coverage_context: Default::default(),
        },
        None,
    )
    .unwrap();
    let _ = fs::set_permissions(&denied, fs::Permissions::from_mode(0o755));
    let rep = out.incremental.expect("incremental report");
    assert!(rep.unreadable_dirs >= 1, "directory must be reported unreadable");
    let cov = out.coverage.expect("coverage carried from full calibration");
    assert_eq!(cov.coverage_state, "partial");
    assert!(cov
        .partial_reasons
        .iter()
        .any(|r| r == "incremental_unreadable_dirs"));
}

#[test]
fn caller_coverage_json_cannot_forge_complete_over_measured_partial() {
    use muxlayer_index::sync::sync_scope;
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let denied = root.join("a/denied");
    fs::create_dir_all(&denied).unwrap();
    fs::write(denied.join("secret.bin"), vec![7u8; 4096]).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&denied, fs::Permissions::from_mode(0o000)).unwrap();
    }
    let db_path = tmp.path().join("forge.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    let out = sync_scope(
        &mut db,
        &SyncRequest {
            scope: spec.clone(),
            full_rebuild: true,
            dirty: Vec::new(),
            events_lost: false,
            coverage_json: r#"{"coverageState":"complete","customNote":"ok"}"#.into(),
            cursor: None,
            concurrency: 2,
            exclude_paths: Vec::new(),
            coverage_context: Default::default(),
        },
        None,
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = fs::set_permissions(&denied, fs::Permissions::from_mode(0o755));
    }
    let cov = out.coverage.expect("coverage");
    assert_eq!(cov.coverage_state, "partial", "measured partial must win over caller json");
    #[cfg(unix)]
    assert!(cov.permission_denied >= 1);
}

#[test]
fn stale_missing_or_corrupt_accounting_cache_is_safely_recomputed() {
    let tmp = TempDir::new().unwrap();
    let root = fixture(&tmp);
    let db_path = tmp.path().join("index.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    let first = build_full_index(&mut db, &spec, 4, None, "{}", None).unwrap();
    let fresh = first.accounting.clone();
    assert_eq!(fresh.accounting_version, muxlayer_cleanup::accounting::ACCOUNTING_CONTRACT_VERSION);

    let update = |conn: &rusqlite::Connection, value: &str| {
        conn.execute(
            "UPDATE index_accounting SET summary_json = ?3 WHERE scope_fingerprint = ?1 AND generation = ?2",
            rusqlite::params![spec.scope_fingerprint, first.generation, value],
        )
        .unwrap();
    };

    // 1. Old v1 JSON with the retired field name and no version.
    let old = r#"{"logicalBytes":1,"attributedBytes":1,"allocatedBytes":1,"sharedBytes":0,"unknownBytes":0,"eligibleBytes":0,"recommendedBytes":0,"estimatedReclaimableBytes":999999999,"quarantinedBytes":0,"observedFreeSpaceDeltaBytes":null,"confidence":"observed","files":1,"dirs":0,"symlinks":0,"hardlinksDeduped":0,"cloneAliases":0}"#;
    update(&db.conn, old);
    let rebuilt = query::summary(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .expect("summary rebuilt from index objects");
    assert_eq!(
        rebuilt.accounting_version,
        muxlayer_cleanup::accounting::ACCOUNTING_CONTRACT_VERSION
    );
    assert_eq!(rebuilt.files, fresh.files);
    assert_eq!(
        rebuilt.estimated_physical_releasable_bytes,
        fresh.estimated_physical_releasable_bytes
    );
    assert_ne!(
        rebuilt.estimated_physical_releasable_bytes, 999_999_999,
        "old field value must never be mapped into new semantic"
    );

    // 2. Mixed version (future version) JSON.
    let mut future = serde_json::to_value(&fresh).unwrap();
    future["accountingVersion"] = serde_json::json!(999);
    future["estimatedPhysicalReleasableBytes"] = serde_json::json!(123456789);
    update(&db.conn, &future.to_string());
    let rebuilt = query::summary(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_eq!(rebuilt.accounting_version, muxlayer_cleanup::accounting::ACCOUNTING_CONTRACT_VERSION);
    assert_eq!(rebuilt.allocated_bytes, fresh.allocated_bytes);

    // 3. Corrupt/truncated cache.
    update(&db.conn, "{\"logicalBytes\":");
    let rebuilt = query::summary(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_eq!(rebuilt.files, fresh.files);

    // 4. Incremental sync after stale cache must not reuse or delta from it.
    update(&db.conn, old);
    fs::write(root.join("a/one.bin"), vec![7u8; 64 * 1024]).unwrap();
    let out = sync_scope(
        &mut db,
        &SyncRequest {
            scope: spec.clone(),
            full_rebuild: false,
            dirty: vec![DirtyDir::new(root.join("a"), "test")],
            events_lost: false,
            coverage_json: "{}".into(),
            cursor: None,
            concurrency: 4,
            exclude_paths: Vec::new(),
            coverage_context: Default::default(),
        },
        None,
    )
    .unwrap();
    let mode = out
        .incremental
        .as_ref()
        .map(|r| r.accounting_mode.as_str())
        .unwrap_or("full");
    assert_eq!(
        mode, "full_recompute",
        "stale old JSON must never be reused or entered as incremental_delta"
    );
    let summary = query::summary(&db.conn, &spec.scope_fingerprint)
        .unwrap()
        .unwrap();
    assert_eq!(summary.accounting_version, muxlayer_cleanup::accounting::ACCOUNTING_CONTRACT_VERSION);
}

#[test]
fn v5_fingerprint_cache_migrates_to_ctime_ns_and_drops_old_rows() {
    let tmp = TempDir::new().unwrap();
    let db_path = tmp.path().join("index.sqlite");
    {
        let db = IndexDb::open(&db_path).unwrap();
        assert_eq!(db.schema_version().unwrap(), muxlayer_index::schema::SCHEMA_VERSION);
        // Simulate a v5 database carrying the old millisecond column and rows.
        db.conn
            .execute_batch(
                "DROP TABLE index_content_fingerprints;
                 CREATE TABLE index_content_fingerprints (
                     object_key TEXT PRIMARY KEY, dev INTEGER NOT NULL, ino_hi INTEGER NOT NULL DEFAULT 0,
                     ino INTEGER NOT NULL, logical_size INTEGER NOT NULL, mtime_ns INTEGER NOT NULL,
                     ctime_ms INTEGER NOT NULL, sample_hash TEXT, full_hash TEXT,
                     algorithm_version INTEGER NOT NULL, observed_revision INTEGER NOT NULL, updated_ms INTEGER NOT NULL
                 );
                 CREATE INDEX idx_index_fp_revision ON index_content_fingerprints(observed_revision);
                 INSERT INTO index_content_fingerprints VALUES ('1:0:2', 1, 0, 2, 10, 100, 200, 's', 'f', 1, 1, 1);
                 PRAGMA user_version = 5;",
            )
            .unwrap();
    }
    let db = IndexDb::open(&db_path).unwrap();
    assert_eq!(db.schema_version().unwrap(), 6);
    let cols: Vec<String> = db
        .conn
        .prepare("PRAGMA table_info(index_content_fingerprints)")
        .unwrap()
        .query_map([], |r| r.get::<_, String>(1))
        .unwrap()
        .map(|r| r.unwrap())
        .collect();
    assert!(cols.iter().any(|c| c == "ctime_ns"));
    assert!(!cols.iter().any(|c| c == "ctime_ms"));
    let rows: i64 = db
        .conn
        .query_row("SELECT COUNT(*) FROM index_content_fingerprints", [], |r| r.get(0))
        .unwrap();
    assert_eq!(rows, 0, "old fingerprint rows are dropped, never reinterpreted");
    // Old cache table missing entirely is also safely rebuilt (cache only).
    // Business tables live in another database and are untouched.
}
