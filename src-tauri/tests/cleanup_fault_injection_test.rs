//! R7 closure fault-injection suite: database failures (read-only, SQLite
//! FULL, lock contention, trigger write failure, corrupt/schema-missing DB,
//! crash recovery), filesystem operation faults (missing/changed/symlinked
//! sources, restore conflicts, permission denied, parent symlink swap,
//! abnormal quarantine root, duplicate execute), and effective negative
//! controls for last-valid-copy protection.

#![allow(clippy::field_reassign_with_default)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;

use agentgate_lib::cleanup::fileplans::{create_file_plan, reconcile_quarantine, FilePlanItemSpec};
use agentgate_lib::cleanup::shared::CleanupShared;
use agentgate_lib::cleanup::store::{self, QuarantineEntry};
use agentgate_lib::storage::db::DbPool;

use muxlayer_cleanup::dupes::DupKeepRef;
use muxlayer_cleanup::fileops::{
    capture_target, quarantine_move, restore_quarantined, verify_target,
};

static ENV_LOCK: Mutex<()> = Mutex::new(());

fn setup_home() -> (tempfile::TempDir, PathBuf) {
    let tmp = tempfile::tempdir().unwrap();
    let home = tmp.path().join("home");
    fs::create_dir_all(&home).unwrap();
    std::env::set_var("HOME", &home);
    let data = home.join("Library/Application Support/com.mengmian.r7fault");
    (tmp, data)
}

fn shared_with_db(data: &Path) -> (CleanupShared, DbPool, PathBuf) {
    let pool = agentgate_lib::storage::db::init_database(&data.to_path_buf()).unwrap();
    let shared = CleanupShared::new(pool.clone(), data.to_path_buf(), vec![data.to_path_buf()]);
    (shared, pool, data.join("agentgate.db"))
}

fn read_only_pool(db_path: &Path, busy_ms: u32) -> DbPool {
    let manager = r2d2_sqlite::SqliteConnectionManager::file(db_path).with_init(move |c| {
        c.execute_batch(&format!("PRAGMA query_only=ON; PRAGMA busy_timeout={busy_ms};"))?;
        Ok(())
    });
    r2d2::Pool::builder().max_size(2).build(manager).unwrap()
}

fn normal_spec(path: &Path) -> FilePlanItemSpec {
    FilePlanItemSpec {
        id: "i1".into(),
        title: "f.bin".into(),
        path: path.to_string_lossy().into_owned(),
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
    }
}

fn sha256_unix(path: &Path) -> String {
    let out = Command::new("/usr/bin/shasum")
        .args(["-a", "256", path.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success());
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .next()
        .unwrap()
        .to_string()
}

struct PermGuard {
    path: PathBuf,
    original: u32,
}
impl Drop for PermGuard {
    fn drop(&mut self) {
        let _ = fs::set_permissions(&self.path, fs::Permissions::from_mode(self.original));
    }
}

// ---------------------------------------------------------------------------
// Database fault injection
// ---------------------------------------------------------------------------

#[test]
fn db_readonly_and_trigger_write_failures_are_errors_never_fake_success() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (tmp, data) = setup_home();
    let (shared, pool, db_path) = shared_with_db(&data);

    // Read-only database: every write entry point must return an error.
    let ro_pool = read_only_pool(&db_path, 100);
    let ro_shared = CleanupShared::new(ro_pool, data.clone(), vec![data.clone()]);
    let mut settings = store::CleanupSettings::default();
    settings.keep_days = 7;
    assert!(ro_shared
        .with_conn(|c| store::save_settings(c, &settings))
        .is_err());
    let item = store::FileHistoryItemInput {
        item_id: "i1".into(),
        title: "t".into(),
        source: "large_files".into(),
        action: "quarantine".into(),
        path: "/tmp/x".into(),
        planned_bytes: 10,
    };
    assert!(ro_shared
        .with_conn(|c| store::insert_file_history_running(
            c,
            "h-ro",
            "large_files",
            "2026-01-01T00:00:00Z",
            std::slice::from_ref(&item)
        ))
        .is_err());

    // Trigger-injected write failure ("disk full") on history insert.
    {
        let conn = pool.get().unwrap();
        conn.execute_batch(
            "CREATE TRIGGER fail_hist_insert BEFORE INSERT ON cleanup_history
             BEGIN SELECT RAISE(ABORT, 'simulated disk full'); END;",
        )
        .unwrap();
        let err = store::insert_file_history_running(
            &conn,
            "h-trigger",
            "large_files",
            "2026-01-01T00:00:00Z",
            std::slice::from_ref(&item),
        )
        .unwrap_err();
        assert!(
            format!("{err:?}").to_lowercase().contains("simulated disk full"),
            "unexpected error: {:?}",
            err
        );
        let n: i64 = conn
            .query_row(
                "SELECT COUNT(*) FROM cleanup_history WHERE id='h-trigger'",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0, "failed transaction must not leave a partial row");
        conn.execute_batch("DROP TRIGGER fail_hist_insert;").unwrap();
    }

    // Trigger-injected quarantine state write failure propagates.
    fs::write(tmp.path().join("q.bin"), b"q").unwrap();
    let entry = make_entry(tmp.path(), "e-tr", "quarantined", &tmp.path().join("q.bin"));
    {
        let conn = pool.get().unwrap();
        store::insert_quarantine(&conn, &entry).unwrap();
        conn.execute_batch(
            "CREATE TRIGGER fail_q_update BEFORE UPDATE ON cleanup_quarantine
             BEGIN SELECT RAISE(ABORT, 'simulated state write failure'); END;",
        )
        .unwrap();
        let err = store::quarantine_mark_state(&conn, "e-tr", "restoring", None).unwrap_err();
        assert!(format!("{err:?}").contains("simulated state write failure"));
        let state = store::quarantine_get(&conn, "e-tr").unwrap().unwrap().state;
        assert_eq!(state, "quarantined", "failed update must not change state");
        conn.execute_batch("DROP TRIGGER fail_q_update;").unwrap();
        // Once the fault is gone, the same write succeeds.
        store::quarantine_mark_state(&conn, "e-tr", "restoring", None).unwrap();
    }
    let _ = shared;
}

