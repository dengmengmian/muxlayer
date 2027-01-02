use std::fs;
use std::path::Path;
use std::time::{Duration, SystemTime};

use muxlayer_cleanup::access;
use muxlayer_cleanup::inventory_source::InventorySource;
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::rules::{
    scan_smart_cancellable, scan_smart_with_source, SmartInput, SmartScan, SmartScope,
};
use muxlayer_cleanup::scan::{scan, scan_with_source, ScanOptions};
use muxlayer_index::db::IndexDb;
use muxlayer_index::inventory_source::IndexInventorySource;
use muxlayer_index::query;
use muxlayer_index::sync::build_full_index;
use muxlayer_index::writer::ScopeSpec;
use std::sync::{Mutex, OnceLock};
use tempfile::TempDir;

fn access_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: OnceLock<Mutex<()>> = OnceLock::new();
    LOCK.get_or_init(|| Mutex::new(()))
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn set_old_mtime(path: &Path) {
    let old = SystemTime::now() - Duration::from_secs(40 * 86_400);
    let f = fs::File::open(path).unwrap();
    f.set_times(fs::FileTimes::new().set_modified(old)).unwrap();
}

fn index_root(root: &Path) -> (TempDir, IndexDb, String) {
    let db_dir = TempDir::new().unwrap();
    let db_path = db_dir.path().join("inventory.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(root);
    build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
    (db_dir, db, spec.scope_fingerprint)
}

fn smart_input<'a>(
    home: &'a Path,
    temp: &'a Path,
    policy: &'a ProtectionPolicy,
) -> SmartInput<'a> {
    SmartInput {
        home,
        temp_dir: temp,
        installed_apps: &[],
        running: &[],
        running_known: true,
        policy,
        now_ms: 1_800_000_000_000,
        temp_min_age_days: 7,
        temp_dir_min_age_days: 30,
        log_min_age_days: 7,
        crash_min_age_days: 7,
        scope: &SmartScope {
            temp: true,
            app_cache: true,
            cache_generic: true,
            logs: true,
            crash_reports: true,
            browser_cache: true,
            installers: true,
            leftovers: true,
        },
    }
}

fn smart_signature(scan: &SmartScan) -> Vec<(String, String, String, bool, bool, bool, u64)> {
    let mut v: Vec<_> = scan
        .items
        .iter()
        .map(|i| {
            (
                i.rule_id.clone(),
                i.path.clone(),
                i.kind.clone(),
                i.selectable,
                i.blocked,
                i.protected,
                i.allocated_bytes,
            )
        })
        .collect();
    v.sort();
    v
}

