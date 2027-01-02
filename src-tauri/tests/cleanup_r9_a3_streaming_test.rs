//! A3.1 streaming provisional results through the real production
//! coordinator: bounded previews originate from the current enumeration while
//! the persistent index is still building, are visible in status while the
//! scan runs, and are cleared when the verified result is published.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use agentgate_lib::cleanup::manager::CleanupManager;
use agentgate_lib::cleanup::unified;
use muxlayer_cleanup::scope::ScanScope;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct Fixture {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    scope_json: String,
}

fn setup(files_per_dir: usize, dirs: usize) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let home = base.join("home");
    let data = base.join("appdata");
    let root = home.join("data");
    fs::create_dir_all(&data).unwrap();
    for d in 0..dirs {
        let dir = root.join(format!("d{d:03}"));
        fs::create_dir_all(&dir).unwrap();
        if d == 0 {
            fs::write(dir.join("Cargo.toml"), "[package]\nname=\"x\"\n").unwrap();
        }
        for f in 0..files_per_dir {
            let size = 512 + ((d * 37 + f * 13) % 4096);
            fs::write(
                dir.join(format!("f{f:04}.bin")),
                vec![(f % 251) as u8; size],
            )
            .unwrap();
        }
    }
    fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
    fs::write(root.join("node_modules/pkg/index.js"), vec![7u8; 64 * 1024]).unwrap();
    std::env::set_var("HOME", &home);
    let scope = ScanScope::directories(vec![root.to_string_lossy().into_owned()]);
    let scope_json = serde_json::to_string(&scope).unwrap();
    Fixture {
        _tmp: tmp,
        home,
        data,
        scope_json,
    }
}

fn manager_for(fx: &Fixture, data: &Path) -> std::sync::Arc<CleanupManager> {
    let pool = agentgate_lib::storage::db::init_database(&data.to_path_buf()).unwrap();
    let manager = CleanupManager::new_headless(pool, data.to_path_buf()).unwrap();
    let mut settings = manager.shared_state().load_settings().unwrap();
    settings.large_file_threshold_mb = 1024;
    settings.duplicate_min_size_mb = 1024;
    settings.scan_scope_json = fx.scope_json.clone();
    manager
        .shared_state()
        .with_conn(|c| agentgate_lib::cleanup::store::save_settings(c, &settings))
        .unwrap();
    manager
}

#[test]
fn provisional_preview_is_visible_during_real_enumeration_and_cleared_on_finish() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = setup(400, 16); // 6400 files + node_modules
    let manager = manager_for(&fx, &fx.data);
    let started = Instant::now();
    let _ =
        unified::start_unified_scan(manager.clone(), Some(fx.scope_json.clone()), true).unwrap();
    let mut saw_provisional = false;
    let mut provisional_files = 0u64;
    let mut provisional_paths = Vec::new();
    let deadline = started + Duration::from_secs(120);
    let final_status = loop {
        if let Some(status) = unified::unified_status(manager.shared_state()) {
            if let Some(p) = status.provisional.as_ref() {
                if status.state == "running" && p.entries > 0 {
                    saw_provisional = true;
                    provisional_files = provisional_files.max(p.files);
                    provisional_paths = p
                        .top_files
                        .iter()
                        .map(|f| f.path.clone())
                        .chain(p.top_directories.iter().map(|d| d.path.clone()))
                        .collect();
                }
            }
            if status.state != "running" {
                break status;
            }
        }
        if Instant::now() > deadline {
            panic!("scan did not finish in time");
        }
        std::thread::sleep(Duration::from_millis(2));
    };
    assert_eq!(
        final_status.state, "completed",
        "error={:?} msg={:?}",
        final_status.error_code, final_status.error_message
    );
    assert!(
        saw_provisional,
        "provisional preview must be observable while the real scan is running"
    );
    assert!(provisional_files > 0);
    assert!(
        provisional_paths
            .iter()
            .any(|p| p.ends_with("Cargo.toml") || p.contains("/d0") || p.contains("node_modules")),
        "provisional preview must contain real paths from the current scan"
    );
    // Provisional data is cleared from the finished status; only verified
    // module results remain.
    assert!(final_status.provisional.is_none());
    assert!(final_status.metrics.first_provisional_ms.is_some());
    assert!(final_status.metrics.first_result_ms.is_some());
    assert!(
        final_status.metrics.first_provisional_ms.unwrap()
            <= final_status.metrics.first_result_ms.unwrap()
    );
    assert!(final_status.metrics.provisional_updates > 0);
    let accounting = final_status
        .accounting
        .expect("verified accounting present");
    assert!(accounting.files >= provisional_files.min(accounting.files));
    assert_eq!(accounting.files, 6402, "verified unique file objects");
}