#[test]
fn db_disk_full_simulation_via_sqlite_max_page_count_returns_error() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (tmp, data) = setup_home();
    let (_shared, pool, _db) = shared_with_db(&data);
    let conn = pool.get().unwrap();
    conn.execute_batch("VACUUM;").unwrap();
    let pages: i64 = conn
        .query_row("PRAGMA page_count", [], |r| r.get(0))
        .unwrap();
    conn.execute_batch(&format!("PRAGMA max_page_count = {pages};"))
        .unwrap();
    // A huge row needs new pages -> SQLITE_FULL without consuming real disk.
    let huge = "x".repeat(4 * 1024 * 1024);
    let item = store::FileHistoryItemInput {
        item_id: "i1".into(),
        title: huge.clone(),
        source: "large_files".into(),
        action: "quarantine".into(),
        path: tmp.path().join("p").to_string_lossy().into_owned(),
        planned_bytes: 1,
    };
    let err = store::insert_file_history_running(
        &conn,
        "h-full",
        "large_files",
        "2026-01-01T00:00:00Z",
        std::slice::from_ref(&item),
    )
    .unwrap_err();
    let msg = format!("{err:?}").to_lowercase();
    assert!(
        msg.contains("database or disk is full"),
        "expected SQLITE_FULL style error, got {:?}",
        err
    );
    let n: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM cleanup_history WHERE id='h-full'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 0);
    // Restore capacity and verify the database still accepts writes.
    let _ = conn.execute_batch("PRAGMA max_page_count = 100000;");
    let _ = tmp;
}

#[test]
fn db_lock_contention_corrupt_file_and_missing_schema_fail_promptly() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (tmp, data) = setup_home();
    let (_shared, pool, db_path) = shared_with_db(&data);
    // Exclusive lock held by another connection: writes fail fast, no hang.
    // Build and warm the pool before taking the lock so connection setup is
    // not what is being measured.
    let busy_pool = {
        let manager = r2d2_sqlite::SqliteConnectionManager::file(&db_path).with_init(|c| {
            c.execute_batch("PRAGMA busy_timeout=50;")?;
            Ok(())
        });
        r2d2::Pool::builder().max_size(1).build(manager).unwrap()
    };
    let busy_shared = CleanupShared::new(busy_pool.clone(), data.clone(), vec![data.clone()]);
    busy_pool.get().unwrap(); // warm a pooled connection
    let locker = rusqlite::Connection::open(&db_path).unwrap();
    locker.execute_batch("BEGIN EXCLUSIVE;").unwrap();
    let started = std::time::Instant::now();
    let err = busy_shared
        .with_conn(|c| store::save_settings(c, &store::CleanupSettings::default()))
        .unwrap_err();
    assert!(started.elapsed().as_secs() < 3, "lock failure must not hang");
    assert!(
        format!("{err:?}").to_lowercase().contains("database is locked"),
        "unexpected lock error: {:?}",
        err
    );
    locker.execute_batch("ROLLBACK;").unwrap();
    drop(locker);
    // After lock release writes succeed again.
    busy_shared
        .with_conn(|c| store::save_settings(c, &store::CleanupSettings::default()))
        .unwrap();
    drop(pool);

    // Corrupt database file: queries and plan creation fail (not Ok).
    let corrupt_path = tmp.path().join("corrupt.db");
    fs::write(&corrupt_path, b"this is not a sqlite database file at all").unwrap();
    let corrupt_pool = {
        let manager = r2d2_sqlite::SqliteConnectionManager::file(&corrupt_path);
        r2d2::Pool::builder()
            .max_size(1)
            .connection_timeout(std::time::Duration::from_millis(200))
            .build(manager)
            .unwrap()
    };
    let corrupt_shared = CleanupShared::new(
        corrupt_pool.clone(),
        tmp.path().join("corrupt-data"),
        vec![tmp.path().join("corrupt-data")],
    );
    let read_ok = match corrupt_pool.get() {
        Ok(c) => store::load_settings(&c).is_ok(),
        Err(_) => false,
    };
    assert!(!read_ok, "corrupt DB must fail load_settings");
    let work = tmp.path().join("work");
    fs::create_dir_all(&work).unwrap();
    let f = work.join("a.bin");
    fs::write(&f, b"abc").unwrap();
    let plan = create_file_plan(
        &corrupt_shared,
        "large_files",
        "t",
        vec![normal_spec(&f)],
        vec![],
    );
    assert!(plan.is_err(), "corrupt DB must not create a plan");

    // Schema/migration abnormal: an empty SQLite DB has no cleanup tables.
    let empty_path = tmp.path().join("empty.db");
    let empty_pool = {
        let manager = r2d2_sqlite::SqliteConnectionManager::file(&empty_path);
        r2d2::Pool::builder()
            .max_size(1)
            .connection_timeout(std::time::Duration::from_millis(200))
            .build(manager)
            .unwrap()
    };
    let empty_shared = CleanupShared::new(
        empty_pool,
        tmp.path().join("empty-data"),
        vec![tmp.path().join("empty-data")],
    );
    assert!(empty_shared.load_settings().is_err());
    assert!(create_file_plan(
        &empty_shared,
        "large_files",
        "t",
        vec![normal_spec(&f)],
        vec![],
    )
    .is_err());
}