#[test]
fn smart_rules_match_fs_reference_without_directory_enumeration() {
    let _guard = access_lock();
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap().join("home");
    fs::create_dir_all(home.join("Library/Caches/Homebrew")).unwrap();
    fs::write(home.join("Library/Caches/Homebrew/brew.tar.gz"), vec![1u8; 4096]).unwrap();
    fs::create_dir_all(home.join("Library/Caches/com.orphan.app")).unwrap();
    fs::write(home.join("Library/Caches/com.orphan.app/data.bin"), vec![2u8; 2048]).unwrap();
    fs::create_dir_all(home.join("Downloads")).unwrap();
    fs::write(home.join("Downloads/app.dmg"), vec![3u8; 3000]).unwrap();
    fs::create_dir_all(home.join("Library/Logs/DiagnosticReports")).unwrap();
    let crash = home.join("Library/Logs/DiagnosticReports/crash.ips");
    fs::write(&crash, b"crash").unwrap();
    set_old_mtime(&crash);
    fs::create_dir_all(home.join("Library/Application Support/Google/Chrome/Default/Cache")).unwrap();
    fs::write(
        home.join("Library/Application Support/Google/Chrome/Default/Cache/c1"),
        vec![4u8; 1500],
    )
    .unwrap();
    let temp = home.join("usertmp");
    fs::create_dir_all(temp.join("old-dir")).unwrap();
    let old_file = temp.join("old.tmp");
    fs::write(&old_file, vec![5u8; 1000]).unwrap();
    set_old_mtime(&old_file);
    let old_dir_file = temp.join("old-dir/inside");
    fs::write(&old_dir_file, vec![6u8; 1200]).unwrap();
    set_old_mtime(&old_dir_file);
    set_old_mtime(&temp.join("old-dir"));

    let (_dbdir, db, fp) = index_root(&home);
    let policy = ProtectionPolicy::new(&[], &[]);
    let input = smart_input(&home, &temp, &policy);
    let reference = scan_smart_cancellable(&input, &|| false);

    let conn = IndexDb::open_reader(db.path().unwrap()).unwrap();
    let source = IndexInventorySource::new(conn, &[fp]).unwrap();
    access::set_diagnostic(true);
    access::reset();
    let derived = scan_smart_with_source(&input, &source, &|| false);
    let snap = access::snapshot();
    assert_eq!(
        snap.consumer_directory_visits.get("smart").copied().unwrap_or(0),
        0,
        "inventory-backed smart scan must not enumerate directories: {snap:?}"
    );
    assert_eq!(snap.directory_enumeration_sessions, 0, "no base enumeration: {snap:?}");
    assert!(snap.index_queries > 0);

    let a = smart_signature(&reference);
    let b = smart_signature(&derived);
    assert_eq!(a, b, "smart items differ\nfs={a:#?}\nidx={b:#?}");
    assert!(!derived.items.is_empty());
    // Key rules must be represented in the inventory result.
    for rule in [
        "smart.cache_generic.v1",
        "smart.installers.v1",
        "smart.crash_reports.v1",
        "smart.browser_cache.chrome.v1",
        "smart.leftovers.v1",
        "smart.user_temp.files.v1",
        "smart.user_temp.dirs.v1",
    ] {
        assert!(
            derived.items.iter().any(|i| i.rule_id == rule),
            "missing rule {rule}: {:?}",
            derived.items.iter().map(|i| &i.rule_id).collect::<Vec<_>>()
        );
    }
    assert!(derived.items.iter().filter(|i| i.rule_id == "smart.installers.v1").all(|i| !i.default_selected));
}

