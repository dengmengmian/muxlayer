//! Batch A.1.1 Final: real production coordinator end-to-end test over an
//! isolated multi-ecosystem fixture. Exercises the same CleanupManager,
//! index sync, disk/large/dupes derivation, developer and smart modules used
//! by the desktop app (headless event sink only).

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime};

use agentgate_lib::cleanup::diskj;
use agentgate_lib::cleanup::dupesj;
use agentgate_lib::cleanup::largej;
use agentgate_lib::cleanup::manager::CleanupManager;
use agentgate_lib::cleanup::smart_api;
use agentgate_lib::cleanup::store;
use agentgate_lib::cleanup::unified;
use muxlayer_cleanup::access;
use muxlayer_cleanup::scope::ScanScope;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    key: &'static str,
    old: Option<std::ffi::OsString>,
}

impl EnvGuard {
    fn capture(key: &'static str) -> Self {
        Self {
            key,
            old: std::env::var_os(key),
        }
    }
    fn set(&self, value: &std::path::Path) {
        std::env::set_var(self.key, value);
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        match &self.old {
            Some(v) => std::env::set_var(self.key, v),
            None => std::env::remove_var(self.key),
        }
    }
}

struct Env {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    root: PathBuf,
}

fn old_file(path: &Path) {
    let old = SystemTime::now() - Duration::from_secs(40 * 86_400);
    let f = fs::File::open(path).unwrap();
    f.set_times(fs::FileTimes::new().set_modified(old)).unwrap();
}

