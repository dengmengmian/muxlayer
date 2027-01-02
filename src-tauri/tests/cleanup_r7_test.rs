#![allow(clippy::field_reassign_with_default)]
//! R7 Tauri-layer regression tests: scope persistence/fallback, production
//! test-path sanitisation, protection-policy failure, quarantine reconcile
//! state machine and DB write-error propagation.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use agentgate_lib::cleanup::fileplans::{create_file_plan, reconcile_quarantine, FilePlanItemSpec};
use agentgate_lib::cleanup::scope_api;
use agentgate_lib::cleanup::shared::CleanupShared;
use agentgate_lib::cleanup::store::{self, QuarantineEntry};
use agentgate_lib::storage::db::DbPool;

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn setup_home() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    // HOME must be set before CleanupShared::new (home is canonicalized then).
    std::env::set_var("HOME", &home);
    let data = home.join("Library/Application Support/com.mengmian.r7test");
    (tmp, data)
}

fn shared_with_db(data: &Path) -> (CleanupShared, DbPool, PathBuf) {
    let pool = agentgate_lib::storage::db::init_database(&data.to_path_buf()).unwrap();
    let shared = CleanupShared::new(pool.clone(), data.to_path_buf(), vec![data.to_path_buf()]);
    (shared, pool, data.join("agentgate.db"))
}

fn read_only_pool(db_path: &Path) -> DbPool {
    let manager = r2d2_sqlite::SqliteConnectionManager::file(db_path).with_init(|c| {
        c.execute_batch("PRAGMA query_only=ON;")?;
        Ok(())
    });
    r2d2::Pool::builder().max_size(2).build(manager).unwrap()
}

fn qentry(
    dir: &Path,
    id: &str,
    state: &str,
    original: &Path,
    quarantine: &Path,
) -> QuarantineEntry {
    let meta = fs::symlink_metadata(quarantine)
        .or_else(|_| fs::symlink_metadata(original))
        .ok();
    use std::os::unix::fs::MetadataExt;
    let (dev, ino, kind) = meta
        .map(|m| {
            (
                m.dev() as i64,
                m.ino() as i64,
                if m.is_dir() { "dir" } else { "file" },
            )
        })
        .unwrap_or((0, 0, "file"));
    QuarantineEntry {
        entry_id: id.to_string(),
        plan_id: "plan-r7".to_string(),
        item_id: format!("item-{id}"),
        kind: kind.to_string(),
        source: "test".to_string(),
        title: "test.bin".to_string(),
        category: "test".to_string(),
        rule_id: "r".to_string(),
        risk: "low".to_string(),
        reason: "r".to_string(),
        original_path: original.to_string_lossy().into_owned(),
        quarantine_path: quarantine.to_string_lossy().into_owned(),
        dev,
        ino,
        bytes: 10,
        logical_bytes: 10,
        files: 1,
        state: state.to_string(),
        error: None,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        restored_at: None,
        purged_at: None,
        lossy: false,
    }
    .with_valid_identity(dir)
}

trait WithIdentity {
    fn with_valid_identity(self, _dir: &Path) -> Self;
}
impl WithIdentity for QuarantineEntry {
    fn with_valid_identity(self, _dir: &Path) -> Self {
        self
    }
}

#[test]
fn production_sanitize_drops_test_lab_and_missing_roots_only() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (tmp, data) = setup_home();
    let real = tmp.path().join("real-project");
    fs::create_dir_all(&real).unwrap();
    let mut settings = store::CleanupSettings::default();
    settings.dev_roots = vec![
        "/private/tmp/muxlayer-cleanup-r3-final-abc/lab/scan/tree".into(),
        "/definitely/missing/path".into(),
        real.to_string_lossy().into_owned(),
    ];
    settings.app_extra_dirs = vec![
        "/tmp/muxlayer-cleanup-center-r2-3-x/lab/roots/root-a".into(),
        real.to_string_lossy().into_owned(),
    ];
    settings.scan_scope_json = format!(
        r#"{{"kind":"directories","volumes":[],"directories":["/private/tmp/muxlayer-cleanup-r3-final-x/lab/scan","{}"],"exclusions":[]}}"#,
        real.to_string_lossy()
    );
    if !scope_api::is_test_build() {
        scope_api::sanitize_settings(&mut settings);
        assert_eq!(settings.dev_roots.len(), 1);
        assert!(settings.dev_roots[0].contains("real-project"));
        assert_eq!(settings.app_extra_dirs.len(), 1);
        let v: serde_json::Value =
            serde_json::from_str(&settings.scan_scope_json).expect("scope json kept");
        let dirs = v["directories"].as_array().unwrap();
        assert_eq!(dirs.len(), 1);
        assert!(dirs[0].as_str().unwrap().contains("real-project"));
    }
    let rules = vec![
        muxlayer_cleanup::types::ProtectionRule {
            id: "1".into(),
            kind: "exclude".into(),
            value: "/private/tmp/muxlayer-cleanup-r3-final-x/lab/scan".into(),
            note: None,
        },
        muxlayer_cleanup::types::ProtectionRule {
            id: "2".into(),
            kind: "exclude".into(),
            value: real.to_string_lossy().into_owned(),
            note: None,
        },
    ];
    if !scope_api::is_test_build() {
        let cleaned = scope_api::sanitize_rules(rules);
        assert_eq!(cleaned.len(), 1);
        assert_eq!(cleaned[0].id, "2");
    }
    let _ = (data, shared_with_db);
}