#[test]
fn developer_discovery_sizing_and_ecosystem_match_fs_reference_without_walkdir() {
    let _guard = access_lock();
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap().join("root");
    // Node project
    fs::create_dir_all(root.join("nodeapp/src")).unwrap();
    fs::create_dir_all(root.join("nodeapp/node_modules/dep")).unwrap();
    fs::write(root.join("nodeapp/package.json"), "{\"name\":\"nodeapp\"}").unwrap();
    fs::write(root.join("nodeapp/package-lock.json"), "{}").unwrap();
    fs::write(root.join("nodeapp/src/index.js"), vec![1u8; 1234]).unwrap();
    fs::write(root.join("nodeapp/node_modules/dep/index.js"), vec![2u8; 4096]).unwrap();
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(
            "../dep/index.js",
            root.join("nodeapp/node_modules/dep-link.js"),
        )
        .unwrap();
    }
    // Python project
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
    fs::write(root.join("swiftapp/.build/debug/bin"), vec![3u8; 2048]).unwrap();

    let (_dbdir, db, fp) = index_root(&root);
    let options = ScanOptions {
        scan_id: "dev-test".to_string(),
        generation: 1,
        roots: vec![root.clone()],
        authorized_roots: Some(vec![root.clone()]),
        user_rules: Vec::new(),
        extra_protected: Vec::new(),
        keep_days: 0,
        now_ms: 1_800_000_000_000,
        scan_concurrency: 2,
        active_tasks: Vec::new(),
        global_cache_env: None,
        discover_authorized_roots: false,
        home_dir: Some(root.clone()),
    };
    let reference = scan(&options, &|| false, &mut |_| {});
    assert_eq!(reference.state, muxlayer_cleanup::types::ScanState::Completed);
    assert_eq!(reference.projects.len(), 3, "{:?}", reference.projects.iter().map(|p| &p.path).collect::<Vec<_>>());

    let conn = IndexDb::open_reader(db.path().unwrap()).unwrap();
    let source = IndexInventorySource::new(conn, &[fp]).unwrap();
    access::set_diagnostic(true);
    access::reset();
    let derived = scan_with_source(&options, Some(&source), &|| false, &mut |_| {}, &mut |_| {});
    let snap = access::snapshot();
    assert_eq!(derived.state, muxlayer_cleanup::types::ScanState::Completed);
    assert_eq!(
        snap.consumer_directory_visits.get("developer").copied().unwrap_or(0),
        0,
        "inventory-backed developer scan must not enumerate directories: {snap:?}"
    );
    assert_eq!(snap.directory_enumeration_sessions, 0, "{snap:?}");

    let mut ref_projects: Vec<_> = reference
        .projects
        .iter()
        .map(|p| (p.path.clone(), p.total_bytes, p.build_bytes, p.deps_bytes, p.source_bytes, p.other_bytes, p.kinds.clone()))
        .collect();
    let mut new_projects: Vec<_> = derived
        .projects
        .iter()
        .map(|p| (p.path.clone(), p.total_bytes, p.build_bytes, p.deps_bytes, p.source_bytes, p.other_bytes, p.kinds.clone()))
        .collect();
    ref_projects.sort_by(|a, b| a.0.cmp(&b.0));
    new_projects.sort_by(|a, b| a.0.cmp(&b.0));
    assert_eq!(ref_projects, new_projects, "project discovery/sizing mismatch");

    let mut ref_assets: Vec<_> = reference
        .asset_candidates
        .values()
        .map(|a| (a.kind.clone(), a.path.clone(), a.allocated_bytes, a.cleanable, a.default_selected, a.reasons.clone()))
        .collect();
    let mut new_assets: Vec<_> = derived
        .asset_candidates
        .values()
        .map(|a| (a.kind.clone(), a.path.clone(), a.allocated_bytes, a.cleanable, a.default_selected, a.reasons.clone()))
        .collect();
    ref_assets.sort();
    new_assets.sort();
    assert_eq!(ref_assets, new_assets, "ecosystem asset mismatch");
    assert!(new_assets.iter().any(|a| a.0 == "node_modules"));
    assert!(new_assets.iter().any(|a| a.0 == "python_venv"));
    assert!(new_assets.iter().any(|a| a.0 == "python_cache"));
    assert!(new_assets.iter().any(|a| a.0 == "swift_build"));
    // Live execution-time tree verification must accept every cleanable
    // project asset snapshot produced from the shared inventory.
    let sec_policy = ProtectionPolicy::new(&[], &[]);
    let roots = vec![root.clone()];
    for asset in derived.asset_candidates.values() {
        if asset.cleanable && asset.scope == "project" {
            muxlayer_cleanup::ecosystem::revalidate_asset_tree(asset, &sec_policy, &roots, &[])
                .unwrap_or_else(|e| panic!("asset {} failed live revalidation: {e:?}", asset.path));
        }
    }
    // Execution-time secure deletion must succeed against the index-derived
    // snapshot (including nested dirs and symlinks), not abort on size/blocks.
    let nm_asset = derived
        .asset_candidates
        .values()
        .find(|a| a.kind == "node_modules")
        .expect("node_modules asset");
    let target = &nm_asset.targets[0];
    let outcome = muxlayer_cleanup::tree::delete_tree(
        Path::new(&target.path),
        &target.snapshot,
        &|| false,
    );
    assert_eq!(
        outcome.status,
        muxlayer_cleanup::types::OutcomeStatus::Completed,
        "secure delete failed: {outcome:?}"
    );
    assert!(!Path::new(&target.path).exists());
    let _ = query::list_scopes;
}

