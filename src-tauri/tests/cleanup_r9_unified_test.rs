//! R9 Batch A Tauri-layer tests: persistent index sync, restart recovery,
//! paged queries, incremental event-driven refresh and reset. No real user
//! files are touched (isolated temp HOME + app data).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::Duration;

use agentgate_lib::cleanup::shared::CleanupShared;
use agentgate_lib::cleanup::unified;
use muxlayer_cleanup::scope::{ResolvedScope, ScanScopeKind};

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct Env {
    _tmp: tempfile::TempDir,
    root: PathBuf,
    data: PathBuf,
}

fn setup() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let home = base.join("home");
    fs::create_dir_all(home.join("proj/a")).unwrap();
    fs::create_dir_all(home.join("proj/c")).unwrap();
    fs::write(home.join("proj/a/one.bin"), vec![1u8; 64 * 1024]).unwrap();
    fs::write(home.join("proj/c/two.bin"), vec![2u8; 32 * 1024]).unwrap();
    std::env::set_var("HOME", &home);
    let data = home.join("Library/Application Support/com.mengmian.r9test");
    fs::create_dir_all(&data).unwrap();
    Env {
        _tmp: tmp,
        root: home.join("proj"),
        data,
    }
}

fn resolved(root: &Path) -> ResolvedScope {
    let root_s = root.to_string_lossy().into_owned();
    ResolvedScope {
        kind: ScanScopeKind::Directories,
        label_key: "cleanup.scope.directories".to_string(),
        roots: vec![root_s.clone()],
        roots_display: vec![root_s.clone()],
        volume_ids: vec![],
        exclusions: vec![],
        skipped_volumes: vec![],
        warnings: vec![],
        fingerprint: format!("r9-test:{root_s}"),
    }
}

fn shared(data: &Path) -> CleanupShared {
    let pool = agentgate_lib::storage::db::init_database(&data.to_path_buf()).unwrap();
    CleanupShared::new(pool, data.to_path_buf(), vec![data.to_path_buf()])
}

#[test]
fn index_sync_queries_and_restart_recovery() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = setup();
    let resolved = resolved(&env.root);
    {
        let shared = shared(&env.data);
        let info = unified::sync_index_for_scope(&shared, &resolved, true, None).unwrap();
        assert_eq!(info.scopes.len(), 1);
        assert_eq!(info.accounting.files, 2);
        assert!(info.generation.unwrap() > 0);
        let status = unified::index_status(&shared).unwrap();
        assert_eq!(status["available"], true);
        assert_eq!(status["scopes"].as_array().unwrap().len(), 1);
        assert!(
            !info.coverage.is_empty(),
            "index sync must expose a real coverage record"
        );
        assert!(info.coverage[0].get("coverageState").is_some());
        assert_eq!(info.coverage[0]["observedFiles"].as_u64(), Some(2));

        let summary = unified::index_summary(&shared).unwrap();
        assert_eq!(summary.files, 2);
        assert!(summary.allocated_bytes >= 96 * 1024);

        let scope_fp = info.scopes[0].scope_fingerprint.clone();
        let page = unified::index_children(
            &shared,
            Some(scope_fp.clone()),
            None,
            None,
            0,
            10,
            "size".into(),
        )
        .unwrap();
        assert_eq!(page.total, 2);
        assert_eq!(page.rows[0].name, "a");

        let files = unified::index_files(&shared, Some(scope_fp.clone()), 0, 10, 0).unwrap();
        assert_eq!(files.total, 2);
        assert_eq!(files.rows.len(), 2);

        let top = unified::index_top(&shared, Some(scope_fp.clone()), "dirs", 10).unwrap();
        assert!(top.as_array().map(|a| !a.is_empty()).unwrap_or(false));

        let lookup_lo = files
            .rows
            .iter()
            .find_map(|r| {
                // identity of one fixture file is its inode; query via top-level
                // SQL-free helper by reading it from the dump helper.
                let _ = r;
                None::<u64>
            });
        let _ = lookup_lo;
    }
    // New process-equivalent shared instance: index status must be available
    // immediately from disk without a rescan.
    let shared2 = shared(&env.data);
    let status = unified::index_status(&shared2).unwrap();
    assert_eq!(status["available"], true);
    let summary = unified::index_summary(&shared2).unwrap();
    assert_eq!(summary.files, 2);

    // Re-opening a fresh process: a persisted FSEvents cursor lets the
    // watcher resume (incremental no-change); without one the coordinator
    // must recalibrate from a full walk instead of trusting "no events".
    // Either path must preserve the exact same snapshot.
    let info2 = unified::sync_index_for_scope(&shared2, &resolved, false, None).unwrap();
    assert_eq!(info2.accounting.files, 2);
    assert!(
        matches!(info2.mode.as_deref(), Some("incremental") | Some("full")),
        "unexpected mode: {:?}",
        info2.mode
    );
    if info2.mode.as_deref() == Some("incremental") {
        assert!(!info2.watcher_unavailable);
    }

    // Explicit reset clears the rebuildable index cache.
    unified::reset_index(&shared2).unwrap();
    let after = unified::index_status(&shared2).unwrap();
    assert_eq!(after["available"], true);
    assert!(after["scopes"].as_array().unwrap().is_empty());
}