fn setup_fixture() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let home = base.join("home");
    let data = base.join("appdata");
    fs::create_dir_all(&data).unwrap();
    let root = home.join("work");
    // Node monorepo project
    fs::create_dir_all(root.join("nodeapp/src")).unwrap();
    fs::create_dir_all(root.join("nodeapp/node_modules/dep")).unwrap();
    fs::write(root.join("nodeapp/package.json"), "{\"name\":\"nodeapp\",\"workspaces\":[\"packages/*\"]}").unwrap();
    fs::write(root.join("nodeapp/package-lock.json"), "{}").unwrap();
    fs::write(root.join("nodeapp/src/index.js"), vec![1u8; 2048]).unwrap();
    fs::write(root.join("nodeapp/node_modules/dep/index.js"), vec![2u8; 8192]).unwrap();
    // Python project with venv + bytecode cache
    fs::create_dir_all(root.join("pyapp/__pycache__")).unwrap();
    fs::create_dir_all(root.join("pyapp/.venv/bin")).unwrap();
    fs::write(root.join("pyapp/pyproject.toml"), "[project]\nname='pyapp'\n").unwrap();
    fs::write(root.join("pyapp/app.py"), "print('ok')\n").unwrap();
    fs::write(root.join("pyapp/__pycache__/app.cpython-39.pyc"), b"pyc").unwrap();
    fs::write(root.join("pyapp/.venv/pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    fs::write(root.join("pyapp/.venv/bin/python"), "#!/bin/sh\n").unwrap();
    // Swift project
    fs::create_dir_all(root.join("swiftapp/.build/debug")).unwrap();
    fs::write(root.join("swiftapp/Package.swift"), "// swift\n").unwrap();
    fs::write(root.join("swiftapp/.build/debug/bin"), vec![3u8; 4096]).unwrap();
    // Large + duplicate files (2 MiB each) and a hardlink alias
    let big = vec![7u8; 2 * 1024 * 1024];
    fs::write(root.join("big.bin"), &big).unwrap();
    fs::write(root.join("dup-a.bin"), &big).unwrap();
    fs::write(root.join("dup-b.bin"), &big).unwrap();
    fs::hard_link(root.join("dup-a.bin"), root.join("dup-a-link.bin")).unwrap();
    // User excluded subtree
    fs::create_dir_all(root.join("excluded-project")).unwrap();
    fs::write(root.join("excluded-project/package.json"), "{}").unwrap();
    fs::write(root.join("excluded-project/secret.bin"), vec![4u8; 4096]).unwrap();
    // Smart cleanup candidates under HOME
    fs::create_dir_all(home.join("Library/Application Support")).unwrap();
    fs::create_dir_all(home.join("Library/Preferences")).unwrap();
    fs::create_dir_all(home.join("Library/Caches/Homebrew")).unwrap();
    fs::write(home.join("Library/Caches/Homebrew/brew.tar.gz"), vec![5u8; 4096]).unwrap();
    fs::create_dir_all(home.join("Library/Caches/com.orphan.app")).unwrap();
    fs::write(home.join("Library/Caches/com.orphan.app/data.bin"), vec![6u8; 4096]).unwrap();
    fs::create_dir_all(home.join("Downloads")).unwrap();
    fs::write(home.join("Downloads/app.dmg"), vec![8u8; 8192]).unwrap();
    fs::create_dir_all(home.join("Library/Logs/DiagnosticReports")).unwrap();
    let crash = home.join("Library/Logs/DiagnosticReports/crash.ips");
    fs::write(&crash, b"crash").unwrap();
    old_file(&crash);
    Env { _tmp: tmp, home, data, root }
}

fn start_unified(
    manager: &std::sync::Arc<CleanupManager>,
    env: &Env,
    force_full: bool,
) -> unified::UnifiedStatus {
    let scope = ScanScope {
        kind: muxlayer_cleanup::scope::ScanScopeKind::Directories,
        volumes: Vec::new(),
        directories: vec![env.home.to_string_lossy().into_owned()],
        exclusions: vec![env.root.join("excluded-project").to_string_lossy().into_owned()],
    };
    let scope_json = serde_json::to_string(&scope).unwrap();
    unified::start_unified_scan(manager.clone(), Some(scope_json), force_full).unwrap()
}

fn wait_done(manager: &CleanupManager, timeout: Duration) -> unified::UnifiedStatus {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = unified::unified_status(manager.shared_state()) {
            if status.state != "running" {
                return status;
            }
            if Instant::now() > deadline {
                return status;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn production_coordinator_runs_all_five_modules_from_one_inventory() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = setup_fixture();
    std::env::set_var("HOME", &env.home);
    let pool = agentgate_lib::storage::db::init_database(&env.data).unwrap();
    let manager = CleanupManager::new_headless(pool, env.data.clone()).unwrap();
    // Lower thresholds and exclude one subtree via saved scope.
    let mut settings = manager.shared_state().load_settings().unwrap();
    settings.large_file_threshold_mb = 1;
    settings.duplicate_min_size_mb = 1;
    settings.scan_scope_json = serde_json::to_string(&ScanScope {
        kind: muxlayer_cleanup::scope::ScanScopeKind::Directories,
        volumes: Vec::new(),
        directories: vec![env.home.to_string_lossy().into_owned()],
        exclusions: vec![env.root.join("excluded-project").to_string_lossy().into_owned()],
    })
    .unwrap();
    manager
        .shared_state()
        .with_conn(|conn| store::save_settings(conn, &settings))
        .unwrap();

    access::set_diagnostic(true);
    // First unified scan: full index build + all modules derived from it.
    let _ = start_unified(&manager, &env, true);
    let status = wait_done(&manager, Duration::from_secs(90));
    eprintln!("unified status: {status:?}");
    assert_eq!(status.state, "completed", "error={:?} {}", status.error_code, status.error_message.clone().unwrap_or_default());
    for m in ["disk", "large", "dupes", "dev", "smart"] {
        let st = status.modules.get(m).unwrap_or_else(|| panic!("missing module {m}"));
        assert_eq!(st.state, "done", "module {m}: {st:?}");
    }
    let metrics = &status.metrics;
    assert!(metrics.disk_derived_from_index);
    let access_json = metrics.filesystem_access.clone().expect("filesystem access metrics");
    let visits = access_json.get("consumerDirectoryVisits").and_then(|v| v.as_object()).unwrap();
    for consumer in ["disk", "large", "dupes", "developer", "smart"] {
        assert_eq!(
            visits.get(consumer).and_then(|v| v.as_u64()).unwrap_or(0),
            0,
            "{consumer} must not enumerate directories: {access_json}"
        );
    }
    assert!(visits.get("inventory").and_then(|v| v.as_u64()).unwrap_or(0) > 0);
    let factor = access_json
        .get("baseEnumerationFactor")
        .and_then(|v| v.as_f64())
        .unwrap_or(99.0);
    assert!(factor <= 1.2, "base enumeration factor {factor} > 1.2: {access_json}");

    // Disk result installed from index
    let disk = diskj::disk_state(manager.shared_state()).unwrap();
    assert_eq!(disk.job.state, "completed");
    assert!(disk.meta.is_some());
    // Developer result: 3 projects, excluded project absent; all assets present.
    let result_json = manager.scan_result_json().unwrap();
    let scan_json: serde_json::Value = serde_json::from_str(&result_json).unwrap();
    let projects = scan_json.get("projects").and_then(|v| v.as_array()).unwrap();
    assert_eq!(projects.len(), 3, "projects={projects:?}");
    assert!(!projects.iter().any(|p| p.get("path").and_then(|v| v.as_str()).unwrap_or("").contains("excluded-project")));
    let assets = scan_json.get("assets").and_then(|v| v.as_array()).unwrap();
    for kind in ["node_modules", "python_venv", "python_cache", "swift_build"] {
        assert!(assets.iter().any(|a| a.get("kind").and_then(|v| v.as_str()) == Some(kind)), "missing asset {kind}: {assets:?}");
    }
    // Large + Dupes derived from shared snapshot, content confirmation ran.
    let large = largej::large_view(manager.shared_state(), None).unwrap();
    assert!(large.loaded && large.state == "completed", "large: {:?}", large.job);
    assert!(large.total_found >= 3, "large files: {}", large.total_found);
    let dupes = dupesj::dupes_view(manager.shared_state(), 0, 50, None).unwrap();
    assert!(dupes.loaded && dupes.state == "completed");
    assert_eq!(dupes.total_groups, 1, "one duplicate group: {:?}", dupes.warnings);
    assert!(dupes.reclaimable_estimated_bytes >= 2 * 1024 * 1024);
    // Smart result from inventory, includes cache/installer/crash/leftover.
    let smart = smart_api::smart_view(manager.shared_state()).unwrap();
    let scan = smart.scan.as_ref().expect("smart scan result");
    assert!(scan.items.iter().any(|i| i.rule_id == "smart.cache_generic.v1"));
    assert!(scan.items.iter().any(|i| i.rule_id == "smart.installers.v1"));
    assert!(scan.items.iter().any(|i| i.rule_id == "smart.crash_reports.v1"));
    assert!(scan.items.iter().any(|i| i.rule_id == "smart.leftovers.v1"));

    // Settle any watcher events produced by first-run tool probes (isolated
    // HOME receives tool cache dirs), then verify a true no-change rescan
    // reuses all module caches through the fast path.
    let mut skipped = false;
    for _attempt in 0..4 {
        let t0 = Instant::now();
        let _ = start_unified(&manager, &env, false);
        let status2 = wait_done(&manager, Duration::from_secs(30));
        let elapsed = t0.elapsed();
        assert_eq!(status2.state, "completed", "{:?} {:?}", status2.error_code, status2.error_message);
        if status2.metrics.modules_skipped_unchanged {
            assert!(elapsed < Duration::from_secs(5), "unchanged rescan took {elapsed:?}");
            for m in ["disk", "large", "dupes", "dev", "smart"] {
                assert_eq!(status2.modules.get(m).unwrap().state, "skipped");
            }
            skipped = true;
            break;
        }
    }
    assert!(skipped, "no-change rescan should eventually reuse unchanged modules");
    // Changing the fixture in the isolated lab triggers a background watcher
    // refresh; once the index has consumed the event, the next unified scan
    // must NOT reuse old module results.
    unified::ensure_monitor_started(&manager);
    let gen_before = unified::unified_status(manager.shared_state())
        .and_then(|s| s.index_generation)
        .unwrap_or(0);
    fs::write(env.root.join("new-file.bin"), vec![9u8; 4096]).unwrap();
    let wait_deadline = Instant::now() + Duration::from_secs(10);
    loop {
        let updated = unified::unified_status(manager.shared_state())
            .and_then(|s| s.accounting)
            .map(|a| a.files >= 19)
            .unwrap_or(false);
        let gen_now = unified::unified_status(manager.shared_state())
            .and_then(|s| s.index_generation)
            .unwrap_or(gen_before);
        if updated || gen_now != gen_before {
            break;
        }
        if Instant::now() > wait_deadline {
            break;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = start_unified(&manager, &env, false);
    let status3 = wait_done(&manager, Duration::from_secs(90));
    assert_eq!(status3.state, "completed", "{:?} {:?}", status3.error_code, status3.error_message);
    assert!(status3.metrics.scan_mode.as_deref() == Some("incremental") || status3.metrics.scan_mode.as_deref() == Some("full"));
    assert!(!status3.metrics.modules_skipped_unchanged, "changed fixture must re-derive modules");
    let _ = access::snapshot();
}

#[test]
fn single_module_commands_reuse_prepared_shared_inventory() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = setup_fixture();
    std::env::set_var("HOME", &env.home);
    let pool = agentgate_lib::storage::db::init_database(&env.data).unwrap();
    let manager = CleanupManager::new_headless(pool, env.data.clone()).unwrap();
    let mut settings = manager.shared_state().load_settings().unwrap();
    settings.large_file_threshold_mb = 1;
    settings.duplicate_min_size_mb = 1;
    manager
        .shared_state()
        .with_conn(|c| store::save_settings(c, &settings))
        .unwrap();
    let scope = ScanScope {
        kind: muxlayer_cleanup::scope::ScanScopeKind::Directories,
        volumes: Vec::new(),
        directories: vec![env.home.to_string_lossy().into_owned()],
        exclusions: vec![env.root.join("excluded-project").to_string_lossy().into_owned()],
    };
    let scope_json = serde_json::to_string(&scope).unwrap();
    access::set_diagnostic(true);
    let resolved = unified::prepare_shared_inventory(
        &manager,
        Some(scope_json.clone()),
        None,
        Some(1024 * 1024),
    )
    .unwrap();
    let disk = diskj::disk_state(manager.shared_state()).unwrap();
    assert_eq!(disk.job.state, "completed");
    assert!(disk.meta.is_some(), "disk derived synchronously from prepared inventory");

    // Smart standalone entry uses the shared inventory and keeps its cache.
    let job = smart_api::start_smart_scan_scoped(&manager, Some(resolved.clone())).unwrap();
    assert_eq!(job.state, "running");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let st = smart_api::smart_status(manager.shared_state()).unwrap();
        if st.state != "running" {
            assert_eq!(st.state, "completed", "{st:?}");
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
    let view = smart_api::smart_view(manager.shared_state()).unwrap();
    assert!(view.scan.is_some());

    // Developer standalone entry through manager uses the same index source.
    let scan_id = manager.start_scan_with_resolved(Some(&resolved)).unwrap();
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let st = manager.scan_status().unwrap().unwrap();
        if st.state != muxlayer_cleanup::types::ScanState::Running {
            assert_eq!(st.state, muxlayer_cleanup::types::ScanState::Completed);
            assert_eq!(st.scan_id.as_deref(), Some(scan_id.as_str()));
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
    let dev: serde_json::Value =
        serde_json::from_str(&manager.scan_result_json().unwrap()).unwrap();
    assert_eq!(dev["projects"].as_array().unwrap().len(), 3);

    // Large/dupes production entries consume the shared snapshot only.
    let job = largej::start_large_scan_from_inventory(&manager, None, Some(scope_json.clone())).unwrap();
    assert_eq!(job.state, "running");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let st = largej::large_status(manager.shared_state()).unwrap();
        if st.state != "running" {
            assert_eq!(st.state, "completed");
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
    let job = dupesj::start_dupes_scan_from_inventory(&manager, None, Some(scope_json)).unwrap();
    assert_eq!(job.state, "running");
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let st = dupesj::dupes_status(manager.shared_state()).unwrap();
        if st.state != "running" {
            assert_eq!(st.state, "completed");
            break;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(50));
    }
    let large = largej::large_view(manager.shared_state(), None).unwrap();
    assert!(large.loaded && large.total_found >= 3);
    let dupes = dupesj::dupes_view(manager.shared_state(), 0, 50, None).unwrap();
    assert!(dupes.loaded && dupes.total_groups == 1);
}

/// R9-095: protection/configuration revisions are populated on derived
/// inventory versions and invalidate reusable derived results immediately,
/// even before any generation bump.
#[test]
fn protection_and_configuration_revisions_invalidate_cached_inventory() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = setup_fixture();
    std::env::set_var("HOME", &env.home);
    let pool = agentgate_lib::storage::db::init_database(&env.data).unwrap();
    let manager = CleanupManager::new_headless(pool, env.data.clone()).unwrap();
    let mut settings = manager.shared_state().load_settings().unwrap();
    settings.large_file_threshold_mb = 1;
    settings.duplicate_min_size_mb = 1;
    manager
        .shared_state()
        .with_conn(|c| store::save_settings(c, &settings))
        .unwrap();
    let _ = start_unified(&manager, &env, true);
    let status = wait_done(&manager, Duration::from_secs(90));
    assert_eq!(status.state, "completed", "{:?} {:?}", status.error_code, status.error_message);

    let shared = manager.shared_state();
    let snap = shared
        .scan_snapshot
        .lock()
        .unwrap()
        .clone()
        .expect("shared snapshot installed");
    let version = snap
        .inventory_version
        .clone()
        .expect("derived snapshot carries an inventory version");
    assert_ne!(version.protection_revision, 0, "protection revision populated");
    assert_ne!(version.configuration_revision, 0, "configuration revision populated");
    let resolved = snap.resolved.clone();
    let generation = shared.generation();
    // Baseline is reusable.
    assert!(agentgate_lib::cleanup::scope_api::reusable_snapshot(
        shared,
        &resolved,
        generation,
        1024 * 1024,
    )
    .is_ok());

    // Mutate a protection rule directly (no generation bump) -> revision
    // mismatch must invalidate reuse.
    shared
        .with_conn(|c| {
            store::add_protection(c, "path", &env.root.join("big.bin").to_string_lossy(), Some("test"))
                .map(|_| ())
        })
        .unwrap();
    match agentgate_lib::cleanup::scope_api::reusable_snapshot(
        shared,
        &resolved,
        generation,
        1024 * 1024,
    ) {
        Err("INVENTORY_VERSION_CHANGED") => {}
        Err(other) => panic!("expected revision invalidation, got error {other}"),
        Ok(_) => panic!("expected revision invalidation, got a reusable snapshot"),
    }

    // Restore protections by removing the test rule, then change a threshold
    // directly (no generation bump): configuration revision must invalidate.
    let rules = shared.load_rules().unwrap();
    for rule in rules {
        if rule.kind == "path" && rule.value.contains("big.bin") {
            manager.protections_remove(&rule.id).unwrap();
        }
    }
    // protections_remove bumped the generation; re-prepare to get a fresh
    // snapshot bound to the current generation, then mutate config only.
    let scope = ScanScope {
        kind: muxlayer_cleanup::scope::ScanScopeKind::Directories,
        volumes: Vec::new(),
        directories: vec![env.home.to_string_lossy().into_owned()],
        exclusions: vec![env.root.join("excluded-project").to_string_lossy().into_owned()],
    };
    let scope_json = serde_json::to_string(&scope).unwrap();
    let _ = unified::prepare_shared_inventory(
        &manager,
        Some(scope_json),
        None,
        Some(1024 * 1024),
    )
    .unwrap();
    let snap = shared.scan_snapshot.lock().unwrap().clone().unwrap();
    let resolved = snap.resolved.clone();
    let generation = shared.generation();
    let mut settings = shared.load_settings().unwrap();
    settings.large_file_threshold_mb = 2;
    shared
        .with_conn(|c| store::save_settings(c, &settings))
        .unwrap();
    match agentgate_lib::cleanup::scope_api::reusable_snapshot(
        shared,
        &resolved,
        generation,
        1024 * 1024,
    ) {
        Err("INVENTORY_VERSION_CHANGED") => {}
        Err(other) => panic!("expected configuration revision invalidation, got error {other}"),
        Ok(_) => panic!("expected configuration revision invalidation, got a reusable snapshot"),
    }
}

/// R9-091: an unrelated small file change re-derives Disk only; Large,
/// Dupes, Developer and Smart are proven unaffected from the bounded
/// ChangeSet and reuse their caches. A project file change re-runs Developer.
#[test]
fn unrelated_file_change_skips_unaffected_modules() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = setup_fixture();
    std::env::set_var("HOME", &env.home);
    // Keep the smart temp root outside the fixture HOME so an unrelated
    // Documents change is genuinely outside every smart rule root.
    let isolated_tmp = env.home.parent().unwrap().join("isolated-tmp");
    fs::create_dir_all(&isolated_tmp).unwrap();
    let tmpdir_guard = EnvGuard::capture("TMPDIR");
    tmpdir_guard.set(&isolated_tmp);
    let pool = agentgate_lib::storage::db::init_database(&env.data).unwrap();
    let manager = CleanupManager::new_headless(pool, env.data.clone()).unwrap();
    let scope = ScanScope {
        kind: muxlayer_cleanup::scope::ScanScopeKind::Directories,
        volumes: Vec::new(),
        directories: vec![env.home.to_string_lossy().into_owned()],
        exclusions: vec![env.root.join("excluded-project").to_string_lossy().into_owned()],
    };
    let scope_json = serde_json::to_string(&scope).unwrap();
    let mut settings = manager.shared_state().load_settings().unwrap();
    settings.large_file_threshold_mb = 1;
    settings.duplicate_min_size_mb = 1;
    settings.scan_scope_json = scope_json.clone();
    manager
        .shared_state()
        .with_conn(|c| store::save_settings(c, &settings))
        .unwrap();
    let _ = start_unified(&manager, &env, true);
    let status = wait_done(&manager, Duration::from_secs(90));
    assert_eq!(status.state, "completed", "{:?} {:?}", status.error_code, status.error_message);
    let before_files = diskj::disk_state(manager.shared_state())
        .unwrap()
        .meta
        .map(|m| m.total_files)
        .unwrap_or(0);
    // Settle any first-run tool probe events, then establish a clean cache.
    for _ in 0..4 {
        let _ = start_unified(&manager, &env, false);
        let st = wait_done(&manager, Duration::from_secs(30));
        if st.metrics.modules_skipped_unchanged {
            break;
        }
    }
    unified::ensure_monitor_started(&manager);
    // Unrelated small file outside project and smart roots.
    fs::create_dir_all(env.home.join("Documents")).unwrap();
    fs::write(env.home.join("Documents/note.txt"), b"hello").unwrap();
    // Let FSEvents deliver, then explicitly consume any remaining event so
    // the pending ChangeSet is deterministic regardless of timing.
    std::thread::sleep(Duration::from_millis(800));
    let _ = unified::refresh_index_explicit(&manager, Some(scope_json.clone())).unwrap();
    let _ = start_unified(&manager, &env, false);
    let status = wait_done(&manager, Duration::from_secs(60));
    assert_eq!(status.state, "completed", "{:?} {:?}", status.error_code, status.error_message);
    assert_eq!(status.modules["disk"].state, "done");
    for m in ["large", "dupes", "dev", "smart"] {
        assert_eq!(
            status.modules[m].state, "skipped",
            "module {m} must be skipped for an unrelated small file: {:?}",
            status.modules[m]
        );
        assert_eq!(
            status.modules[m].message.as_deref(),
            Some("unaffected_by_changes"),
            "module {m}: {:?}",
            status.modules[m]
        );
    }
    let after_files = diskj::disk_state(manager.shared_state())
        .unwrap()
        .meta
        .map(|m| m.total_files)
        .unwrap_or(0);
    assert_eq!(after_files, before_files + 1, "Disk still reflects the new file");

    // Now change a file inside a project: Developer must re-run.
    fs::write(env.root.join("nodeapp/src/index.js"), vec![9u8; 4096]).unwrap();
    std::thread::sleep(Duration::from_millis(800));
    let _ = unified::refresh_index_explicit(&manager, Some(scope_json.clone())).unwrap();
    let _ = start_unified(&manager, &env, false);
    let status = wait_done(&manager, Duration::from_secs(60));
    assert_eq!(status.state, "completed", "{:?} {:?}", status.error_code, status.error_message);
    assert_ne!(
        status.modules["dev"].state, "skipped",
        "project file change must re-run Developer: {:?}",
        status.modules["dev"]
    );
    assert_eq!(status.modules["dev"].state, "done");
}