#[test]
fn scope_get_defaults_entire_mac_and_falls_back_from_deleted_custom_dir() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (tmp, data) = setup_home();
    let (shared, pool, _db) = shared_with_db(&data);
    // Fresh profile: entire Mac.
    let fresh = scope_api::scope_get(&shared).unwrap();
    assert_eq!(
        fresh.scope.kind,
        muxlayer_cleanup::scope::ScanScopeKind::EntireMac
    );
    assert!(!fresh.fallback_used);
    // Saved custom dir that was deleted -> fallback Entire Mac, flagged.
    let mut settings = store::CleanupSettings::default();
    settings.scan_scope_json =
        serde_json::to_string(&muxlayer_cleanup::scope::ScanScope::directories(vec![tmp
            .path()
            .join("gone")
            .to_string_lossy()
            .into_owned()]))
        .unwrap();
    let conn = pool.get().unwrap();
    store::save_settings(&conn, &settings).unwrap();
    drop(conn);
    let fallback = scope_api::scope_get(&shared).unwrap();
    assert_eq!(
        fallback.scope.kind,
        muxlayer_cleanup::scope::ScanScopeKind::EntireMac
    );
    assert!(fallback.fallback_used);
    // Saved valid custom dir is preserved (canonical path, fallback false).
    let keep = tmp.path().join("keep");
    fs::create_dir_all(&keep).unwrap();
    let mut settings2 = store::CleanupSettings::default();
    settings2.scan_scope_json =
        serde_json::to_string(&muxlayer_cleanup::scope::ScanScope::directories(vec![
            keep.to_string_lossy().into_owned(),
            tmp.path().join("gone").to_string_lossy().into_owned(),
        ]))
        .unwrap();
    let conn = pool.get().unwrap();
    store::save_settings(&conn, &settings2).unwrap();
    drop(conn);
    let kept = scope_api::scope_get(&shared).unwrap();
    assert_eq!(
        kept.scope.kind,
        muxlayer_cleanup::scope::ScanScopeKind::Directories
    );
    assert_eq!(
        kept.scope.directories,
        vec![fs::canonicalize(&keep)
            .unwrap()
            .to_string_lossy()
            .to_string()]
    );
    assert!(!kept.fallback_used);
    // No shared snapshot yet -> status invalid/no_snapshot.
    let st = scope_api::snapshot_status(&shared);
    assert!(!st.loaded);
    assert_eq!(st.invalid_reason.as_deref(), Some("no_snapshot"));
    let _ = shared_with_db;
}

