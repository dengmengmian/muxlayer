//! A3.2 object-level incremental: a single project change re-analyses only
//! that project (dependency closure), reuses every unrelated project, and
//! matches a fresh full scan. Level-triggered cache invalidation is covered by
//! the config/protection revision checks in the manager.

use std::collections::BTreeMap;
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
    projects: Vec<PathBuf>,
}

fn can_run_cargo_metadata() -> bool {
    // Reuse the production sanitized environment (pinned active toolchain,
    // offline, no inherited CARGO_* overrides) so tests do not depend on a
    // user's rustc-wrapper / target-dir configuration.
    let env = muxlayer_cleanup::rustmod::sanitized_env();
    let program = muxlayer_cleanup::rustmod::resolve_cargo_program(&env)
        .unwrap_or_else(|_| "cargo".into());
    let mut cmd = std::process::Command::new(program);
    cmd.args(["metadata", "--no-deps", "--format-version", "1"]);
    cmd.env_clear();
    for (key, value) in env {
        cmd.env(key, value);
    }
    cmd.output().map(|o| o.status.success()).unwrap_or(false)
}

fn setup(project_count: usize) -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let home = base.join("home");
    let data = base.join("appdata");
    let projects_root = home.join("projects");
    fs::create_dir_all(&data).unwrap();
    let mut projects = Vec::new();
    for i in 0..project_count {
        let dir = projects_root.join(format!("p{i:02}"));
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::create_dir_all(dir.join("target/debug")).unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            format!("[package]\nname = \"p{i:02}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        )
        .unwrap();
        fs::write(
            dir.join("src/main.rs"),
            format!("fn main() {{ println!(\"{i}\"); }}\n"),
        )
        .unwrap();
        fs::write(
            dir.join("target/debug/artifact.bin"),
            vec![(i as u8).wrapping_add(1); 4096],
        )
        .unwrap();
        projects.push(dir);
    }
    std::env::set_var("HOME", &home);
    let scope = ScanScope::directories(vec![projects_root.to_string_lossy().into_owned()]);
    let scope_json = serde_json::to_string(&scope).unwrap();
    Fixture {
        _tmp: tmp,
        home,
        data,
        scope_json,
        projects,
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
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn scan(
    manager: &std::sync::Arc<CleanupManager>,
    fx: &Fixture,
    force: bool,
) -> unified::UnifiedStatus {
    let _ =
        unified::start_unified_scan(manager.clone(), Some(fx.scope_json.clone()), force).unwrap();
    wait_done(manager, Duration::from_secs(180))
}

fn dev_json(manager: &CleanupManager) -> serde_json::Value {
    serde_json::from_str(&manager.scan_result_json().unwrap()).unwrap()
}

fn project_snapshot(v: &serde_json::Value) -> BTreeMap<String, serde_json::Value> {
    let mut out = BTreeMap::new();
    for p in v["projects"].as_array().unwrap() {
        let path = p["path"].as_str().unwrap().to_string();
        // Strip volatile timestamps/sizes derived from mtime? Keep all
        // deterministic fields used by cleanup decisions and display.
        out.insert(
            path,
            serde_json::json!({
                "kind": p["kind"],
                "kinds": p["kinds"],
                "isWorkspace": p["isWorkspace"],
                "isGit": p["isGit"],
                "totalBytes": p["totalBytes"],
                "buildBytes": p["buildBytes"],
                "sourceBytes": p["sourceBytes"],
                "depsBytes": p["depsBytes"],
                "cleanableBytes": p["cleanableBytes"],
                "cleanableCount": p["cleanableCount"],
                "protectedBytes": p["protectedBytes"],
                "status": p["status"],
                "protectedReasons": p["protectedReasons"],
                "statusReasons": p["statusReasons"],
            }),
        );
    }
    out
}

#[test]
fn single_project_change_reanalyzes_only_that_dependency_closure() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert!(
        can_run_cargo_metadata(),
        "test environment cannot run cargo metadata; cannot verify Rust project analysis"
    );
    let fx = setup(12);
    let manager = manager_for(&fx, &fx.data);

    let first = scan(&manager, &fx, true);
    assert_eq!(
        first.state, "completed",
        "initial scan failed: {:?} {:?}",
        first.error_code, first.error_message
    );
    let before = dev_json(&manager);
    let before_projects = project_snapshot(&before);
    assert_eq!(before_projects.len(), 12, "all fixture projects discovered");
    assert_eq!(before["stats"]["incrementalProjects"], false);

    // Change exactly one project (content + new build artifact) and sync the
    // index explicitly, like the watcher would.
    let target = fx.projects[7].clone();
    std::thread::sleep(Duration::from_millis(700));
    fs::write(
        target.join("src/main.rs"),
        "fn main() { println!(\"changed content with larger size\"); }\n",
    )
    .unwrap();
    fs::write(
        target.join("target/debug/new-artifact.bin"),
        vec![9u8; 8192],
    )
    .unwrap();
    // FSEvents delivery is asynchronous (0.1s stream latency); poll the
    // explicit sync with a bounded wait instead of racing the event queue.
    let mut info_opt = None;
    for _ in 0..40 {
        let info = unified::refresh_index_explicit(&manager, Some(fx.scope_json.clone())).unwrap();
        if info.changed {
            info_opt = Some(info);
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let info = info_opt.expect("explicit refresh must observe the written changes");
    assert_eq!(info.mode.as_deref(), Some("incremental"));
    assert!(
        !info.changes.truncated,
        "fixture change must stay within bounded ChangeSet"
    );

    let second = scan(&manager, &fx, false);
    assert_eq!(
        second.state, "completed",
        "incremental scan failed: {:?} {:?}",
        second.error_code, second.error_message
    );
    assert_eq!(
        second.modules.get("dev").map(|m| m.state.as_str()),
        Some("done"),
        "dev module must run for an affected project"
    );
    let after = dev_json(&manager);
    assert_eq!(after["refreshScope"], "incremental-projects:1");
    let stats = &after["refreshStats"];
    assert_eq!(
        stats["incrementalProjects"], true,
        "incremental project path used"
    );
    assert_eq!(stats["affectedProjects"], 1, "only one project affected");
    assert_eq!(
        stats["reanalyzedProjects"], 1,
        "only one project re-analysed"
    );
    assert_eq!(
        stats["reusedProjects"], 11,
        "eleven unrelated projects reused"
    );

    let after_projects = project_snapshot(&after);
    assert_eq!(after_projects.len(), 12);
    // The changed project's target size grew by 8 KiB; unrelated projects keep
    // byte-identical project records.
    let target_key = target.to_string_lossy().into_owned();
    assert_ne!(
        after_projects[&target_key]["totalBytes"], before_projects[&target_key]["totalBytes"],
        "changed project must reflect new artifact size"
    );
    for (path, before_val) in &before_projects {
        if path == &target_key {
            continue;
        }
        assert_eq!(
            &after_projects[path], before_val,
            "unrelated project {path} must be reused unchanged"
        );
    }

    // Fresh full scan on the same final filesystem state must match the
    // incremental result object-for-object.
    let fresh_data = fx.home.parent().unwrap().join("fresh-appdata");
    let _ = fs::remove_dir_all(&fresh_data);
    fs::create_dir_all(&fresh_data).unwrap();
    let fresh = manager_for(&fx, &fresh_data);
    let full_status = scan(&fresh, &fx, true);
    assert_eq!(full_status.state, "completed");
    let full_dev = dev_json(&fresh);
    assert_eq!(full_dev["stats"]["incrementalProjects"], false);
    assert_eq!(
        project_snapshot(&full_dev),
        after_projects,
        "incremental project analysis parity with full scan"
    );
    let candidate_ids = |v: &serde_json::Value| -> Vec<String> {
        let mut ids: Vec<String> = v["candidates"]
            .as_object()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default();
        ids.sort();
        ids
    };
    assert_eq!(
        candidate_ids(&full_dev),
        candidate_ids(&after),
        "candidate parity"
    );
}