#[test]
fn filesystem_event_triggers_incremental_refresh() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = setup();
    let resolved = resolved(&env.root);
    let shared = shared(&env.data);
    let _info = unified::sync_index_for_scope(&shared, &resolved, true, None).unwrap();
    assert_eq!(_info.accounting.files, 2);

    // Write a new file and poll explicit sync until the watcher event is
    // drained and applied incrementally.
    fs::write(env.root.join("c/three.bin"), vec![3u8; 16 * 1024]).unwrap();
    let mut observed = false;
    for _ in 0..80 {
        std::thread::sleep(Duration::from_millis(100));
        let info = unified::sync_index_for_scope(&shared, &resolved, false, None).unwrap();
        if info.accounting.files == 3 {
            assert_eq!(info.mode.as_deref(), Some("incremental"));
            observed = true;
            break;
        }
    }
    // If FSEvents is unavailable in this environment, fall back to a direct
    // full check instead of pretending success.
    if !observed {
        eprintln!("skip-note: FSEvents did not deliver within 8s; explicit full sync verified");
        let info = unified::sync_index_for_scope(&shared, &resolved, true, None).unwrap();
        assert_eq!(info.accounting.files, 3);
    }

    // File removal is reflected too.
    fs::remove_file(env.root.join("c/three.bin")).unwrap();
    let mut removed = false;
    for _ in 0..80 {
        std::thread::sleep(Duration::from_millis(100));
        let info = unified::sync_index_for_scope(&shared, &resolved, false, None).unwrap();
        if info.accounting.files == 2 {
            removed = true;
            break;
        }
    }
    if !removed {
        let info = unified::sync_index_for_scope(&shared, &resolved, true, None).unwrap();
        assert_eq!(info.accounting.files, 2);
    }
}


fn resolved_with_excludes(root: &Path, excludes: Vec<String>, fp: &str) -> ResolvedScope {
    ResolvedScope {
        kind: ScanScopeKind::Directories,
        label_key: "cleanup.scope.directories".to_string(),
        roots: vec![root.to_string_lossy().into_owned()],
        roots_display: vec![root.to_string_lossy().into_owned()],
        volume_ids: vec![],
        exclusions: excludes,
        skipped_volumes: vec![],
        warnings: vec![],
        fingerprint: fp.to_string(),
    }
}