#[test]
fn create_file_plan_rejects_lossy_special_path_and_missing_protection_schema() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (tmp, data) = setup_home();
    let (shared, _pool, _db) = shared_with_db(&data);
    let work = tmp.path().join("work");
    fs::create_dir_all(&work).unwrap();
    let f = work.join("a.bin");
    fs::write(&f, b"hello").unwrap();
    let spec = |path: String| FilePlanItemSpec {
        id: "i1".into(),
        title: "a.bin".into(),
        path,
        source: "large_files".into(),
        rule_id: "r".into(),
        category: "other".into(),
        risk: "high".into(),
        tier: "E".into(),
        reason: "r".into(),
        evidence: "e".into(),
        mode: "quarantine".into(),
        allow_system_paths: false,
        app_bundle_id: None,
        app_path: None,
        app_must_be_stopped: false,
        group_id: None,
        group_keep: None,
        sha256: None,
        scan_identity: None, copy_identity: None,
        entry: None,
        dev_candidate: None,
    };
    let lossy = work.join("bad\u{FFFD}.bin").to_string_lossy().into_owned();
    fs::write(&lossy, b"x").unwrap();
    let err =
        create_file_plan(&shared, "large_files", "test", vec![spec(lossy)], vec![]).unwrap_err();
    assert_eq!(err.code, "SPECIAL_PATH_UNSUPPORTED");
    // Missing protection table -> policy load must fail and abort plan creation.
    let data_broken = tmp.path().join("broken-data");
    fs::create_dir_all(&data_broken).unwrap();
    let pool = r2d2::Pool::builder()
        .max_size(1)
        .build(
            r2d2_sqlite::SqliteConnectionManager::file(data_broken.join("empty.db"))
                .with_init(|c| c.execute_batch("CREATE TABLE IF NOT EXISTS cleanup_settings (key TEXT PRIMARY KEY, value TEXT, updated_at TEXT);")),
        )
        .unwrap();
    let shared_broken = CleanupShared::new(pool, data_broken, vec![]);
    // cleanup_protections table absent => load_rules fails.
    let err = create_file_plan(
        &shared_broken,
        "large_files",
        "test",
        vec![spec(f.to_string_lossy().into_owned())],
        vec![],
    )
    .unwrap_err();
    assert!(err.code != "PROTECTED" && err.code != "INVALID_INPUT");
    assert!(f.exists());
}

#[test]
fn reconcile_fixes_purging_restoring_and_failed_states_and_propagates_db_errors() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (tmp, data) = setup_home();
    let (shared, pool, db_path) = shared_with_db(&data);
    let root = tmp.path().join("items");
    fs::create_dir_all(&root).unwrap();

    // 1) purging + quarantine file gone => purged.
    let orig1 = root.join("one.bin");
    let q1 = root.join("q-one");
    fs::write(&orig1, b"one").unwrap();
    let pool_conn = pool.get().unwrap();
    let e1 = qentry(&root, "e1", "purging", &orig1, &q1);
    store::insert_quarantine(&pool_conn, &e1).unwrap();

    // 2) purging + quarantine file still exists => recovery_required.
    let orig2 = root.join("two.bin");
    let q2 = root.join("q-two");
    fs::write(&orig2, b"two").unwrap();
    fs::write(&q2, b"two").unwrap();
    let e2 = qentry(&root, "e2", "purging", &orig2, &q2);
    store::insert_quarantine(&pool_conn, &e2).unwrap();

    // 3) restoring + original reappeared (identity match) => restored.
    let orig3 = root.join("three.bin");
    let q3 = root.join("q-three");
    fs::write(&orig3, b"three").unwrap();
    let e3 = qentry(&root, "e3", "restoring", &orig3, &q3);
    store::insert_quarantine(&pool_conn, &e3).unwrap();

    // 4) restoring + quarantine still exists => quarantined (restore never ran).
    let orig4 = root.join("four.bin");
    let q4 = root.join("q-four");
    fs::write(&q4, b"four").unwrap();
    let e4 = qentry(&root, "e4", "restoring", &orig4, &q4);
    store::insert_quarantine(&pool_conn, &e4).unwrap();

    // 5) failed + original missing but quarantine present with matching id => quarantined.
    let orig5 = root.join("five.bin");
    let q5 = root.join("q-five");
    fs::write(&q5, b"five").unwrap();
    let e5 = qentry(&root, "e5", "failed", &orig5, &q5);
    store::insert_quarantine(&pool_conn, &e5).unwrap();
    drop(pool_conn);

    reconcile_quarantine(&shared).unwrap();
    let conn = pool.get().unwrap();
    let state = |id: &str| store::quarantine_get(&conn, id).unwrap().unwrap().state;
    assert_eq!(state("e1"), "purged");
    assert_eq!(state("e2"), "recovery_required");
    assert_eq!(state("e3"), "restored");
    assert_eq!(state("e4"), "quarantined");
    assert_eq!(state("e5"), "quarantined");
    drop(conn);

    // 6) DB write failure during reconcile must propagate (not silently Ok).
    let orig6 = root.join("six.bin");
    fs::write(&orig6, b"six").unwrap();
    let conn = pool.get().unwrap();
    let e6 = qentry(&root, "e6", "moving", &orig6, &root.join("q-six"));
    store::insert_quarantine(&conn, &e6).unwrap();
    drop(conn);
    let ro_pool = read_only_pool(&db_path);
    let ro_shared = CleanupShared::new(ro_pool, data.clone(), vec![data.clone()]);
    let err = reconcile_quarantine(&ro_shared).unwrap_err();
    assert!(err.message.to_lowercase().contains("readonly") || err.code.len() > 3);
}

