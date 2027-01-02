//! A4-F3: Large file object-level incremental update. A single changed large
//! file must update only that object from the index without rebuilding the
//! full Large result, and must match a fresh full derivation.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use agentgate_lib::cleanup::largej;
use agentgate_lib::cleanup::manager::CleanupManager;
use agentgate_lib::cleanup::store;
use agentgate_lib::cleanup::unified;
use muxlayer_cleanup::scope::ScanScope;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct Env {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    root: PathBuf,
    scope_json: String,
}

fn write_pattern(path: &Path, size: usize, seed: u8) {
    let mut data = vec![0u8; size];
    for (i, b) in data.iter_mut().enumerate() {
        *b = seed.wrapping_add((i % 251) as u8);
    }
    fs::write(path, data).unwrap();
}

fn setup() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let home = base.join("home");
    let data = base.join("appdata");
    let root = home.join("work");
    fs::create_dir_all(&root).unwrap();
    fs::create_dir_all(&data).unwrap();
    write_pattern(&root.join("large-a.bin"), 1_500_000, 1);
    write_pattern(&root.join("large-b.bin"), 1_200_000, 2);
    write_pattern(&root.join("large-c.bin"), 1_100_000, 3);
    fs::write(root.join("small.txt"), b"small").unwrap();
    std::env::set_var("HOME", &home);
    let scope = ScanScope::directories(vec![root.to_string_lossy().into_owned()]);
    let scope_json = serde_json::to_string(&scope).unwrap();
    Env {
        _tmp: tmp,
        home,
        data,
        root,
        scope_json,
    }
}

fn manager_for(env: &Env, data: &Path) -> std::sync::Arc<CleanupManager> {
    let pool = agentgate_lib::storage::db::init_database(&data.to_path_buf()).unwrap();
    let manager = CleanupManager::new_headless(pool, data.to_path_buf()).unwrap();
    let mut settings = manager.shared_state().load_settings().unwrap();
    settings.large_file_threshold_mb = 1;
    settings.duplicate_min_size_mb = 1;
    settings.scan_scope_json = env.scope_json.clone();
    manager
        .shared_state()
        .with_conn(|c| store::save_settings(c, &settings))
        .unwrap();
    manager
}

fn wait_done(manager: &CleanupManager, timeout: Duration) -> unified::UnifiedStatus {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = unified::unified_status(manager.shared_state()) {
            if status.state != "running" {
                return status;
            }
        }
        if Instant::now() > deadline {
            return unified::unified_status(manager.shared_state()).unwrap();
        }
        std::thread::sleep(Duration::from_millis(30));
    }
}

fn scan(manager: &std::sync::Arc<CleanupManager>, scope: &str, force: bool) -> unified::UnifiedStatus {
    unified::start_unified_scan(manager.clone(), Some(scope.to_string()), force).unwrap();
    wait_done(manager, Duration::from_secs(120))
}

fn snapshot_files(manager: &CleanupManager) -> BTreeMap<String, (u64, u64, bool)> {
    let view = largej::large_view(manager.shared_state(), None).unwrap();
    let mut out = BTreeMap::new();
    for f in view.query.items {
        out.insert(
            f.path.clone(),
            (f.logical_bytes, f.size_bytes, f.protected),
        );
    }
    out
}

#[test]
fn single_large_file_change_updates_only_that_object_and_matches_fresh_scan() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = setup();
    let manager = manager_for(&env, &env.data);
    let first = scan(&manager, &env.scope_json, true);
    assert_eq!(first.state, "completed", "{:?} {:?}", first.error_code, first.error_message);
    let view1 = largej::large_view(manager.shared_state(), None).unwrap();
    assert_eq!(view1.total_found, 3, "{:?}", view1.query.items);
    assert_eq!(view1.counters.incremental_refresh_count, 0);
    assert_eq!(view1.counters.full_rescan_count, 0);

    std::thread::sleep(Duration::from_millis(700));
    // Grow one large file, add a new one, remove another.
    write_pattern(&env.root.join("large-a.bin"), 2_000_000, 9);
    write_pattern(&env.root.join("large-d.bin"), 1_400_000, 4);
    fs::remove_file(env.root.join("large-c.bin")).unwrap();

    let refresh = unified::refresh_index_explicit(&manager, Some(env.scope_json.clone())).unwrap();
    assert_eq!(refresh.mode.as_deref(), Some("incremental"));
    assert!(!refresh.changes.truncated, "{:?}", refresh.changes);
    assert_eq!(refresh.changes.updated_entries.len(), 1);
    assert_eq!(refresh.changes.added_entries.len(), 1);
    assert_eq!(refresh.changes.removed_entries.len(), 1);

    let second = scan(&manager, &env.scope_json, false);
    assert_eq!(
        second.state, "completed",
        "incremental scan failed: {:?} {:?}",
        second.error_code, second.error_message
    );
    let view2 = largej::large_view(manager.shared_state(), None).unwrap();
    assert_eq!(
        view2.counters.snapshot_reuse_reason.as_deref(),
        Some("object_incremental_changes"),
        "large must use object-level incremental update: {view2:?}"
    );
    assert_eq!(view2.counters.full_rescan_count, 0);
    assert_eq!(view2.counters.incremental_refresh_count, 1);
    assert_eq!(view2.counters.objects_updated, 3);
    assert!(view2.counters.objects_reused >= 1);
    assert_eq!(view2.total_found, 3);
    let incremental = snapshot_files(&manager);
    assert_eq!(incremental.len(), 3);
    assert_eq!(incremental.get(&env.root.join("large-a.bin").to_string_lossy().to_string()).unwrap().0, 2_000_000);
    assert_eq!(incremental.get(&env.root.join("large-d.bin").to_string_lossy().to_string()).unwrap().0, 1_400_000);
    assert!(!incremental.contains_key(&env.root.join("large-c.bin").to_string_lossy().to_string()));

    // Independent fresh manager + fresh full scan must match object-for-object.
    let fresh_data = env.data.join("fresh");
    let fresh = manager_for(&env, &fresh_data);
    let fresh_status = scan(&fresh, &env.scope_json, true);
    assert_eq!(fresh_status.state, "completed");
    let view_fresh = largej::large_view(fresh.shared_state(), None).unwrap();
    assert_eq!(view_fresh.total_found, view2.total_found);
    assert_eq!(snapshot_files(&fresh), incremental);
    // Keep temp alive for the whole test.
    let _ = &env.home;
}