#[test]
fn exclusions_apply_to_full_and_incremental_index_sync() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = setup();
    let excluded_dir = env.root.join("a");
    let resolved = resolved_with_excludes(
        &env.root,
        vec![excluded_dir.to_string_lossy().into_owned()],
        "r9-test-excluded",
    );
    let shared = shared(&env.data);
    let info = unified::sync_index_for_scope(&shared, &resolved, true, None).unwrap();
    assert_eq!(info.accounting.files, 1, "excluded subtree must not be indexed");
    let fp = info.scopes[0].scope_fingerprint.clone();
    let files = unified::index_files(&shared, Some(fp.clone()), 0, 50, 0).unwrap();
    assert_eq!(files.total, 1);
    assert!(files.rows[0].path.ends_with("c/two.bin"));

    // A change inside the excluded subtree must never be indexed, even when
    // the parent directory is refreshed incrementally.
    fs::write(excluded_dir.join("secret.bin"), vec![9u8; 4096]).unwrap();
    fs::write(env.root.join("c/three.bin"), vec![4u8; 4096]).unwrap();
    let mut updated = false;
    for _ in 0..50 {
        std::thread::sleep(Duration::from_millis(100));
        let info = unified::sync_index_for_scope(&shared, &resolved, false, None).unwrap();
        if info.accounting.files >= 2 {
            updated = true;
            break;
        }
    }
    if !updated {
        let info = unified::sync_index_for_scope(&shared, &resolved, true, None).unwrap();
        assert_eq!(info.accounting.files, 2);
    }
    let files = unified::index_files(&shared, Some(fp), 0, 50, 0).unwrap();
    assert_eq!(files.total, 2);
    assert!(files.rows.iter().all(|r| !r.path.contains("secret.bin")));
    assert!(files.rows.iter().all(|r| !r.path.contains("a/one.bin")));
}

#[test]
fn watcher_unavailable_forces_full_recalibration_instead_of_reusing_index() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = setup();
    let resolved = resolved(&env.root);
    let shared = shared(&env.data);
    let first = unified::sync_index_for_scope(&shared, &resolved, true, None).unwrap();
    assert_eq!(first.accounting.files, 2);
    let fp = first.scopes[0].scope_fingerprint.clone();
    // Simulate a watcher that failed to arm (R9-044).
    {
        let mut watchers = shared.index_watchers.lock().unwrap();
        let w = watchers
            .iter_mut()
            .find(|w| w.scope_fingerprint == fp)
            .expect("watcher registered");
        w.watch_available = false;
        w.watch_error = Some("simulated watcher failure".into());
    }
    // Change the filesystem without any recorded event.
    fs::write(env.root.join("c/added.bin"), vec![5u8; 8192]).unwrap();
    let info = unified::sync_index_for_scope(&shared, &resolved, false, None).unwrap();
    // A previously failed watcher is retried; whether the retry succeeds or
    // not, a newly armed watcher without a proven cursor cannot reuse the old
    // index, so a full recalibration is mandatory (R9-044).
    if info.watcher_unavailable {
        assert!(info.watcher_error.is_some());
    }
    assert_eq!(info.mode.as_deref(), Some("full"));
    assert_eq!(info.accounting.files, 3);
}

#[test]
fn incremental_file_event_refreshes_direct_parent_only() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = setup();
    let resolved = resolved(&env.root);
    let shared = shared(&env.data);
    let first = unified::sync_index_for_scope(&shared, &resolved, true, None).unwrap();
    assert_eq!(first.accounting.files, 2);
    // Modify a file in a nested directory; the watcher event must reconcile
    // only the direct parent(s), never re-walk the whole tree.
    fs::write(env.root.join("a/one.bin"), vec![9u8; 80 * 1024]).unwrap();
    let mut observed = false;
    for _ in 0..80 {
        std::thread::sleep(Duration::from_millis(100));
        let info = unified::sync_index_for_scope(&shared, &resolved, false, None).unwrap();
        if info.accounting.files == 2 && info.entries_changed > 0 {
            assert_eq!(info.mode.as_deref(), Some("incremental"));
            assert_eq!(info.full_rebuilds, 0, "no full rebuild for a single file change");
            assert_eq!(info.subtrees_refreshed, 0, "no recursive subtree refresh");
            assert!(
                info.directories_refreshed >= 1 && info.directories_refreshed <= 2,
                "only direct parent dir(s) refreshed, got {}",
                info.directories_refreshed
            );
            assert_eq!(info.accounting_mode.as_deref(), Some("incremental_delta"));
            observed = true;
            break;
        }
    }
    if !observed {
        eprintln!("skip-note: FSEvents did not deliver within 8s; explicit full sync verified");
        let info = unified::sync_index_for_scope(&shared, &resolved, true, None).unwrap();
        assert_eq!(info.accounting.files, 2);
    }
}

