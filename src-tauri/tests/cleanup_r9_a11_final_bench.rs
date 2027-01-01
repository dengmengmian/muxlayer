//! Batch A.1.1 Final real production coordinator benchmarks.
//!
//! All tests are `#[ignore]` so regular regression runs stay fast; execute
//! explicitly with `cargo test --release --test cleanup_r9_a11_final_bench --
//! --ignored --exact <name> --nocapture`. Every scan uses the real headless
//! CleanupManager + unified coordinator + index + all five modules. Real user
//! directories are strictly read-only; all SQLite/index data lives in a
//! temporary app-data directory that is removed afterwards.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use agentgate_lib::cleanup::diskj;
use agentgate_lib::cleanup::dupesj;
use agentgate_lib::cleanup::largej;
use agentgate_lib::cleanup::manager::CleanupManager;
use agentgate_lib::cleanup::smart_api;
use agentgate_lib::cleanup::store;
use agentgate_lib::cleanup::unified;
use muxlayer_cleanup::access;
use muxlayer_cleanup::scope::ScanScope;
use serde_json::{json, Value};

struct ScanRun {
    status: unified::UnifiedStatus,
    wall_ms: u64,
    rss_kib: u64,
    wal_peak: u64,
}

fn rss_kib() -> u64 {
    let out = std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok();
    out.and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

fn wal_size(manager: &CleanupManager) -> u64 {
    let p = unified::index_db_path(manager.shared_state());
    let wal = PathBuf::from(format!("{}-wal", p.display()));
    fs::metadata(wal).map(|m| m.len()).unwrap_or(0)
}

fn run_scan(
    manager: &Arc<CleanupManager>,
    scope_json: Option<String>,
    force_full: bool,
) -> ScanRun {
    let started = Instant::now();
    let status = unified::start_unified_scan(manager.clone(), scope_json, force_full)
        .expect("start unified scan");
    let mut wal_peak = 0u64;
    let mut rss_peak = rss_kib();
    let final_status = loop {
        wal_peak = wal_peak.max(wal_size(manager));
        rss_peak = rss_peak.max(rss_kib());
        if let Some(s) = unified::unified_status(manager.shared_state()) {
            if s.job_id != status.job_id {
                // A new job replaced it; track the latest status.
            }
            if s.state != "running" {
                break s;
            }
        }
        if started.elapsed() > Duration::from_secs(1800) {
            let _ = unified::cancel_unified_scan(manager.shared_state());
            break unified::unified_status(manager.shared_state()).unwrap();
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    ScanRun {
        status: final_status,
        wall_ms: started.elapsed().as_millis() as u64,
        rss_kib: rss_peak,
        wal_peak,
    }
}

fn module_summary(manager: &Arc<CleanupManager>) -> Value {
    let disk = diskj::disk_state(manager.shared_state()).ok();
    let disk_files = disk
        .as_ref()
        .and_then(|d| d.meta.as_ref())
        .map(|m| m.total_files)
        .unwrap_or(0);
    let disk_dirs = disk
        .as_ref()
        .and_then(|d| d.meta.as_ref())
        .map(|m| m.total_dirs)
        .unwrap_or(0);
    let disk_alloc = disk
        .as_ref()
        .and_then(|d| d.meta.as_ref())
        .map(|m| m.total_allocated_bytes)
        .unwrap_or(0);
    let large = largej::large_view(manager.shared_state(), None).ok();
    let dupes = dupesj::dupes_view(manager.shared_state(), 0, 10, None).ok();
    let smart = smart_api::smart_view(manager.shared_state()).ok();
    let dev_projects = manager
        .scan_result_json()
        .ok()
        .and_then(|j| serde_json::from_str::<Value>(&j).ok())
        .and_then(|v| v.get("projects").and_then(|p| p.as_array()).map(|a| a.len()))
        .unwrap_or(0);
    json!({
        "disk_files": disk_files,
        "disk_dirs": disk_dirs,
        "disk_allocated_bytes": disk_alloc,
        "large_found": large.as_ref().map(|l| l.total_found).unwrap_or(0),
        "large_state": large.as_ref().map(|l| l.state.clone()),
        "dupes_groups": dupes.as_ref().map(|d| d.total_groups).unwrap_or(0),
        "dupes_state": dupes.as_ref().map(|d| d.state.clone()),
        "dev_projects": dev_projects,
        "dev_state": manager.scan_status().ok().flatten().map(|s| format!("{:?}", s.state)),
        "smart_items": smart.as_ref().and_then(|s| s.scan.as_ref()).map(|s| s.items.len()).unwrap_or(0),
        "smart_state": smart.as_ref().map(|s| s.job.state.clone()),
    })
}

fn status_json(run: &ScanRun, manager: &Arc<CleanupManager>) -> Value {
    let s = &run.status;
    let metrics = &s.metrics;
    let access_json = metrics.filesystem_access.clone().unwrap_or(Value::Null);
    let modules: Value = serde_json::to_value(&s.modules).unwrap_or(Value::Null);
    json!({
        "state": s.state,
        "error_code": s.error_code,
        "error_message": s.error_message,
        "wall_ms": run.wall_ms,
        "index_elapsed_ms": metrics.index_elapsed_ms,
        "derive_disk_ms": metrics.phase_ms.get("derive_disk"),
        "modules_phase_ms": metrics.phase_ms.get("modules"),
        "first_result_ms": metrics.first_result_ms,
        "module_ms": metrics.module_ms,
        "scan_mode": metrics.scan_mode,
        "index_fell_back_to_full": s.index_fell_back_to_full,
        "index_fallback_reason": s.index_fallback_reason,
        "watcher_unavailable": s.watcher_unavailable,
        "modules": modules,
        "modules_skipped_unchanged": metrics.modules_skipped_unchanged,
        "module_reuse_reasons": metrics.module_reuse_reasons,
        "changeset": {
            "added": metrics.changeset_added,
            "removed": metrics.changeset_removed,
            "updated": metrics.changeset_updated,
            "changed_directories": metrics.changeset_changed_directories,
            "invalidated_subtrees": metrics.changeset_invalidated_subtrees,
            "truncated": metrics.changeset_truncated,
        },
        "events_received": metrics.events_received,
        "events_merged": metrics.events_merged,
        "directories_refreshed": metrics.directories_refreshed,
        "subtrees_refreshed": metrics.subtrees_refreshed,
        "entries_refreshed": metrics.entries_refreshed,
        "accounting_mode": metrics.accounting_mode,
        "directories_enumerated_inventory": metrics.directories_enumerated,
        "entries_observed": metrics.entries_observed,
        "files_observed": metrics.files_observed,
        "unique_file_objects": metrics.unique_file_objects,
        "index_errors": metrics.index_errors,
        "external_subprocesses": metrics.external_subprocess_count,
        "index_bytes": metrics.index_bytes,
        "filesystem_access": access_json,
        "coverage": s.coverage.iter().map(|c| json!({
            "coverage_state": c.get("coverageState"),
            "enumerated_directories": c.get("enumeratedDirectories"),
            "observed_files": c.get("observedFiles"),
            "permission_denied": c.get("permissionDenied"),
            "excluded_count": c.get("excludedCount"),
            "partial_reasons": c.get("partialReasons"),
        })).collect::<Vec<_>>(),
        "peak_rss_kib": run.rss_kib,
        "wal_peak_bytes": run.wal_peak,
        "modules_output": module_summary(manager),
        "elapsed_status_ms": s.elapsed_ms,
    })
}

fn fresh_manager() -> (tempfile::TempDir, Arc<CleanupManager>) {
    let tmp = tempfile::tempdir().unwrap();
    let data = tmp.path().join("appdata");
    fs::create_dir_all(&data).unwrap();
    let pool = agentgate_lib::storage::db::init_database(&data).unwrap();
    let manager = CleanupManager::new_headless(pool, data).unwrap();
    (tmp, manager)
}

fn scope_json(scope: &ScanScope) -> Option<String> {
    Some(serde_json::to_string(scope).unwrap())
}

#[test]
#[ignore]
fn dataset_a_multi_ecosystem_fixture_benchmark() {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let home = base.join("home");
    let data = base.join("appdata");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(home.join("Library/Caches/Homebrew")).unwrap();
    fs::create_dir_all(home.join("Downloads")).unwrap();
    fs::create_dir_all(home.join("work/nodeapp/src")).unwrap();
    fs::create_dir_all(home.join("work/nodeapp/node_modules/dep")).unwrap();
    fs::create_dir_all(home.join("work/pyapp/__pycache__")).unwrap();
    fs::create_dir_all(home.join("work/pyapp/.venv/bin")).unwrap();
    fs::create_dir_all(home.join("work/swiftapp/.build/debug")).unwrap();
    fs::write(home.join("Library/Caches/Homebrew/a.tar.gz"), vec![1u8; 8192]).unwrap();
    fs::write(home.join("Downloads/a.dmg"), vec![2u8; 8192]).unwrap();
    fs::write(home.join("work/nodeapp/package.json"), "{}").unwrap();
    fs::write(home.join("work/nodeapp/src/index.js"), vec![3u8; 4096]).unwrap();
    fs::write(home.join("work/nodeapp/node_modules/dep/i.js"), vec![4u8; 16384]).unwrap();
    fs::write(home.join("work/pyapp/pyproject.toml"), "[project]\n").unwrap();
    fs::write(home.join("work/pyapp/app.py"), "print(1)\n").unwrap();
    fs::write(home.join("work/pyapp/__pycache__/a.pyc"), b"pyc").unwrap();
    fs::write(home.join("work/pyapp/.venv/pyvenv.cfg"), "home=/usr/bin\n").unwrap();
    fs::write(home.join("work/pyapp/.venv/bin/python"), "#!/bin/sh\n").unwrap();
    fs::write(home.join("work/swiftapp/Package.swift"), "//\n").unwrap();
    fs::write(home.join("work/swiftapp/.build/debug/bin"), vec![5u8; 8192]).unwrap();
    let big = vec![9u8; 2 * 1024 * 1024];
    fs::write(home.join("work/large.bin"), &big).unwrap();
    fs::write(home.join("work/dup1.bin"), &big).unwrap();
    fs::write(home.join("work/dup2.bin"), &big).unwrap();
    std::env::set_var("HOME", &home);
    let pool = agentgate_lib::storage::db::init_database(&data).unwrap();
    let manager = CleanupManager::new_headless(pool, data).unwrap();
    let mut settings = manager.shared_state().load_settings().unwrap();
    settings.large_file_threshold_mb = 1;
    settings.duplicate_min_size_mb = 1;
    manager
        .shared_state()
        .with_conn(|c| store::save_settings(c, &settings))
        .unwrap();
    access::set_diagnostic(true);
    let sj = scope_json(&ScanScope::directories(vec![home.to_string_lossy().into_owned()]));
    let first = run_scan(&manager, sj.clone(), true);
    let nochange = run_scan(&manager, sj.clone(), false);
    let force = run_scan(&manager, sj, true);
    println!(
        "BENCH_JSON:{}",
        json!({
            "dataset": "dataset_a_multi_ecosystem_fixture",
            "first_full": status_json(&first, &manager),
            "no_change": status_json(&nochange, &manager),
            "force_full": status_json(&force, &manager),
        })
    );
}

#[test]
#[ignore]
fn dataset_b_100k_files_benchmark() {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let root = base.join("root");
    for d in 0..100 {
        let dir = root.join(format!("d{d:03}"));
        fs::create_dir_all(&dir).unwrap();
        for f in 0..1000 {
            fs::write(dir.join(format!("f{f:04}.txt")), b"").unwrap();
        }
    }
    let data = base.join("appdata");
    fs::create_dir_all(&data).unwrap();
    let pool = agentgate_lib::storage::db::init_database(&data).unwrap();
    let manager = CleanupManager::new_headless(pool, data).unwrap();
    access::set_diagnostic(true);
    let sj = scope_json(&ScanScope::directories(vec![root.to_string_lossy().into_owned()]));
    let first = run_scan(&manager, sj.clone(), true);
    let nochange = run_scan(&manager, sj, false);
    println!(
        "BENCH_JSON:{}",
        json!({
            "dataset": "dataset_b_100k_files",
            "first_full": status_json(&first, &manager),
            "no_change": status_json(&nochange, &manager),
        })
    );
}

#[test]
#[ignore]
fn real_develop_dir_benchmark() {
    let home = std::env::var("HOME").unwrap_or_default();
    let dev = PathBuf::from(&home).join("Develop/app");
    assert!(dev.is_dir(), "~/Develop/app missing");
    let (_tmp, manager) = fresh_manager();
    access::set_diagnostic(true);
    let sj = scope_json(&ScanScope::directories(vec![dev.to_string_lossy().into_owned()]));
    let first = run_scan(&manager, sj.clone(), true);
    let nochange = run_scan(&manager, sj, false);
    println!(
        "BENCH_JSON:{}",
        json!({
            "dataset": "real_develop_dir",
            "first_full": status_json(&first, &manager),
            "no_change": status_json(&nochange, &manager),
        })
    );
}

#[test]
#[ignore]
fn real_home_unified_benchmark() {
    let home = std::env::var("HOME").unwrap_or_default();
    assert!(Path::new(&home).is_dir());
    let (_tmp, manager) = fresh_manager();
    access::set_diagnostic(true);
    let sj = scope_json(&ScanScope::home());
    let first = run_scan(&manager, sj.clone(), true);
    let nochange = run_scan(&manager, sj, false);
    println!(
        "BENCH_JSON:{}",
        json!({
            "dataset": "real_home",
            "first_full": status_json(&first, &manager),
            "no_change": status_json(&nochange, &manager),
        })
    );
}

#[test]
#[ignore]
fn real_internal_disk_unified_benchmark() {
    let (_tmp, manager) = fresh_manager();
    access::set_diagnostic(true);
    let sj = scope_json(&ScanScope::entire_mac());
    let first = run_scan(&manager, sj.clone(), true);
    let nochange = run_scan(&manager, sj, false);
    println!(
        "BENCH_JSON:{}",
        json!({
            "dataset": "real_internal_disk",
            "first_full": status_json(&first, &manager),
            "no_change": status_json(&nochange, &manager),
        })
    );
}