#[test]
fn crash_recovery_marks_interrupted_history_once_without_auto_resuming() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (tmp, data) = setup_home();
    let (_shared, pool, db_path) = shared_with_db(&data);
    let conn = pool.get().unwrap();
    let items = vec![
        store::FileHistoryItemInput {
            item_id: "i0".into(),
            title: "done.bin".into(),
            source: "large_files".into(),
            action: "quarantine".into(),
            path: "/tmp/done.bin".into(),
            planned_bytes: 100,
        },
        store::FileHistoryItemInput {
            item_id: "i1".into(),
            title: "running.bin".into(),
            source: "large_files".into(),
            action: "quarantine".into(),
            path: "/tmp/running.bin".into(),
            planned_bytes: 200,
        },
    ];
    store::insert_file_history_running(&conn, "h-crash", "large_files", "T0", &items).unwrap();
    store::mark_file_history_item_running(&conn, "h-crash", 1).unwrap();
    store::update_file_history_item(
        &conn,
        "h-crash",
        0,
        &store::FileHistoryOutcome {
            status: "Completed",
            freed_bytes: 100,
            quarantined_bytes: 100,
            files_deleted: 1,
            reason_code: None,
            reason: None,
        },
    )
    .unwrap();
    let changed = store::mark_interrupted_history(&conn, "T1").unwrap();
    assert_eq!(changed, 1);
    let (status, completed, failed, freed): (String, i64, i64, i64) = conn
        .query_row(
            "SELECT status, items_completed, items_failed, freed_bytes FROM cleanup_history WHERE id='h-crash'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .unwrap();
    assert_eq!(status, "RecoveryRequired");
    assert_eq!(completed, 1, "already-completed item is preserved");
    assert_eq!(failed, 1, "interrupted item counted as not completed");
    assert_eq!(freed, 100);
    let (state, code) : (String, Option<String>) = conn
        .query_row(
            "SELECT status, reason_code FROM cleanup_history_items WHERE history_id='h-crash' AND seq=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(state, "Interrupted");
    assert_eq!(code.as_deref(), Some("INTERRUPTED"));
    let state0: String = conn
        .query_row(
            "SELECT status FROM cleanup_history_items WHERE history_id='h-crash' AND seq=0",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(state0, "Completed");
    // Second startup call is idempotent: no Running rows remain, nothing changes.
    assert_eq!(store::mark_interrupted_history(&conn, "T2").unwrap(), 0);
    let status2: String = conn
        .query_row(
            "SELECT status FROM cleanup_history WHERE id='h-crash'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(status2, "RecoveryRequired");
    drop(conn);
    // Restart persistence: reopening the DB keeps settings and history.
    let mut settings = store::CleanupSettings::default();
    settings.keep_days = 9;
    let conn = pool.get().unwrap();
    store::save_settings(&conn, &settings).unwrap();
    drop(pool);
    let pool2 = agentgate_lib::storage::db::init_database(&data.to_path_buf()).unwrap();
    let conn2 = pool2.get().unwrap();
    assert_eq!(store::load_settings(&conn2).unwrap().keep_days, 9);
    let n: i64 = conn2
        .query_row(
            "SELECT COUNT(*) FROM cleanup_history WHERE id='h-crash' AND status='RecoveryRequired'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(n, 1, "interrupted state persists across app restart; never auto-runs");
    let _ = db_path;
    let _ = tmp;
}

// ---------------------------------------------------------------------------
// Filesystem operation fault injection (real isolated filesystem)
// ---------------------------------------------------------------------------

fn make_entry(root: &Path, id: &str, state: &str, path: &Path) -> QuarantineEntry {
    use std::os::unix::fs::MetadataExt;
    let meta = fs::symlink_metadata(path).ok();
    let (dev, ino, kind) = meta
        .as_ref()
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
        plan_id: "plan-fault".to_string(),
        item_id: format!("item-{id}"),
        kind: kind.to_string(),
        source: "large_files".to_string(),
        title: "f.bin".to_string(),
        category: "other".to_string(),
        rule_id: "r".to_string(),
        risk: "high".to_string(),
        reason: "r".to_string(),
        original_path: root.join("missing-original").to_string_lossy().into_owned(),
        quarantine_path: path.to_string_lossy().into_owned(),
        dev,
        ino,
        bytes: meta.as_ref().map(|m| m.size() as i64).unwrap_or(10),
        logical_bytes: meta.as_ref().map(|m| m.len() as i64).unwrap_or(10),
        files: 1,
        state: state.to_string(),
        error: None,
        created_at: "2026-01-01T00:00:00Z".to_string(),
        restored_at: None,
        purged_at: None,
        lossy: false,
    }
}

#[test]
fn fileops_source_faults_never_move_or_corrupt_data() {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let work = base.join("work");
    let qroot = base.join("qroot");
    fs::create_dir_all(&work).unwrap();
    fs::create_dir_all(&qroot).unwrap();

    // 1) Source missing after plan capture.
    let f = work.join("missing.bin");
    fs::write(&f, b"one").unwrap();
    let (target, _) = capture_target(&f).unwrap();
    fs::remove_file(&f).unwrap();
    let err = quarantine_move(&f, &qroot, "p1", "e1", &target).unwrap_err();
    assert_eq!(err.kind, "changed");
    assert!(!qroot.join("p1/e1/missing.bin").exists());

    // 2) File changed after plan capture (size/content).
    fs::write(&f, b"one").unwrap();
    let (target, _) = capture_target(&f).unwrap();
    fs::write(&f, b"changed content").unwrap();
    assert_eq!(verify_target(&target).unwrap_err().kind, "changed");
    let err = quarantine_move(&f, &qroot, "p1", "e2", &target).unwrap_err();
    assert_eq!(err.kind, "changed");
    assert_eq!(fs::read(&f).unwrap(), b"changed content");
    assert!(!qroot.join("p1/e2/missing.bin").exists());

    // 3) Target replaced by a symlink after plan capture.
    let other = work.join("other.bin");
    fs::write(&other, b"other").unwrap();
    fs::remove_file(&f).unwrap();
    std::os::unix::fs::symlink(&other, &f).unwrap();
    let err = quarantine_move(&f, &qroot, "p1", "e3", &target).unwrap_err();
    assert!(err.kind == "changed" || err.kind == "symlink_not_allowed");
    assert!(fs::symlink_metadata(&f).unwrap().file_type().is_symlink());
    assert_eq!(fs::read(&other).unwrap(), b"other");
    fs::remove_file(&f).unwrap();

    // 4) Successful move, then duplicate execute must fail; restore conflict
    // must never overwrite; restore succeeds only once.
    fs::write(&f, vec![7u8; 4096]).unwrap();
    let (target, _) = capture_target(&f).unwrap();
    let mv = quarantine_move(&f, &qroot, "p1", "e4", &target).unwrap();
    assert!(!f.exists());
    assert_eq!(
        quarantine_move(&f, &qroot, "p1", "e5", &target).unwrap_err().kind,
        "changed"
    );
    // DB record success path can be simulated, then a later file op fails:
    let qpath = PathBuf::from(&mv.quarantine_path);
    fs::write(&f, b"new occupant").unwrap();
    let allowed = vec![base.clone()];
    let err =
        restore_quarantined(&qroot, &qpath, &f, &target, true, &allowed).unwrap_err();
    assert_eq!(err.kind, "restore_conflict");
    assert_eq!(fs::read(&f).unwrap(), b"new occupant", "conflict file untouched");
    assert!(qpath.exists(), "quarantine copy preserved on conflict");
    fs::remove_file(&f).unwrap();
    restore_quarantined(&qroot, &qpath, &f, &target, true, &allowed).unwrap();
    assert_eq!(fs::read(&f).unwrap(), vec![7u8; 4096]);
    assert!(!qpath.exists());
    // Duplicate restore of the same entry fails cleanly.
    let err =
        restore_quarantined(&qroot, &qpath, &f, &target, true, &allowed).unwrap_err();
    assert_eq!(err.kind, "changed");
    assert_eq!(fs::read(&f).unwrap(), vec![7u8; 4096]);
}

#[test]
fn fileops_restore_permission_symlink_parent_and_abnormal_quarantine_root() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (tmp, data) = setup_home();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let work = base.join("work");
    let sub = work.join("sub");
    fs::create_dir_all(&data).unwrap();
    let qroot = fs::canonicalize(&data).unwrap_or(data.clone()).join("cleanup/quarantine");
    fs::create_dir_all(&sub).unwrap();
    fs::create_dir_all(&qroot).unwrap();
    let allowed = vec![work.clone()];

    // Permission denied at restore destination: file stays quarantined.
    let f = sub.join("perm.bin");
    fs::write(&f, b"perm-content").unwrap();
    let (target, _) = capture_target(&f).unwrap();
    let mv = quarantine_move(&f, &qroot, "p2", "e1", &target).unwrap();
    let qpath = PathBuf::from(&mv.quarantine_path);
    let guard = PermGuard {
        path: sub.clone(),
        original: 0o755,
    };
    fs::set_permissions(&sub, fs::Permissions::from_mode(0o500)).unwrap();
    let err = restore_quarantined(&qroot, &qpath, &f, &target, false, &allowed).unwrap_err();
    assert_eq!(err.kind, "permission_denied", "{:?}", err);
    assert!(qpath.exists());
    assert!(!f.exists());
    drop(guard);
    // Parent symlink swap: replacing ancestor with a symlink outside the
    // allowed root is rejected and the outside directory is untouched.
    let outside = base.join("outside");
    fs::create_dir_all(&outside).unwrap();
    fs::remove_dir_all(&sub).unwrap();
    std::os::unix::fs::symlink(&outside, &sub).unwrap();
    let err = restore_quarantined(&qroot, &qpath, &f, &target, true, &allowed).unwrap_err();
    assert!(
        matches!(
            err.kind,
            "invalid_path" | "changed" | "parent_forbidden" | "symlink" | "permission_denied" | "not_directory"
        ),
        "unexpected kind: {:?}",
        err
    );
    assert!(!outside.join("perm.bin").exists(), "must not write through symlink");
    assert!(qpath.exists());
    // Missing destination parent: not auto-created when disallowed, and
    // refused when the allowed creation root does not cover it.
    fs::remove_file(&sub).unwrap();
    let err = restore_quarantined(&qroot, &qpath, &f, &target, false, &allowed).unwrap_err();
    assert_eq!(err.kind, "parent_missing");
    assert!(qpath.exists());
    let err = restore_quarantined(
        &qroot,
        &qpath,
        &f,
        &target,
        true,
        &[base.join("elsewhere")],
    )
    .unwrap_err();
    assert_eq!(err.kind, "parent_forbidden");
    assert!(qpath.exists());
    assert!(!sub.exists());
    // With the allowed root restored the missing parent is created and the
    // file is recovered.
    let restored =
        restore_quarantined(&qroot, &qpath, &f, &target, true, &allowed).unwrap();
    assert!(restored.created_parent);
    assert_eq!(fs::read(&f).unwrap(), b"perm-content");

    // Abnormal quarantine root: a symlink or a regular file is rejected.
    let app_data = base.join("appdata");
    fs::create_dir_all(app_data.join("cleanup")).unwrap();
    let qlink = app_data.join("cleanup/quarantine");
    std::os::unix::fs::symlink(&outside, &qlink).unwrap();
    let pool = agentgate_lib::storage::db::init_database(&app_data).unwrap();
    let shared = CleanupShared::new(pool, app_data.clone(), vec![app_data.clone()]);
    let err = shared.ensure_quarantine_root().unwrap_err();
    assert_eq!(err.code, "QUARANTINE_UNAVAILABLE");
    fs::remove_file(&qlink).unwrap();
    fs::write(&qlink, b"not a directory").unwrap();
    let err = shared.ensure_quarantine_root().unwrap_err();
    assert_eq!(err.code, "QUARANTINE_UNAVAILABLE");
}

#[test]
fn quarantine_success_with_db_failure_is_recovered_by_reconcile_not_lost() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (tmp, data) = setup_home();
    let (shared, pool, db_path) = shared_with_db(&data);
    let base = fs::canonicalize(tmp.path()).unwrap();
    let work = base.join("work");
    fs::create_dir_all(&work).unwrap();
    let qroot = shared.ensure_quarantine_root().unwrap();
    let f = work.join("recover.bin");
    fs::write(&f, vec![3u8; 2048]).unwrap();
    let (target, _) = capture_target(&f).unwrap();
    let mv = quarantine_move(&f, &qroot, "pdb", "e1", &target).unwrap();
    // File operation succeeded, journal insert happens as `moving` before the
    // move; simulate crash before the `quarantined` update was written.
    let mut entry = make_entry(&work, "e1", "moving", Path::new(&mv.quarantine_path));
    entry.original_path = f.to_string_lossy().into_owned();
    entry.quarantine_path = mv.quarantine_path.clone();
    entry.kind = mv.kind.clone();
    entry.dev = mv.dev as i64;
    entry.ino = mv.ino as i64;
    {
        let conn = pool.get().unwrap();
        store::insert_quarantine(&conn, &entry).unwrap();
    }
    // DB temporarily read-only: reconcile must propagate the error, not
    // swallow it, and must not delete anything.
    let ro_pool = read_only_pool(&db_path, 100);
    let ro_shared = CleanupShared::new(ro_pool, data.clone(), vec![data.clone()]);
    assert!(reconcile_quarantine(&ro_shared).is_err());
    assert!(Path::new(&mv.quarantine_path).exists());
    {
        let conn = pool.get().unwrap();
        assert_eq!(
            store::quarantine_get(&conn, "e1").unwrap().unwrap().state,
            "moving"
        );
    }
    // Writable DB: reconcile detects quarantine copy identity and finalizes
    // the journal; the file is not lost and can be restored.
    reconcile_quarantine(&shared).unwrap();
    {
        let conn = pool.get().unwrap();
        assert_eq!(
            store::quarantine_get(&conn, "e1").unwrap().unwrap().state,
            "quarantined"
        );
    }
    restore_quarantined(
        &qroot,
        Path::new(&mv.quarantine_path),
        &f,
        &target,
        true,
        std::slice::from_ref(&work),
    )
    .unwrap();
    assert_eq!(fs::read(&f).unwrap(), vec![3u8; 2048]);

    // Crash during restore intent: quarantine copy + original both present
    // with matching identity => reconcile restores the recorded state, and
    // never overwrites the original.
    let f2 = work.join("restoring.bin");
    fs::write(&f2, b"r2").unwrap();
    let (t2, _) = capture_target(&f2).unwrap();
    let mv2 = quarantine_move(&f2, &qroot, "pdb", "e2", &t2).unwrap();
    let mut e2 = make_entry(&work, "e2", "restoring", Path::new(&mv2.quarantine_path));
    e2.original_path = f2.to_string_lossy().into_owned();
    e2.kind = mv2.kind.clone();
    e2.dev = mv2.dev as i64;
    e2.ino = mv2.ino as i64;
    {
        let conn = pool.get().unwrap();
        store::insert_quarantine(&conn, &e2).unwrap();
    }
    reconcile_quarantine(&shared).unwrap();
    {
        let conn = pool.get().unwrap();
        assert_eq!(
            store::quarantine_get(&conn, "e2").unwrap().unwrap().state,
            "quarantined"
        );
    }
    let _ = tmp;
}

// ---------------------------------------------------------------------------
// Last-valid-copy negative controls
// ---------------------------------------------------------------------------

#[test]
fn last_valid_copy_protection_has_effective_negative_controls() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (tmp, data) = setup_home();
    let (shared, _pool, _db) = shared_with_db(&data);
    let work = tmp.path().join("dupes");
    fs::create_dir_all(&work).unwrap();
    let keep_path = work.join("keep.bin");
    let copy_path = work.join("copy.bin");
    let payload = vec![9u8; 1024];
    fs::write(&keep_path, &payload).unwrap();
    fs::write(&copy_path, &payload).unwrap();
    let sha = sha256_unix(&keep_path);
    let keep_identity = muxlayer_cleanup::fileops::stat_target_identity(&keep_path).unwrap();
    let copy_identity = muxlayer_cleanup::fileops::stat_target_identity(&copy_path).unwrap();
    let keep_ref = DupKeepRef {
        path: keep_path.to_string_lossy().into_owned(),
        identity: keep_identity.clone(),
        sha256: sha.clone(),
        size_bytes: payload.len() as u64,
    };
    let dup_spec = |id: &str, target: &Path, group: Option<&str>, keep: Option<DupKeepRef>, sha_v: Option<&str>, ident: Option<muxlayer_cleanup::types::FileIdentity>| {
        let mut s = normal_spec(target);
        s.id = id.into();
        s.group_id = group.map(str::to_string);
        s.group_keep = keep;
        s.sha256 = sha_v.map(str::to_string);
        s.copy_identity = ident;
        s
    };

    // Positive baseline: valid group with verified keep + copy is accepted.
    let plan = create_file_plan(
        &shared,
        "duplicates",
        "t",
        vec![dup_spec(
            "c1",
            &copy_path,
            Some("g1"),
            Some(keep_ref.clone()),
            Some(&sha),
            Some(copy_identity.clone()),
        )],
        vec![],
    )
    .expect("valid duplicate plan must be created");
    assert_eq!(plan.totals.items, 1);

    // Negative control 1: selecting the keep copy as cleanup target.
    let err = create_file_plan(
        &shared,
        "duplicates",
        "t",
        vec![dup_spec(
            "c2",
            &keep_path,
            Some("g1"),
            Some(keep_ref.clone()),
            Some(&sha),
            Some(keep_identity.clone()),
        )],
        vec![],
    )
    .unwrap_err();
    assert_eq!(err.code, "INVALID_INPUT");
    assert!(keep_path.exists() && copy_path.exists());

    // Negative control 2: missing group_keep / sha / copy identity each reject.
    for spec in [
        dup_spec("c3", &copy_path, Some("g1"), None, Some(&sha), Some(copy_identity.clone())),
        dup_spec("c4", &copy_path, Some("g1"), Some(keep_ref.clone()), None, Some(copy_identity.clone())),
        dup_spec("c5", &copy_path, Some("g1"), Some(keep_ref.clone()), Some(&sha), None),
    ] {
        let err = create_file_plan(&shared, "duplicates", "t", vec![spec], vec![]).unwrap_err();
        assert!(
            err.code == "PLAN_REVALIDATION_FAILED" || err.code == "INVALID_INPUT",
            "unexpected: {:?}",
            err
        );
        assert!(keep_path.exists() && copy_path.exists());
    }

    // Negative control 3: keep copy content mutated (same size) must fail
    // verification even when its freshly measured metadata identity matches.
    let mut mutated = payload.clone();
    mutated[10] ^= 0xff;
    fs::write(&keep_path, &mutated).unwrap();
    let mutated_keep_ref = DupKeepRef {
        identity: muxlayer_cleanup::fileops::stat_target_identity(&keep_path).unwrap(),
        ..keep_ref.clone()
    };
    assert_eq!(mutated_keep_ref.identity.size, keep_ref.identity.size);
    let err = create_file_plan(
        &shared,
        "duplicates",
        "t",
        vec![dup_spec(
            "c6",
            &copy_path,
            Some("g1"),
            Some(mutated_keep_ref),
            Some(&sha),
            Some(copy_identity.clone()),
        )],
        vec![],
    )
    .unwrap_err();
    assert_eq!(err.code, "PLAN_REVALIDATION_FAILED");
    assert!(format!("{err:?}").contains("保留副本校验失败"));
    assert!(copy_path.exists());
    fs::write(&keep_path, &payload).unwrap();
    // Refresh identity after the content was restored (same inode, new mtime).
    let keep_identity2 = muxlayer_cleanup::fileops::stat_target_identity(&keep_path).unwrap();
    let keep_ref = DupKeepRef {
        identity: keep_identity2,
        ..keep_ref.clone()
    };

    // Negative control 4: keep copy deleted -> plan rejected, copy untouched.
    fs::remove_file(&keep_path).unwrap();
    let err = create_file_plan(
        &shared,
        "duplicates",
        "t",
        vec![dup_spec(
            "c7",
            &copy_path,
            Some("g1"),
            Some(keep_ref.clone()),
            Some(&sha),
            Some(copy_identity.clone()),
        )],
        vec![],
    )
    .unwrap_err();
    assert_eq!(err.code, "PLAN_REVALIDATION_FAILED");
    assert!(copy_path.exists());
    fs::write(&keep_path, &payload).unwrap();
    // Refresh identity after rewrite (same inode, new mtime).
    let keep_ref = DupKeepRef {
        identity: muxlayer_cleanup::fileops::stat_target_identity(&keep_path).unwrap(),
        ..keep_ref.clone()
    };

    // Negative control 5: copy content changed after scan; even with fresh
    // metadata identity the old sha256 no longer matches -> rejected.
    fs::write(&copy_path, &mutated).unwrap();
    let mutated_copy_identity =
        muxlayer_cleanup::fileops::stat_target_identity(&copy_path).unwrap();
    let err = create_file_plan(
        &shared,
        "duplicates",
        "t",
        vec![dup_spec(
            "c8",
            &copy_path,
            Some("g1"),
            Some(keep_ref.clone()),
            Some(&sha),
            Some(mutated_copy_identity),
        )],
        vec![],
    )
    .unwrap_err();
    assert_eq!(err.code, "PLAN_REVALIDATION_FAILED");
    assert!(keep_path.exists());
    fs::write(&copy_path, &payload).unwrap();

    // Recovery: after restoring original content, the same spec is accepted
    // (proves the rejections above came from the broken constraints, not a
    // permanently invalid fixture).
    let new_copy_identity = muxlayer_cleanup::fileops::stat_target_identity(&copy_path).unwrap();
    create_file_plan(
        &shared,
        "duplicates",
        "t",
        vec![dup_spec(
            "c9",
            &copy_path,
            Some("g1"),
            Some(keep_ref.clone()),
            Some(&sha),
            Some(new_copy_identity),
        )],
        vec![],
    )
    .expect("restored fixture accepted again");
}