#[test]
fn rust_project_discovery_and_sizing_use_shared_inventory() {
    let _guard = access_lock();
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap().join("root");
    fs::create_dir_all(root.join("rustapp/src")).unwrap();
    fs::write(
        root.join("rustapp/Cargo.toml"),
        "[package]\nname = \"rustapp\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(root.join("rustapp/src/main.rs"), "fn main() {}\n").unwrap();
    let (_dbdir, db, fp) = index_root(&root);
    let options = ScanOptions {
        scan_id: "rust-source-test".to_string(),
        generation: 1,
        roots: vec![root.clone()],
        authorized_roots: Some(vec![root.clone()]),
        user_rules: Vec::new(),
        extra_protected: Vec::new(),
        keep_days: 0,
        now_ms: 1_800_000_000_000,
        scan_concurrency: 2,
        active_tasks: Vec::new(),
        global_cache_env: None,
        discover_authorized_roots: false,
        home_dir: Some(root.clone()),
    };
    let conn = IndexDb::open_reader(db.path().unwrap()).unwrap();
    let source = IndexInventorySource::new(conn, &[fp]).unwrap();
    access::set_diagnostic(true);
    access::reset();
    let derived = scan_with_source(&options, Some(&source), &|| false, &mut |_| {}, &mut |_| {});
    let snap = access::snapshot();
    assert_eq!(derived.projects.len(), 1, "{:?}", derived.projects.iter().map(|p| &p.path).collect::<Vec<_>>());
    assert_eq!(derived.projects[0].kind, muxlayer_cleanup::types::ProjectKind::Rust);
    assert!(derived.projects[0].rust.is_some());
    assert_eq!(
        snap.consumer_directory_visits.get("developer").copied().unwrap_or(0),
        0,
        "rust inventory scan must not enumerate directories: {snap:?}"
    );
    let expected = 3u64; // Cargo.toml, Cargo.lock if generated, src/main.rs
    let total = derived.projects[0].total_bytes;
    assert!(total >= 4096 * 2, "project sized: {total}");
    let _ = expected;
}

fn demo_app() -> muxlayer_cleanup::app::AppInfo {
    muxlayer_cleanup::app::AppInfo {
        id: "app-demo".to_string(),
        name: "Demo".to_string(),
        bundle_id: Some("com.example.demo".to_string()),
        version: None,
        build_version: None,
        path: "/Applications/Demo.app".to_string(),
        bundle_dir: "/Applications".to_string(),
        is_system: false,
        is_self: false,
        is_running: false,
        running_known: true,
        size: muxlayer_cleanup::app::AppSize {
            allocated_bytes: 0,
            logical_bytes: 0,
            files: 0,
            size_known: true,
        },
        signed: None,
        team_id: None,
        signer: None,
        source: "test".to_string(),
        source_detail: None,
        last_used_ms: None,
        official_uninstall: false,
        official_reasons: Vec::new(),
        incomplete_bundle: false,
        has_mas_receipt: false,
        sensitive: false,
        protected: false,
        protected_reason: None,
        blocked_reasons: Vec::new(),
        uninstallable: true,
        batch_eligible: true,
        same_bundle_copies: Vec::new(),
        evidence_state: muxlayer_cleanup::app::ApplicationEvidenceState::Discovered,
    }
}

#[test]
fn smart_app_cache_and_log_rules_preserve_guards_from_inventory() {
    let _guard = access_lock();
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap().join("home");
    let cache_dir = home.join("Library/Caches/com.example.demo");
    fs::create_dir_all(&cache_dir).unwrap();
    fs::write(cache_dir.join("cache.bin"), vec![1u8; 4096]).unwrap();
    let logs_dir = home.join("Library/Logs/com.example.demo");
    fs::create_dir_all(&logs_dir).unwrap();
    let log = logs_dir.join("old.log");
    fs::write(&log, b"old log line\n").unwrap();
    set_old_mtime(&log);
    let temp = home.join("usertmp");
    fs::create_dir_all(&temp).unwrap();

    let (_dbdir, db, fp) = index_root(&home);
    let policy = ProtectionPolicy::new(&[], &[]);
    let apps = vec![demo_app()];
    let running: Vec<muxlayer_cleanup::app::RunningApp> = Vec::new();
    let scope = SmartScope {
        temp: false,
        app_cache: true,
        cache_generic: false,
        logs: true,
        crash_reports: false,
        browser_cache: false,
        installers: false,
        leftovers: false,
    };
    let input = SmartInput {
        home: &home,
        temp_dir: &temp,
        installed_apps: &apps,
        running: &running,
        running_known: true,
        policy: &policy,
        now_ms: 1_800_000_000_000,
        temp_min_age_days: 7,
        temp_dir_min_age_days: 30,
        log_min_age_days: 7,
        crash_min_age_days: 7,
        scope: &scope,
    };
    let reference = scan_smart_cancellable(&input, &|| false);
    let conn = IndexDb::open_reader(db.path().unwrap()).unwrap();
    let source = IndexInventorySource::new(conn, &[fp]).unwrap();
    access::set_diagnostic(true);
    access::reset();
    let derived = scan_smart_with_source(&input, &source, &|| false);
    let snap = access::snapshot();
    assert_eq!(snap.consumer_directory_visits.get("smart").copied().unwrap_or(0), 0);
    assert_eq!(smart_signature(&reference), smart_signature(&derived));
    let app_cache = derived.items.iter().find(|i| i.rule_id == "smart.app_cache.v1").unwrap();
    assert!(app_cache.default_selected, "tier A app cache default when app idle");
    assert!(!app_cache.blocked && app_cache.selectable);
    let log_item = derived.items.iter().find(|i| i.rule_id == "smart.app_logs.v1").unwrap();
    assert!(!log_item.default_selected, "logs are never default selected");
    assert!(log_item.selectable);

    // Running app: cache blocked, log blocked, default selection cleared.
    let running = vec![muxlayer_cleanup::app::RunningApp {
        bundle_id: Some("com.example.demo".to_string()),
        path: None,
    }];
    let input_running = SmartInput {
        running: &running,
        ..input
    };
    let blocked = scan_smart_with_source(&input_running, &source, &|| false);
    let cache_blocked = blocked.items.iter().find(|i| i.rule_id == "smart.app_cache.v1").unwrap();
    assert!(cache_blocked.blocked);
    assert!(!cache_blocked.selectable && !cache_blocked.default_selected);
    let log_blocked = blocked.items.iter().find(|i| i.rule_id == "smart.app_logs.v1").unwrap();
    assert!(log_blocked.blocked && !log_blocked.selectable);
}

#[test]
fn inventory_source_reads_one_fixed_generation_while_writer_publishes_next() {
    let _guard = access_lock();
    let tmp = TempDir::new().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let root = base.join("root");
    fs::create_dir_all(root.join("sub")).unwrap();
    fs::write(root.join("sub/a.txt"), b"a").unwrap();
    let db_path = base.join("snapshot.sqlite");
    let mut db = IndexDb::open(&db_path).unwrap();
    let spec = ScopeSpec::for_root(&root);
    build_full_index(&mut db, &spec, 2, None, "{}", None).unwrap();
    let old_gen: i64 = db
        .conn
        .query_row(
            "SELECT active_generation FROM index_scopes WHERE scope_fingerprint = ?1",
            [&spec.scope_fingerprint],
            |r| r.get(0),
        )
        .unwrap();
    drop(db);

    let reader = IndexDb::open_reader(&db_path).unwrap();
    let source = IndexInventorySource::new(reader, &[spec.scope_fingerprint.clone()]).unwrap();
    let before = source.list_dir(&root).unwrap();
    assert!(before.iter().any(|e| e.name == "sub"));
    let version = source.inventory_version().unwrap();
    assert_eq!(version.scopes[0].generation, old_gen as u64);

    // Publish a new generation while the source holds its read transaction.
    let mut writer = IndexDb::open(&db_path).unwrap();
    fs::write(root.join("sub/b.txt"), b"b").unwrap();
    build_full_index(&mut writer, &spec, 2, None, "{}", None).unwrap();
    let new_gen: i64 = writer
        .conn
        .query_row(
            "SELECT active_generation FROM index_scopes WHERE scope_fingerprint = ?1",
            [&spec.scope_fingerprint],
            |r| r.get(0),
        )
        .unwrap();
    assert!(new_gen > old_gen);

    // The open source still observes exactly its fixed generation.
    let after = source.list_dir(&root).unwrap();
    let sub_before = before.iter().find(|e| e.name == "sub").unwrap();
    let sub_after = after.iter().find(|e| e.name == "sub").unwrap();
    assert_eq!(sub_before.facts.files, sub_after.facts.files);
    assert_eq!(
        source.summary(&root.join("sub/b.txt")).kind,
        "",
        "new file from later generation must not appear in fixed read"
    );
    assert!(!muxlayer_index::derive::verify_inventory_version(
        &writer.conn,
        &version
    )
    .unwrap());
    drop(source);
    // A fresh source sees the new generation.
    let reader2 = IndexDb::open_reader(&db_path).unwrap();
    let source2 = IndexInventorySource::new(reader2, &[spec.scope_fingerprint.clone()]).unwrap();
    assert_eq!(source2.summary(&root.join("sub/b.txt")).kind, "file");
}