// ---------------------------------------------------------------------------
// R7 closure: shared snapshot incremental refresh (plan/commit, single-flight,
// cancel plumbing, version/generation and honest baseline totals)
// ---------------------------------------------------------------------------

mod incremental_refresh_closure {
    use super::*;
    use std::sync::atomic::Ordering;
    use std::sync::Arc;

    use muxlayer_cleanup::disk::{scan_disk_scope, DiskScanOptions};
    use muxlayer_cleanup::scope::ScanScope;
    use muxlayer_cleanup::snapshot::{
        ScanCoverage, SnapshotCollectOptions, SNAPSHOT_MAX_RECORDED_FILES,
    };

    fn build_shared(shared: &Arc<CleanupShared>, root: &Path) {
        let scope = ScanScope::directories(vec![root.to_string_lossy().into_owned()]);
        let resolved = scope_api::resolve_for_shared(shared, &scope).unwrap();
        let roots: Vec<PathBuf> = resolved.roots.iter().map(PathBuf::from).collect();
        let exclusions: Vec<PathBuf> =
            resolved.exclusions.iter().map(PathBuf::from).collect();
        let generation = shared.generation();
        let opts = DiskScanOptions {
            exclusions: exclusions.clone(),
            tree_node_limit: None,
            snapshot: Some(SnapshotCollectOptions {
                min_record_bytes: 256,
                home: Some(shared.home.clone()),
                exclusions,
                scope_kind: "directories".into(),
                scope_label_key: resolved.label_key.clone(),
                scope_fingerprint: resolved.fingerprint.clone(),
                roots_display: resolved.roots_display.clone(),
                volume_ids: resolved.volume_ids.clone(),
                generation,
                record_limit: SNAPSHOT_MAX_RECORDED_FILES,
            }),
            home: Some(shared.home.clone()),
            scope_kind: "directories".into(),
            scope_label_key: resolved.label_key.clone(),
            scope_fingerprint: resolved.fingerprint.clone(),
            volume_ids: resolved.volume_ids.clone(),
            roots_display: resolved.roots_display.clone(),
            volumes_discovered: 1,
            skipped_volumes: Vec::new(),
            root_label: None,
        };
        let out = scan_disk_scope(&roots, &opts, &|| false, &|_| {});
        let snap = out.scan_snapshot.expect("snapshot collected");
        assert!(snap.meta.complete);
        scope_api::store_shared_snapshot(shared, snap, &resolved, generation, None);
    }