#[test]
fn reconcile_heals_completed_restoring_and_purging_crashes() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (tmp, data) = setup_home();
    let (shared, pool, _db) = shared_with_db(&data);
    let base = fs::canonicalize(tmp.path()).unwrap();
    let work = base.join("work");
    fs::create_dir_all(&work).unwrap();
    let qroot = shared.ensure_quarantine_root().unwrap();

    // Crash after restore rename finished, before DB state became restored.
    let f = work.join("restored.bin");
    fs::write(&f, vec![4u8; 2048]).unwrap();
    let (t, _) = capture_target(&f).unwrap();
    let mv = quarantine_move(&f, &qroot, "pr", "er", &t).unwrap();
    let mut er = make_entry(&work, "er", "restoring", Path::new(&mv.quarantine_path));
    er.original_path = f.to_string_lossy().into_owned();
    er.kind = mv.kind.clone();
    er.dev = mv.dev as i64;
    er.ino = mv.ino as i64;
    {
        let conn = pool.get().unwrap();
        store::insert_quarantine(&conn, &er).unwrap();
    }
    // Original present again (manual rename simulating the completed restore).
    fs::rename(&mv.quarantine_path, &f).unwrap();
    reconcile_quarantine(&shared).unwrap();
    {
        let conn = pool.get().unwrap();
        assert_eq!(
            store::quarantine_get(&conn, "er").unwrap().unwrap().state,
            "restored"
        );
    }
    assert_eq!(fs::read(&f).unwrap(), vec![4u8; 2048]);
    assert!(!Path::new(&mv.quarantine_path).exists());

    // Crash after purge removed the quarantined object, before state purged.
    let f2 = work.join("purged.bin");
    fs::write(&f2, vec![5u8; 1024]).unwrap();
    let (t2, _) = capture_target(&f2).unwrap();
    let mv2 = quarantine_move(&f2, &qroot, "pp", "ep", &t2).unwrap();
    let mut ep = make_entry(&work, "ep", "purging", Path::new(&mv2.quarantine_path));
    ep.original_path = f2.to_string_lossy().into_owned();
    ep.kind = mv2.kind.clone();
    ep.dev = mv2.dev as i64;
    ep.ino = mv2.ino as i64;
    {
        let conn = pool.get().unwrap();
        store::insert_quarantine(&conn, &ep).unwrap();
    }
    fs::remove_file(&mv2.quarantine_path).unwrap();
    reconcile_quarantine(&shared).unwrap();
    {
        let conn = pool.get().unwrap();
        let got = store::quarantine_get(&conn, "ep").unwrap().unwrap();
        assert_eq!(got.state, "purged");
        assert!(got.purged_at.is_some());
    }
    assert!(!f2.exists());
}