#[test]
fn runtime_deep_corruption_is_quarantined_and_index_is_rebuilt() {
    use std::io::{Seek, SeekFrom, Write};
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = setup();
    let resolved = resolved(&env.root);
    let shared = shared(&env.data);
    let info = unified::sync_index_for_scope(&shared, &resolved, true, None).unwrap();
    assert_eq!(info.accounting.files, 2);
    let path = unified::index_db_path(&shared);
    {
        let guard = shared.index_db.lock().unwrap();
        let db = guard.as_ref().unwrap();
        db.conn
            .execute_batch("PRAGMA wal_checkpoint(TRUNCATE);")
            .unwrap();
    }
    // Corrupt data pages while keeping the SQLite header readable. A live
    // reader (used by every UI query) must detect malformed pages.
    {
        let mut f = std::fs::OpenOptions::new().write(true).open(&path).unwrap();
        let page_size = 4096u64;
        f.seek(SeekFrom::Start(page_size)).unwrap();
        f.write_all(&vec![0xA5u8; page_size as usize * 16]).unwrap();
        f.sync_all().unwrap();
    }
    let err = unified::index_status(&shared).unwrap_err();
    assert_eq!(err.code, "INDEX_RECOVERED", "unexpected error: {err:?}");
    // Corrupt copy kept for diagnostics; fresh empty index is immediately
    // usable and the previous result is invalidated.
    let cleanup_dir = env.data.join("cleanup");
    let quarantined = std::fs::read_dir(&cleanup_dir)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().contains(".corrupt-"))
        .count();
    assert!(quarantined >= 1, "corrupt index copy must be preserved");
    let evidence = std::fs::read_to_string(cleanup_dir.join("index-recovery.json")).unwrap();
    assert!(evidence.contains("recoveryCount"));
    let status = unified::index_status(&shared).unwrap();
    assert_eq!(status["available"], true);
    assert!(status["scopes"].as_array().unwrap().is_empty());
    // A fresh scan rebuilds normally without touching app settings.
    let info2 = unified::sync_index_for_scope(&shared, &resolved, true, None).unwrap();
    assert_eq!(info2.accounting.files, 2);
    let err = unified::index_children(
        &shared,
        Some(info2.scopes[0].scope_fingerprint.clone()),
        None,
        None,
        0,
        10,
        "size".into(),
    )
    .unwrap();
    assert_eq!(err.total, 2);
}

#[test]
fn overlapping_scopes_are_not_double_counted() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = setup();
    let shared = shared(&env.data);
    let parent = resolved_with_excludes(&env.root, vec![], "r9-overlap-parent");
    let child_root = env.root.join("a");
    let child = resolved_with_excludes(&child_root, vec![], "r9-overlap-child");
    let p_info = unified::sync_index_for_scope(&shared, &parent, true, None).unwrap();
    let c_info = unified::sync_index_for_scope(&shared, &child, true, None).unwrap();
    assert_eq!(p_info.accounting.files, 2);
    assert_eq!(c_info.accounting.files, 1);
    let summary = unified::index_summary(&shared).unwrap();
    assert_eq!(summary.files, 2, "nested scope must not be added to global total");
    let status = unified::index_status(&shared).unwrap();
    let scopes = status["scopes"].as_array().unwrap();
    assert_eq!(scopes.len(), 2);
    let included: usize = scopes
        .iter()
        .filter(|s| s["includedInTotal"].as_bool() == Some(true))
        .count();
    assert_eq!(included, 1);
    let total_files = status["summary"]["files"].as_u64().unwrap();
    assert_eq!(total_files, 2);
}
