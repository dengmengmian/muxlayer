//! Batch A.1.2: incremental business updates across all five modules.
//!
//! Each scenario performs a real file change, lets the production coordinator
//! consume it through the persistent index, and verifies both the expected
//! module invalidation (unaffected modules are reused) and the final parity
//! with a fresh full scan.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use agentgate_lib::cleanup::diskj;
use agentgate_lib::cleanup::dupesj;
use agentgate_lib::cleanup::largej;
use agentgate_lib::cleanup::manager::CleanupManager;
use agentgate_lib::cleanup::smart_api;
use agentgate_lib::cleanup::store;
use agentgate_lib::cleanup::unified;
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
    fn set(&self, value: &Path) {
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

struct Fixture {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    scope_json: String,
}

fn setup() -> Fixture {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let home = base.join("home");
    let data = base.join("appdata");
    fs::create_dir_all(&data).unwrap();
    let isolated_tmp = base.join("isolated-tmp");
    fs::create_dir_all(&isolated_tmp).unwrap();
    let _ = isolated_tmp;
    fs::create_dir_all(home.join("work/app/node_modules/dep")).unwrap();
    fs::create_dir_all(home.join("work/app/src")).unwrap();
    fs::write(home.join("work/app/package.json"), "{\"name\":\"app\"}").unwrap();
    fs::write(home.join("work/app/package-lock.json"), "{}").unwrap();
    fs::write(home.join("work/app/src/index.js"), vec![1u8; 4096]).unwrap();
    fs::write(home.join("work/app/node_modules/dep/index.js"), vec![2u8; 8192]).unwrap();
    fs::create_dir_all(home.join("data")).unwrap();
    fs::create_dir_all(home.join("Downloads")).unwrap();
    fs::create_dir_all(home.join("Library/Caches/Homebrew")).unwrap();
    let a = vec![3u8; 2 * 1024 * 1024];
    fs::write(home.join("data/dup-a.bin"), &a).unwrap();
    fs::write(home.join("data/dup-b.bin"), &a).unwrap();
    fs::write(home.join("data/large.bin"), vec![4u8; 2 * 1024 * 1024]).unwrap();
    fs::write(home.join("Downloads/old.dmg"), vec![5u8; 4096]).unwrap();
    fs::write(
        home.join("Library/Caches/Homebrew/brew.tar.gz"),
        vec![6u8; 4096],
    )
    .unwrap();
    std::env::set_var("HOME", &home);
    let scope = ScanScope::directories(vec![home.to_string_lossy().into_owned()]);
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
    settings.large_file_threshold_mb = 1;
    settings.duplicate_min_size_mb = 1;
    settings.scan_scope_json = fx.scope_json.clone();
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
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn scan(manager: &std::sync::Arc<CleanupManager>, fx: &Fixture, force: bool) -> unified::UnifiedStatus {
    let _ = unified::start_unified_scan(manager.clone(), Some(fx.scope_json.clone()), force).unwrap();
    wait_done(manager, Duration::from_secs(120))
}

fn apply_change(
    manager: &std::sync::Arc<CleanupManager>,
    fx: &Fixture,
) -> unified::UnifiedStatus {
    std::thread::sleep(Duration::from_millis(700));
    let _ = unified::refresh_index_explicit(manager, Some(fx.scope_json.clone())).unwrap();
    scan(manager, fx, false)
}

fn assert_states(status: &unified::UnifiedStatus, expected: &[(&str, &str)]) {
    assert_eq!(
        status.state, "completed",
        "error={:?} msg={:?}",
        status.error_code, status.error_message
    );
    for (module, want) in expected {
        let got = status.modules.get(*module).unwrap_or_else(|| panic!("missing {module}"));
        assert_eq!(
            got.state, *want,
            "module {module}: {got:?}; reasons={:?}; changeset=({},{},{},trunc={},inval={},max={},unknown={})",
            status.metrics.module_reuse_reasons,
            status.metrics.changeset_added,
            status.metrics.changeset_removed,
            status.metrics.changeset_updated,
            status.metrics.changeset_truncated,
            status.metrics.changeset_invalidated_subtrees,
            status.metrics.changes.invalidated_subtree_max_file_bytes,
            status.metrics.changes.invalidated_subtree_unknown_size,
        );
    }
}

fn fresh_full(fx: &Fixture) -> std::sync::Arc<CleanupManager> {
    let data = fx.home.parent().unwrap().join("fresh-appdata");
    let _ = fs::remove_dir_all(&data);
    fs::create_dir_all(&data).unwrap();
    let manager = manager_for(fx, &data);
    let status = scan(&manager, fx, true);
    assert_eq!(
        status.state, "completed",
        "fresh scan failed: {:?} {:?}",
        status.error_code, status.error_message
    );
    manager
}

#[test]
fn five_modules_update_incrementally_and_match_full_scan() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = setup();
    let tmp_guard = EnvGuard::capture("TMPDIR");
    tmp_guard.set(&fx.home.parent().unwrap().join("isolated-tmp"));
    let manager = manager_for(&fx, &fx.data);

    let status = scan(&manager, &fx, true);
    assert_states(
        &status,
        &[
            ("disk", "done"),
            ("large", "done"),
            ("dupes", "done"),
            ("dev", "done"),
            ("smart", "done"),
        ],
    );
    // Settle first-run tool-probe events and reach a clean no-change state.
    let mut settled = false;
    for _ in 0..5 {
        let st = scan(&manager, &fx, false);
        if st.metrics.modules_skipped_unchanged {
            settled = true;
            break;
        }
    }
    assert!(settled, "no-change rescan should reach the cache fast path");
    unified::ensure_monitor_started(&manager);

    // A: add a large unique file under data/ (outside project and smart roots).
    fs::write(fx.home.join("data/newlarge.bin"), vec![7u8; 1536 * 1024]).unwrap();
    let st = apply_change(&manager, &fx);
    assert_states(
        &st,
        &[
            ("disk", "done"),
            ("large", "done"),
            ("dupes", "done"),
            ("dev", "skipped"),
            ("smart", "skipped"),
        ],
    );
    let large = largej::large_view(manager.shared_state(), None).unwrap();
    assert!(large.query.items.iter().any(|f| f.path.ends_with("newlarge.bin")));

    // B: change duplicate content while keeping the same size -> dupes re-run.
    fs::write(fx.home.join("data/dup-b.bin"), vec![8u8; 2 * 1024 * 1024]).unwrap();
    let st = apply_change(&manager, &fx);
    assert_states(
        &st,
        &[
            ("disk", "done"),
            ("large", "done"),
            ("dupes", "done"),
            ("dev", "skipped"),
            ("smart", "skipped"),
        ],
    );
    let dupes = dupesj::dupes_view(manager.shared_state(), 0, 50, None).unwrap();
    assert_eq!(dupes.total_groups, 0, "changed copy must break the group");

    // C: new installer under Downloads -> smart re-runs; others stay cached.
    let smart_before = smart_api::smart_view(manager.shared_state())
        .unwrap()
        .scan
        .map(|s| s.items.len())
        .unwrap_or(0);
    fs::write(fx.home.join("Downloads/new.dmg"), vec![9u8; 4096]).unwrap();
    let st = apply_change(&manager, &fx);
    assert_states(
        &st,
        &[
            ("disk", "done"),
            ("large", "skipped"),
            ("dupes", "skipped"),
            ("dev", "skipped"),
            ("smart", "done"),
        ],
    );
    let smart_after = smart_api::smart_view(manager.shared_state())
        .unwrap()
        .scan
        .map(|s| s.items.len())
        .unwrap_or(0);
    assert_eq!(smart_after, smart_before + 1, "new installer becomes a smart item");

    // D: project source change -> developer re-runs; smart/large/dupes cached.
    fs::write(fx.home.join("work/app/src/index.js"), vec![10u8; 4096]).unwrap();
    let st = apply_change(&manager, &fx);
    assert_states(
        &st,
        &[
            ("disk", "done"),
            ("large", "skipped"),
            ("dupes", "skipped"),
            ("dev", "done"),
            ("smart", "skipped"),
        ],
    );

    // E: delete a duplicate/large file -> large + dupes re-run, dev/smart cached.
    fs::remove_file(fx.home.join("data/dup-b.bin")).unwrap();
    let st = apply_change(&manager, &fx);
    assert_states(
        &st,
        &[
            ("disk", "done"),
            ("large", "done"),
            ("dupes", "done"),
            ("dev", "skipped"),
            ("smart", "skipped"),
        ],
    );

    // Final parity with an independent fresh full scan.
    let fresh = fresh_full(&fx);
    let inc_disk = diskj::disk_state(manager.shared_state()).unwrap().meta.unwrap();
    let full_disk = diskj::disk_state(fresh.shared_state()).unwrap().meta.unwrap();
    assert_eq!(inc_disk.total_files, full_disk.total_files, "disk file parity");
    assert_eq!(inc_disk.total_dirs, full_disk.total_dirs, "disk dir parity");
    assert_eq!(
        inc_disk.total_allocated_bytes, full_disk.total_allocated_bytes,
        "disk allocated parity"
    );

    let inc_large = largej::large_view(manager.shared_state(), None).unwrap();
    let full_large = largej::large_view(fresh.shared_state(), None).unwrap();
    assert_eq!(inc_large.total_found, full_large.total_found, "large parity");
    let large_fields = |v: &largej::LargeView| -> Vec<serde_json::Value> {
        v.query
            .items
            .iter()
            .map(|f| {
                serde_json::json!({
                    "path": f.path,
                    "sizeBytes": f.size_bytes,
                    "logicalBytes": f.logical_bytes,
                    "blocks": f.blocks,
                    "nlink": f.nlink,
                    "dev": f.dev,
                    "ino": f.ino,
                    "inoHi": f.ino_hi,
                    "protected": f.protected,
                    "selectable": f.selectable,
                })
            })
            .collect()
    };
    assert_eq!(large_fields(&inc_large), large_fields(&full_large), "full large candidate parity");

    let inc_dupes = dupesj::dupes_view(manager.shared_state(), 0, 50, None).unwrap();
    let full_dupes = dupesj::dupes_view(fresh.shared_state(), 0, 50, None).unwrap();
    assert_eq!(inc_dupes.total_groups, full_dupes.total_groups, "dupes group parity");
    assert_eq!(
        inc_dupes.reclaimable_estimated_bytes, full_dupes.reclaimable_estimated_bytes,
        "dupes reclaimable parity"
    );
    let dupes_fields = |v: &dupesj::DupesView| -> Vec<serde_json::Value> {
        v.groups
            .iter()
            .map(|g| {
                serde_json::json!({
                    "sha256": g.sha256,
                    "sizeBytes": g.size_bytes,
                    "totalLogicalBytes": g.total_logical_bytes,
                    "totalAllocatedBytes": g.total_allocated_bytes,
                    "reclaimable": g.reclaimable_estimated_bytes,
                    "cloneUncertain": g.clone_uncertain,
                    "keepIndex": g.keep_index,
                    "copies": g.copies.iter().map(|c| serde_json::json!({
                        "path": c.path,
                        "sizeBytes": c.size_bytes,
                        "allocatedBytes": c.allocated_bytes,
                        "dev": c.identity.dev,
                        "ino": c.identity.ino,
                        "inoHi": c.identity.ino_hi,
                        "nlink": c.identity.nlink,
                        "selectable": c.selectable,
                        "recommendedKeep": c.recommended_keep,
                        "hardlinkPaths": c.hardlink_paths,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect()
    };
    assert_eq!(dupes_fields(&inc_dupes), dupes_fields(&full_dupes), "full dupes group/copy parity");

    let inc_dev: serde_json::Value =
        serde_json::from_str(&manager.scan_result_json().unwrap()).unwrap();
    let full_dev: serde_json::Value =
        serde_json::from_str(&fresh.scan_result_json().unwrap()).unwrap();
    let project_paths = |v: &serde_json::Value| -> Vec<String> {
        let mut out: Vec<String> = v["projects"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|p| p["path"].as_str().map(|s| s.to_string()))
            .collect();
        out.sort();
        out
    };
    assert_eq!(project_paths(&inc_dev), project_paths(&full_dev), "dev project parity");
    let asset_kinds = |v: &serde_json::Value| -> BTreeMap<String, usize> {
        let mut out = BTreeMap::new();
        for a in v["assets"].as_array().unwrap() {
            if let Some(k) = a["kind"].as_str() {
                *out.entry(k.to_string()).or_insert(0) += 1;
            }
        }
        out
    };
    assert_eq!(asset_kinds(&inc_dev), asset_kinds(&full_dev), "dev asset parity");
    let asset_fields = |v: &serde_json::Value| -> Vec<serde_json::Value> {
        let mut rows: Vec<serde_json::Value> = v["assets"]
            .as_array()
            .unwrap()
            .iter()
            .map(|a| {
                serde_json::json!({
                    "path": a["path"],
                    "kind": a["kind"],
                    "ecosystem": a["ecosystem"],
                    "scope": a["scope"],
                    "allocatedBytes": a["allocatedBytes"],
                    "reclaimableBytes": a["reclaimableBytes"],
                    "sharedHardlinkBytes": a["sharedHardlinkBytes"],
                    "logicalBytes": a["logicalBytes"],
                    "files": a["files"],
                    "cleanable": a["cleanable"],
                    "defaultSelected": a["defaultSelected"],
                    "reasons": a["reasons"],
                    "risk": a["risk"],
                    "requiresRebuild": a["requiresRebuild"],
                })
            })
            .collect();
        rows.sort_by_key(|r| r.to_string());
        rows
    };
    assert_eq!(asset_fields(&inc_dev), asset_fields(&full_dev), "full dev asset parity");

    let inc_smart = smart_api::smart_view(manager.shared_state()).unwrap();
    let full_smart = smart_api::smart_view(fresh.shared_state()).unwrap();
    let rule_counts = |v: &smart_api::SmartView| -> BTreeMap<String, usize> {
        let mut out = BTreeMap::new();
        if let Some(scan) = v.scan.as_ref() {
            for item in &scan.items {
                *out.entry(item.rule_id.clone()).or_insert(0) += 1;
            }
        }
        out
    };
    assert_eq!(rule_counts(&inc_smart), rule_counts(&full_smart), "smart rule parity");
    let smart_fields = |v: &smart_api::SmartView| -> Vec<serde_json::Value> {
        let mut rows: Vec<serde_json::Value> = v
            .scan
            .as_ref()
            .map(|s| {
                s.items
                    .iter()
                    .map(|i| {
                        serde_json::json!({
                            "ruleId": i.rule_id,
                            "ruleVersion": i.rule_version,
                            "path": i.path,
                            "kind": i.kind,
                            "category": i.category,
                            "tier": i.tier,
                            "risk": i.risk,
                            "defaultSelected": i.default_selected,
                            "selectable": i.selectable,
                            "protected": i.protected,
                            "blocked": i.blocked,
                            "blockedReason": i.blocked_reason,
                            "sizeKnown": i.size_known,
                            "accessible": i.accessible,
                            "allocatedBytes": i.allocated_bytes,
                            "logicalBytes": i.logical_bytes,
                            "files": i.files,
                            "scanIdentity": i.scan_identity,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        rows.sort_by_key(|r| r.to_string());
        rows
    };
    assert_eq!(smart_fields(&inc_smart), smart_fields(&full_smart), "full smart candidate parity");
    let smart_summary = |v: &smart_api::SmartView| {
        v.scan.as_ref().map(|s| {
            serde_json::json!({
                "defaultBytes": s.default_bytes,
                "selectableBytes": s.selectable_bytes,
                "totalBytes": s.total_bytes,
                "protectedCount": s.protected_count,
                "inaccessibleCount": s.inaccessible_count,
                "blockedCount": s.blocked_count,
                "categories": s.categories.iter().map(|c| serde_json::json!({
                    "category": c.category,
                    "itemCount": c.item_count,
                    "selectableCount": c.selectable_count,
                    "defaultCount": c.default_count,
                    "defaultBytes": c.default_bytes,
                    "selectableBytes": c.selectable_bytes,
                    "totalBytes": c.total_bytes,
                })).collect::<Vec<_>>(),
            })
        })
    };
    assert_eq!(smart_summary(&inc_smart), smart_summary(&full_smart), "smart global summary parity");
}

/// R9-095: configuration changes invalidate only the modules whose inputs
/// changed, without rescanning the disk index.
#[test]
fn configuration_change_invalidates_only_affected_modules() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = setup();
    let tmp_guard = EnvGuard::capture("TMPDIR");
    tmp_guard.set(&fx.home.parent().unwrap().join("isolated-tmp"));
    let manager = manager_for(&fx, &fx.data);
    let status = scan(&manager, &fx, true);
    assert_states(
        &status,
        &[
            ("disk", "done"),
            ("large", "done"),
            ("dupes", "done"),
            ("dev", "done"),
            ("smart", "done"),
        ],
    );
    for _ in 0..5 {
        let st = scan(&manager, &fx, false);
        if st.metrics.modules_skipped_unchanged {
            break;
        }
    }
    unified::ensure_monitor_started(&manager);

    // Large threshold 1 MiB -> 2 MiB: only Large must re-run.
    let input = agentgate_lib::cleanup::manager::CleanupSettingsInput {
        keep_days: None,
        scan_concurrency: None,
        plan_ttl_minutes: None,
        large_file_threshold_mb: Some(2),
        duplicate_min_size_mb: None,
        quarantine_auto_purge_days: None,
        app_extra_dirs: None,
        smart_scope_json: None,
    };
    manager.settings_set(input).unwrap();
    let st = scan(&manager, &fx, false);
    assert_states(
        &st,
        &[
            ("disk", "done"),
            ("large", "done"),
            ("dupes", "skipped"),
            ("dev", "skipped"),
            ("smart", "skipped"),
        ],
    );
    let large = largej::large_view(manager.shared_state(), None).unwrap();
    assert!(
        large.query.items.iter().all(|f| f.size_bytes >= 2 * 1024 * 1024),
        "new 2 MiB threshold must be reflected by the re-run"
    );

    // Dupes threshold 1 MiB -> 2 MiB: only Dupes re-runs.
    let input = agentgate_lib::cleanup::manager::CleanupSettingsInput {
        keep_days: None,
        scan_concurrency: None,
        plan_ttl_minutes: None,
        large_file_threshold_mb: None,
        duplicate_min_size_mb: Some(2),
        quarantine_auto_purge_days: None,
        app_extra_dirs: None,
        smart_scope_json: None,
    };
    manager.settings_set(input).unwrap();
    let st = scan(&manager, &fx, false);
    assert_states(
        &st,
        &[
            ("disk", "done"),
            ("large", "skipped"),
            ("dupes", "done"),
            ("dev", "skipped"),
            ("smart", "skipped"),
        ],
    );
    let dupes = dupesj::dupes_view(manager.shared_state(), 0, 50, None).unwrap();
    assert_eq!(dupes.min_size_bytes, 2 * 1024 * 1024);

    // Keep days 7 -> 14: Developer and Smart re-run; Large/Dupes stay cached.
    let input = agentgate_lib::cleanup::manager::CleanupSettingsInput {
        keep_days: Some(14),
        scan_concurrency: None,
        plan_ttl_minutes: None,
        large_file_threshold_mb: None,
        duplicate_min_size_mb: None,
        quarantine_auto_purge_days: None,
        app_extra_dirs: None,
        smart_scope_json: None,
    };
    manager.settings_set(input).unwrap();
    let st = scan(&manager, &fx, false);
    assert_states(
        &st,
        &[
            ("disk", "done"),
            ("large", "skipped"),
            ("dupes", "skipped"),
            ("dev", "done"),
            ("smart", "done"),
        ],
    );
}

/// R9-101: deleting an unrelated small subtree (outside Developer/global-cache
/// and Smart roots) must not mark all modules affected; deleting a subtree
/// containing a large file invalidates only Large/Dupes.
#[test]
fn deleted_unrelated_subtree_uses_subtree_facts_for_scope() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = setup();
    let tmp_guard = EnvGuard::capture("TMPDIR");
    tmp_guard.set(&fx.home.parent().unwrap().join("isolated-tmp"));
    let scratch = fx.home.join("scratch/sub");
    fs::create_dir_all(&scratch).unwrap();
    fs::write(scratch.join("note.txt"), b"tiny").unwrap();
    let manager = manager_for(&fx, &fx.data);
    let status = scan(&manager, &fx, true);
    assert_states(
        &status,
        &[
            ("disk", "done"),
            ("large", "done"),
            ("dupes", "done"),
            ("dev", "done"),
            ("smart", "done"),
        ],
    );
    for _ in 0..5 {
        let st = scan(&manager, &fx, false);
        if st.metrics.modules_skipped_unchanged {
            break;
        }
    }
    unified::ensure_monitor_started(&manager);

    // Delete a small unrelated directory: only Disk is re-derived.
    fs::remove_dir_all(fx.home.join("scratch")).unwrap();
    let st = apply_change(&manager, &fx);
    assert_states(
        &st,
        &[
            ("disk", "done"),
            ("large", "skipped"),
            ("dupes", "skipped"),
            ("dev", "skipped"),
            ("smart", "skipped"),
        ],
    );
    assert!(st.metrics.changeset_invalidated_subtrees >= 1);
    assert!(!st.metrics.changeset_truncated, "subtree deletion alone is not truncated");

    // Delete a subtree containing a 1.5MiB file: Large/Dupes re-run, while
    // unrelated Developer/Smart caches stay valid.
    let bigdir = fx.home.join("scratch2");
    fs::create_dir_all(&bigdir).unwrap();
    fs::write(bigdir.join("big.bin"), vec![11u8; 1536 * 1024]).unwrap();
    let st = apply_change(&manager, &fx);
    assert_states(
        &st,
        &[
            ("disk", "done"),
            ("large", "done"),
            ("dupes", "done"),
            ("dev", "skipped"),
            ("smart", "skipped"),
        ],
    );
    fs::remove_dir_all(&bigdir).unwrap();
    let st = apply_change(&manager, &fx);
    assert_states(
        &st,
        &[
            ("disk", "done"),
            ("large", "done"),
            ("dupes", "done"),
            ("dev", "skipped"),
            ("smart", "skipped"),
        ],
    );
    let large = largej::large_view(manager.shared_state(), None).unwrap();
    assert!(large.query.items.iter().all(|f| !f.path.contains("scratch2/big.bin")));
}


/// An ancestor directory metadata update must not invalidate every Developer
/// project; a directory inside a project still does.
#[test]
fn ancestor_directory_update_does_not_invalidate_developer_scope() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let fx = setup();
    let tmp_guard = EnvGuard::capture("TMPDIR");
    tmp_guard.set(&fx.home.parent().unwrap().join("isolated-tmp"));
    let manager = manager_for(&fx, &fx.data);
    let st = scan(&manager, &fx, true);
    assert_eq!(st.state, "completed");

    use muxlayer_index::incremental::{ChangeEntry, ChangeSet};
    let entry = |path: String, kind: &str| ChangeEntry {
        path,
        kind: kind.to_string(),
        change: "updated".to_string(),
        old_size: None,
        new_size: None,
        old_allocated: None,
        new_allocated: None,
        identity: None,
    };
    let ancestor = ChangeSet {
        updated_entries: vec![entry(
            fx.home.parent().unwrap().to_string_lossy().into_owned(),
            "dir",
        )],
        ..Default::default()
    };
    assert!(
        !manager.dev_changes_affect(&ancestor),
        "ancestor directory metadata update must not affect descendant projects"
    );
    let inside = ChangeSet {
        updated_entries: vec![entry(
            fx.home.join("work/app/src").to_string_lossy().into_owned(),
            "dir",
        )],
        ..Default::default()
    };
    assert!(
        manager.dev_changes_affect(&inside),
        "directory inside project root must still affect Developer"
    );
    // Renaming/removing an ancestor directory without invalidated subtree facts
    // (e.g. ~/code -> ~/code2 while project root ~/code/app moved) must still
    // invalidate Developer rather than reusing stale project paths.
    let removed_ancestor = ChangeSet {
        removed_entries: vec![ChangeEntry {
            change: "removed".to_string(),
            ..entry(
                fx.home.parent().unwrap().to_string_lossy().into_owned(),
                "dir",
            )
        }],
        ..Default::default()
    };
    assert!(
        manager.dev_changes_affect(&removed_ancestor),
        "removed/renamed ancestor directory must invalidate Developer"
    );
}