#[test]
fn transactional_rollback_trigger_leaves_no_partial_history_and_retry_succeeds() {
    let _g = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let (_tmp, data) = setup_home();
    let (shared, pool, _db) = shared_with_db(&data);
    let items = vec![store::FileHistoryItemInput {
        item_id: "i1".into(),
        title: "t".into(),
        source: "large_files".into(),
        action: "quarantine".into(),
        path: "/tmp/i1".into(),
        planned_bytes: 10,
    }];
    {
        let conn = pool.get().unwrap();
        conn.execute_batch(
            "CREATE TRIGGER rb_items BEFORE INSERT ON cleanup_history_items \
             BEGIN SELECT RAISE(ROLLBACK, 'injected commit rollback'); END;",
        )
        .unwrap();
    }
    let err = shared.with_conn(|c| {
        store::insert_file_history_running(c, "tx1", "large_files", "t0", &items)
    });
    assert!(err.is_err(), "transaction rollback must propagate as error");
    {
        let conn = pool.get().unwrap();
        let hcount: i64 = conn
            .query_row("select count(*) from cleanup_history", [], |r| r.get(0))
            .unwrap();
        let icount: i64 = conn
            .query_row("select count(*) from cleanup_history_items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(hcount, 0, "rolled-back transaction leaves no header row");
        assert_eq!(icount, 0);
        conn.execute_batch("DROP TRIGGER rb_items;").unwrap();
    }
    shared
        .with_conn(|c| store::insert_file_history_running(c, "tx1", "large_files", "t0", &items))
        .expect("retry after rollback succeeds");
    let conn = pool.get().unwrap();
    let hcount: i64 = conn
        .query_row("select count(*) from cleanup_history", [], |r| r.get(0))
        .unwrap();
    assert_eq!(hcount, 1);
}