    #[test]
    fn incremental_refresh_updates_meta_generation_and_keeps_baseline_totals_explicit() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, data) = setup_home();
        let (shared, _pool, _db) = shared_with_db(&data);
        let shared = Arc::new(shared);
        let root = tmp.path().join("scanroot");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::write(root.join("a.bin"), vec![1u8; 300]).unwrap();
        fs::write(root.join("sub/b.bin"), vec![2u8; 300]).unwrap();
        fs::write(root.join("small.txt"), vec![3u8; 10]).unwrap();
        build_shared(&shared, &root);
        let before = scope_api::snapshot_status(&shared);
        assert!(before.loaded && before.valid);
        assert_eq!(before.record_count, 2);
        let base_meta = before.meta.clone().unwrap();
        assert_eq!(base_meta.version, 1);
        assert_eq!(base_meta.totals_basis, "full_scan");
        let base_generation = shared.generation();

        // Filesystem changes: modify, delete, add file, add directory.
        fs::write(root.join("a.bin"), vec![1u8; 400]).unwrap();
        fs::remove_file(root.join("sub/b.bin")).unwrap();
        fs::write(root.join("c.bin"), vec![4u8; 500]).unwrap();
        fs::create_dir_all(root.join("newdir")).unwrap();
        fs::write(root.join("newdir/d.bin"), vec![5u8; 600]).unwrap();

        let res = scope_api::incremental_refresh_shared(&shared).expect("refresh");
        assert_eq!(res.stats.added_files, 2);
        assert_eq!(res.stats.removed_files, 1);
        assert_eq!(res.stats.updated_files, 1);
        assert_eq!(res.stats.added_dirs, 1);
        assert_eq!(res.meta.version, 2);
        assert_eq!(res.meta.incremental_refresh_count, 1);
        assert_eq!(res.meta.totals_basis, "baseline_after_incremental_refresh");
        assert_eq!(res.meta.recorded_files, 3);
        assert_eq!(res.meta.recorded_logical_bytes, 400 + 500 + 600);
        // Baseline aggregate totals are not recomputed from records.
        assert_eq!(res.meta.files_total, base_meta.files_total);
        assert_eq!(res.meta.total_allocated_bytes, base_meta.total_allocated_bytes);
        assert_eq!(res.meta.total_logical_bytes, base_meta.total_logical_bytes);
        let new_generation = shared.generation();
        assert!(new_generation > base_generation);
        assert_eq!(res.meta.generation, new_generation);

        let after = scope_api::snapshot_status(&shared);
        assert!(after.loaded && after.valid, "status: {:?}", after.invalid_reason);
        assert_eq!(after.record_count, 3);
        assert_eq!(after.meta.unwrap().generation, new_generation);
        assert_eq!(
            after.counters.unwrap().incremental_refresh_count,
            1,
            "refreshed counters propagate to status"
        );

        // Derived large/dupes reuse validates against the refreshed snapshot.
        let scope = ScanScope::directories(vec![root.to_string_lossy().into_owned()]);
        let resolved = scope_api::resolve_for_shared(&shared, &scope).unwrap();
        let reusable = scope_api::reusable_snapshot(
            &shared,
            &resolved,
            new_generation,
            256,
        );
        assert!(reusable.is_ok(), "reusable: {:?}", reusable.err());
    }

    #[test]
    fn incremental_refresh_is_single_flight_and_cancel_is_wired() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, data) = setup_home();
        let (shared, _pool, _db) = shared_with_db(&data);
        let shared = Arc::new(shared);
        let root = tmp.path().join("scanroot");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("a.bin"), vec![1u8; 300]).unwrap();
        build_shared(&shared, &root);

        assert!(!scope_api::cancel_incremental_refresh(&shared));
        // Occupy the single-flight slot exactly as an in-flight refresh would.
        let cancel = shared.scope_refresh.try_begin(Some("test".into()), 0).unwrap();
        assert!(scope_api::cancel_incremental_refresh(&shared));
        assert!(cancel.load(Ordering::SeqCst));
        let err = scope_api::incremental_refresh_shared(&shared).unwrap_err();
        assert_eq!(err.code, "REFRESH_IN_PROGRESS");
        let before = scope_api::snapshot_status(&shared);
        assert_eq!(before.meta.unwrap().version, 1, "rejected refresh mutated nothing");
        shared.scope_refresh.finish("completed", "done", None);
        assert!(!scope_api::cancel_incremental_refresh(&shared));
        // After the slot is released a refresh can run again.
        let ok = scope_api::incremental_refresh_shared(&shared).expect("retry works");
        assert_eq!(ok.meta.version, 2);
    }

    #[test]
    fn refreshed_coverage_overlays_recorded_aggregates_and_preserves_tree_fields() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, data) = setup_home();
        let (shared, _pool, _db) = shared_with_db(&data);
        let shared = Arc::new(shared);
        let root = tmp.path().join("scanroot");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("a.bin"), vec![1u8; 300]).unwrap();
        build_shared(&shared, &root);
        let base = scope_api::snapshot_status(&shared).meta.unwrap();

        let mut cov = ScanCoverage::default();
        cov.scope_fingerprint = base.scope_fingerprint.clone();
        cov.recorded_files = base.recorded_files;
        cov.tree_truncated = true;
        cov.tree_nodes_omitted = 7;
        cov.files_checked = base.files_total;
        cov.total_allocated_bytes = base.total_allocated_bytes;
        cov.totals_basis = "full_scan".to_string();

        let mut refreshed = base.clone();
        refreshed.recorded_files = 9;
        refreshed.recorded_allocated_bytes = 4096;
        refreshed.recorded_logical_bytes = 3000;
        refreshed.totals_basis = "baseline_after_incremental_refresh".to_string();
        refreshed.snapshot_record_truncated = true;
        refreshed.incremental_refresh_count = 2;

        assert!(scope_api::sync_refreshed_coverage(&mut cov, &refreshed));
        assert_eq!(cov.recorded_files, 9);
        assert_eq!(cov.recorded_allocated_bytes, 4096);
        assert_eq!(cov.recorded_logical_bytes, 3000);
        assert_eq!(cov.totals_basis, "baseline_after_incremental_refresh");
        assert!(cov.snapshot_truncated);
        assert_eq!(cov.counters.incremental_refresh_count, 2);
        // Baseline traversal totals and navigation-tree fields are preserved.
        assert_eq!(cov.files_checked, base.files_total);
        assert_eq!(cov.total_allocated_bytes, base.total_allocated_bytes);
        assert!(cov.tree_truncated && cov.tree_nodes_omitted == 7);

        // A snapshot for a different scope must never overwrite the coverage.
        let mut wrong = refreshed.clone();
        wrong.scope_fingerprint = "other-scope".to_string();
        wrong.recorded_files = 99;
        assert!(!scope_api::sync_refreshed_coverage(&mut cov, &wrong));
        assert_eq!(cov.recorded_files, 9);
    }

    #[test]
    fn refresh_cancel_and_generation_cas_while_reader_blocks_commit() {
        let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let (tmp, data) = setup_home();
        let (shared, _pool, _db) = shared_with_db(&data);
        let shared = Arc::new(shared);
        let root = tmp.path().join("scanroot");
        fs::create_dir_all(&root).unwrap();
        fs::write(root.join("a.bin"), vec![1u8; 300]).unwrap();
        fs::write(root.join("small.txt"), vec![1u8; 10]).unwrap();
        build_shared(&shared, &root);
        let base_generation = shared.generation();

        // Hold a long-running reader (e.g. large/dupes hashing) on the
        // snapshot while refresh finishes planning and waits for the write lock.
        let cur = shared
            .scan_snapshot
            .lock()
            .unwrap()
            .clone()
            .expect("shared snapshot");
        let read_guard = cur.snapshot.read().unwrap();
        let shared2 = shared.clone();
        let h = std::thread::spawn(move || scope_api::incremental_refresh_shared(&shared2));
        let mut active = false;
        for _ in 0..200 {
            if shared.scope_refresh.is_running() {
                active = true;
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(active, "refresh slot became active");
        std::thread::sleep(std::time::Duration::from_millis(100));
        // The scan_snapshot mutex must NOT be held while waiting for the write
        // lock, otherwise scope_set/clear_scan_snapshot would stall.
        assert!(
            shared.scan_snapshot.try_lock().is_ok(),
            "scan_snapshot mutex must be free while refresh waits"
        );
        assert_eq!(
            scope_api::snapshot_status(&shared).meta.unwrap().version,
            1
        );
        assert!(scope_api::cancel_incremental_refresh(&shared));
        let err = h.join().unwrap().unwrap_err();
        drop(read_guard);
        assert_eq!(err.code, "REFRESH_CANCELLED");
        let st = scope_api::snapshot_status(&shared);
        assert_eq!(st.meta.unwrap().version, 1, "cancelled refresh mutated nothing");
        assert_eq!(shared.generation(), base_generation);
        // Retry succeeds after cancel.
        let ok = scope_api::incremental_refresh_shared(&shared).expect("retry after cancel");
        assert_eq!(ok.meta.version, 2);

        // Generation changed while planning/blocked: commit must be rejected.
        fs::write(root.join("a.bin"), vec![2u8; 320]).unwrap();
        let cur2 = shared
            .scan_snapshot
            .lock()
            .unwrap()
            .clone()
            .expect("shared snapshot v2");
        let read_guard2 = cur2.snapshot.read().unwrap();
        let shared3 = shared.clone();
        let h2 = std::thread::spawn(move || scope_api::incremental_refresh_shared(&shared3));
        std::thread::sleep(std::time::Duration::from_millis(100));
        // Simulate a cleanup/restore/rule change bumping the global generation
        // without replacing the snapshot object.
        shared.bump_generation();
        drop(read_guard2);
        let err = h2.join().unwrap().unwrap_err();
        assert_eq!(err.code, "PLAN_EXPIRED");
        assert_eq!(
            scope_api::snapshot_status(&shared).meta.unwrap().version,
            2,
            "stale refresh rolled back without commit"
        );
    }
}
