//! A3.6 30-minute stability / mixed-event soak over the production unified
//! coordinator on an isolated fixture. Invoked explicitly:
//!   R9_SOAK_SECONDS=1800 cargo test --release --test cleanup_r9_a3_soak_test -- --ignored --nocapture
//! Never touches real user data; all writes stay inside TempDir and all
//! destructive fixture changes are reverted from memory.

use std::fs;
use std::path::Path;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use agentgate_lib::cleanup::manager::CleanupManager;
use agentgate_lib::cleanup::store;
use agentgate_lib::cleanup::unified;
use muxlayer_cleanup::scope::ScanScope;
use muxlayer_index::query;
use rusqlite::{Connection, OpenFlags};
use serde_json::json;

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
    fn set(&self, v: &Path) {
        std::env::set_var(self.key, v);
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

fn rss_kib() -> u64 {
    std::process::Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok()
        .and_then(|o| String::from_utf8(o.stdout).ok())
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(0)
}

fn fd_count() -> u64 {
    fs::read_dir("/dev/fd")
        .map(|d| d.count() as u64)
        .unwrap_or(0)
}

fn child_count() -> u64 {
    let pid = std::process::id().to_string();
    std::process::Command::new("ps")
        .args(["-axo", "ppid="])
        .output()
        .ok()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .filter(|l| l.trim() == pid)
                .count() as u64
        })
        .unwrap_or(0)
}

fn wait_terminal(
    manager: &Arc<CleanupManager>,
    deadline: Duration,
) -> (unified::UnifiedStatus, u64) {
    let started = Instant::now();
    loop {
        if let Some(s) = unified::unified_status(manager.shared_state()) {
            if s.state != "running" {
                return (s, started.elapsed().as_millis() as u64);
            }
        }
        if started.elapsed() > deadline {
            return (
                unified::unified_status(manager.shared_state()).unwrap(),
                started.elapsed().as_millis() as u64,
            );
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn run_scan(
    manager: &Arc<CleanupManager>,
    scope_json: &str,
    force: bool,
) -> unified::UnifiedStatus {
    let _ = unified::start_unified_scan(manager.clone(), Some(scope_json.to_string()), force)
        .expect("start unified scan");
    let (status, _) = wait_terminal(manager, Duration::from_secs(180));
    status
}

fn dump_readonly(db_path: &Path, root: &Path) -> Option<serde_json::Value> {
    let conn = match Connection::open_with_flags(
        db_path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    ) {
        Ok(c) => c,
        Err(e) => {
            eprintln!("[soak-debug] open readonly failed: {e}");
            return None;
        }
    };
    let _ = conn.busy_timeout(Duration::from_millis(1000));
    let scope = match query::find_scope_by_root(&conn, root) {
        Ok(Some(s)) => s.scope_fingerprint,
        Ok(None) => {
            eprintln!("[soak-debug] scope not found for root {}", root.display());
            return None;
        }
        Err(e) => {
            eprintln!("[soak-debug] find_scope failed: {e}");
            return None;
        }
    };
    let entries = match query::dump_entries(&conn, &scope) {
        Ok(e) => e,
        Err(e) => {
            eprintln!("[soak-debug] dump_entries failed: {e}");
            return None;
        }
    };
    serde_json::to_value(entries).ok()
}

#[test]
#[ignore]
fn thirty_minute_mixed_stability_soak() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let target_secs: u64 = std::env::var("R9_SOAK_SECONDS")
        .ok()
        .and_then(|s| s.parse().ok())
        .unwrap_or(1800);
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let home = base.join("home");
    let data = base.join("appdata");
    let isolated_tmp = base.join("isolated-tmp");
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(&isolated_tmp).unwrap();
    let tmp_guard = EnvGuard::capture("TMPDIR");
    tmp_guard.set(&isolated_tmp);
    fs::create_dir_all(home.join("work/app/src")).unwrap();
    fs::create_dir_all(home.join("work/app/node_modules/dep")).unwrap();
    fs::create_dir_all(home.join("work/app/target/debug")).unwrap();
    fs::create_dir_all(home.join("data")).unwrap();
    fs::create_dir_all(home.join("Downloads")).unwrap();
    fs::write(
        home.join("work/app/Cargo.toml"),
        "[package]\nname=\"app\"\nversion=\"0.1.0\"\n",
    )
    .unwrap();
    fs::write(home.join("work/app/package.json"), "{\"name\":\"app\"}").unwrap();
    fs::write(home.join("work/app/src/main.rs"), "fn main() {}\n").unwrap();
    fs::write(
        home.join("work/app/node_modules/dep/index.js"),
        vec![1u8; 4096],
    )
    .unwrap();
    fs::write(home.join("work/app/target/debug/a.bin"), vec![2u8; 8192]).unwrap();
    let dup = vec![3u8; 128 * 1024];
    fs::write(home.join("data/dup-a.bin"), &dup).unwrap();
    fs::write(home.join("data/dup-b.bin"), &dup).unwrap();
    fs::write(home.join("data/large.bin"), vec![4u8; 2 * 1024 * 1024]).unwrap();
    fs::write(home.join("Downloads/old.dmg"), vec![5u8; 4096]).unwrap();
    let mut extra = Vec::new();
    for d in 0..20 {
        let dir = home.join(format!("bulk/d{d:02}"));
        fs::create_dir_all(&dir).unwrap();
        for f in 0..10 {
            let p = dir.join(format!("f{f:02}.txt"));
            fs::write(&p, b"x").unwrap();
            extra.push(p);
        }
    }
    std::env::set_var("HOME", &home);
    let home_scope = ScanScope::directories(vec![home.to_string_lossy().into_owned()]);
    let home_json = serde_json::to_string(&home_scope).unwrap();
    let work_scope = ScanScope::directories(vec![home.join("work").to_string_lossy().into_owned()]);
    let work_json = serde_json::to_string(&work_scope).unwrap();
    let pool = agentgate_lib::storage::db::init_database(&data).unwrap();
    let manager = CleanupManager::new_headless(pool, data.clone()).unwrap();
    let save_settings = |large: u32, dup_min: u32, keep: u32, scope_json: &str| {
        let mut settings = manager.shared_state().load_settings().unwrap();
        settings.large_file_threshold_mb = large;
        settings.duplicate_min_size_mb = dup_min;
        settings.keep_days = keep;
        settings.scan_scope_json = scope_json.to_string();
        manager
            .shared_state()
            .with_conn(|c| store::save_settings(c, &settings))
            .unwrap();
    };
    save_settings(1, 1, 7, &home_json);

    let started = Instant::now();
    let first = run_scan(&manager, &home_json, true);
    assert_eq!(
        first.state, "completed",
        "initial scan failed: {:?}",
        first.error_code
    );
    let db_path = unified::index_db_path(manager.shared_state());

    // Continuous concurrent SQLite read queries.
    let stop_queries = Arc::new(AtomicBool::new(false));
    let query_count = Arc::new(AtomicU64::new(0));
    let query_errors = Arc::new(AtomicU64::new(0));
    let q_path = db_path.clone();
    let q_stop = stop_queries.clone();
    let q_count = query_count.clone();
    let q_errors = query_errors.clone();
    let query_thread = std::thread::spawn(move || {
        let conn = Connection::open_with_flags(
            &q_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok();
        let Some(conn) = conn else {
            q_errors.fetch_add(1, Ordering::Relaxed);
            return;
        };
        let _ = conn.busy_timeout(Duration::from_millis(500));
        while !q_stop.load(Ordering::Relaxed) {
            match conn.query_row("SELECT COUNT(*) FROM index_file_objects", [], |r| {
                r.get::<_, i64>(0)
            }) {
                Ok(_) => {
                    q_count.fetch_add(1, Ordering::Relaxed);
                }
                Err(_) => {
                    q_errors.fetch_add(1, Ordering::Relaxed);
                }
            }
            std::thread::sleep(Duration::from_millis(25));
        }
    });

    let mut no_change_runs = 0u32;
    let mut no_change_skipped = 0u32;
    let mut cancel_runs = 0u32;
    let mut cancel_call_max_ms = 0u64;
    let mut cancel_stop_max_ms = 0u64;
    let mut cancel_states = std::collections::BTreeMap::new();
    let mut incremental_runs = 0u32;
    let mut scope_switches = 0u32;
    let mut config_changes = 0u32;
    let mut burst_events = 0u64;
    let mut last_change_idx = 0usize;
    let mut rss_series: Vec<u64> = Vec::new();
    let mut fd_max = 0u64;
    let mut children_max = 0u64;
    let mut wal_max = 0u64;

    // 1) 30 consecutive no-change scans.
    for _ in 0..30 {
        let s = run_scan(&manager, &home_json, false);
        assert_eq!(
            s.state, "completed",
            "no-change scan failed: {:?}",
            s.error_code
        );
        no_change_runs += 1;
        if s.metrics.modules_skipped_unchanged {
            no_change_skipped += 1;
        }
        rss_series.push(rss_kib());
        fd_max = fd_max.max(fd_count());
        children_max = children_max.max(child_count());
    }

    // 2) 20 cancel/restart cycles.
    for _ in 0..20 {
        let _ =
            unified::start_unified_scan(manager.clone(), Some(home_json.clone()), true).unwrap();
        let t = Instant::now();
        let _ = unified::cancel_unified_scan(manager.shared_state());
        cancel_call_max_ms = cancel_call_max_ms.max(t.elapsed().as_millis() as u64);
        let (s, stop_ms) = wait_terminal(&manager, Duration::from_secs(10));
        cancel_stop_max_ms = cancel_stop_max_ms.max(stop_ms);
        *cancel_states.entry(s.state.clone()).or_insert(0u32) += 1;
        cancel_runs += 1;
    }

    // 3) 20 multi-scope switches.
    for i in 0..20 {
        let scope = if i % 2 == 0 { &work_json } else { &home_json };
        let s = run_scan(&manager, scope, false);
        assert_eq!(
            s.state, "completed",
            "scope switch failed: {:?}",
            s.error_code
        );
        scope_switches += 1;
    }

    // 4) 20 configuration changes (large threshold / duplicate min size / keep days).
    for i in 0..20 {
        save_settings(1 + (i % 3), 1 + (i % 2), 7 + (i % 3), &home_json);
        let s = run_scan(&manager, &home_json, false);
        assert_eq!(
            s.state, "completed",
            "config-change scan failed: {:?}",
            s.error_code
        );
        config_changes += 1;
    }

    // 5) 100 incremental-change rounds (alternating file modifications/additions).
    for round in 0..100u32 {
        let path = if round % 2 == 0 {
            home.join("work/app/src/main.rs")
        } else {
            home.join("data/round.bin")
        };
        fs::write(
            &path,
            vec![(round % 251) as u8; 256 + (round as usize * 37) % 4096],
        )
        .unwrap();
        let _ = unified::refresh_index_explicit(&manager, Some(home_json.clone()));
        let s = run_scan(&manager, &home_json, false);
        assert_eq!(
            s.state, "completed",
            "incremental scan failed: {:?}",
            s.error_code
        );
        incremental_runs += 1;
    }

    // 6) Event burst: create 10,000 real files in one isolated directory, scan,
    // then remove them and scan again.
    let burst = home.join("burst");
    fs::create_dir_all(&burst).unwrap();
    for i in 0..10_000u32 {
        fs::write(burst.join(format!("e{i:05}.txt")), b"x").unwrap();
    }
    burst_events += 10_000;
    let _ = unified::refresh_index_explicit(&manager, Some(home_json.clone()));
    let burst_scan = run_scan(&manager, &home_json, false);
    assert_eq!(
        burst_scan.state, "completed",
        "burst scan failed: {:?}",
        burst_scan.error_code
    );
    fs::remove_dir_all(&burst).unwrap();
    let _ = unified::refresh_index_explicit(&manager, Some(home_json.clone()));
    let burst_clear = run_scan(&manager, &home_json, false);
    assert_eq!(
        burst_clear.state, "completed",
        "post-burst scan failed: {:?}",
        burst_clear.error_code
    );

    // 7) Mixed random changes + queries for the remaining soak duration.
    let mut cycle = 0u64;
    while started.elapsed() < Duration::from_secs(target_secs) {
        match cycle % 4 {
            0 => {
                last_change_idx = (last_change_idx + 1) % extra.len();
                let _ = fs::write(&extra[last_change_idx], vec![(cycle % 251) as u8; 64]);
            }
            1 => {
                let p = home.join(format!("data/mix-{}.bin", cycle % 20));
                let _ = fs::write(&p, vec![(cycle % 251) as u8; 512]);
            }
            2 => {
                let p = home.join(format!("data/mix-{}.bin", (cycle + 7) % 20));
                let _ = fs::remove_file(&p);
            }
            _ => {
                let p = home.join("work/app/src/main.rs");
                let _ = fs::write(&p, format!("fn main() {{ /* {} */ }}\n", cycle));
            }
        }
        let _ = unified::refresh_index_explicit(&manager, Some(home_json.clone()));
        let s = run_scan(&manager, &home_json, false);
        assert_eq!(
            s.state, "completed",
            "mixed cycle scan failed: {:?}",
            s.error_code
        );
        let rss = rss_kib();
        rss_series.push(rss);
        fd_max = fd_max.max(fd_count());
        children_max = children_max.max(child_count());
        wal_max = wal_max.max(
            fs::metadata(format!("{}-wal", db_path.display()))
                .map(|m| m.len())
                .unwrap_or(0),
        );
        cycle += 1;
        std::thread::sleep(Duration::from_millis(400));
    }

    // Stop concurrent reads and ensure no pending background scan.
    stop_queries.store(true, Ordering::Relaxed);
    let _ = query_thread.join();
    let _ = run_scan(&manager, &home_json, false);

    // Final incremental view vs a brand-new full rebuild on the same fixture.
    let incremental_dump = dump_readonly(&db_path, &home);
    let final_full = run_scan(&manager, &home_json, true);
    assert_eq!(
        final_full.state, "completed",
        "final full scan failed: {:?}",
        final_full.error_code
    );
    let full_dump = dump_readonly(&db_path, &home);
    let parity = incremental_dump.is_some() && incremental_dump == full_dump;
    if !parity {
        let lens =
            |v: &Option<serde_json::Value>| v.as_ref().and_then(|x| x.as_array()).map(|a| a.len());
        eprintln!(
            "[soak-debug] parity false: inc_len={:?} full_len={:?}",
            lens(&incremental_dump),
            lens(&full_dump)
        );
        if let (Some(serde_json::Value::Array(a)), Some(serde_json::Value::Array(b))) =
            (&incremental_dump, &full_dump)
        {
            let mut shown = 0;
            for (x, y) in a.iter().zip(b.iter()) {
                if x != y {
                    eprintln!("[soak-debug] diff inc={x} full={y}");
                    shown += 1;
                    if shown >= 5 {
                        break;
                    }
                }
            }
        }
    }

    let watches = manager
        .shared_state()
        .index_watchers
        .lock()
        .map(|w| w.len())
        .unwrap_or(0);
    let min_rss = rss_series.iter().copied().min().unwrap_or(0);
    let max_rss = rss_series.iter().copied().max().unwrap_or(0);
    let last_rss = *rss_series.last().unwrap_or(&0);
    let n = rss_series.len();
    let first_third_avg = if n >= 3 {
        rss_series[..n / 3].iter().sum::<u64>() / (n / 3) as u64
    } else {
        last_rss
    };
    let last_third_avg = if n >= 3 {
        rss_series[n - n / 3..].iter().sum::<u64>() / (n / 3) as u64
    } else {
        last_rss
    };
    let elapsed_s = started.elapsed().as_secs();
    println!(
        "SOAK_JSON:{}",
        json!({
            "elapsed_seconds": elapsed_s,
            "target_seconds": target_secs,
            "no_change_runs": no_change_runs,
            "no_change_skipped": no_change_skipped,
            "cancel_runs": cancel_runs,
            "cancel_call_max_ms": cancel_call_max_ms,
            "cancel_stop_max_ms": cancel_stop_max_ms,
            "cancel_states": cancel_states,
            "incremental_runs": incremental_runs,
            "scope_switches": scope_switches,
            "config_changes": config_changes,
            "burst_events": burst_events,
            "mixed_cycles": cycle,
            "concurrent_sqlite_queries": query_count.load(Ordering::Relaxed),
            "concurrent_sqlite_errors": query_errors.load(Ordering::Relaxed),
            "rss_kib_min": min_rss,
            "rss_kib_max": max_rss,
            "rss_kib_last": last_rss,
            "rss_first_third_avg_kib": first_third_avg,
            "rss_last_third_avg_kib": last_third_avg,
            "fd_max": fd_max,
            "children_max": children_max,
            "wal_max_bytes": wal_max,
            "watchers": watches,
            "final_full_state": final_full.state,
            "final_incremental_vs_full_object_parity": parity,
            "rss_samples": rss_series.len(),
        })
    );
    assert!(
        elapsed_s >= target_secs,
        "soak ended early: {elapsed_s}s < {target_secs}s"
    );
    assert_eq!(no_change_runs, 30);
    assert_eq!(cancel_runs, 20);
    assert_eq!(incremental_runs, 100);
    assert_eq!(scope_switches, 20);
    assert_eq!(config_changes, 20);
    assert!(burst_events >= 10_000);
    assert!(
        parity,
        "final incremental view differs from fresh full rebuild"
    );
    assert!(
        cancel_stop_max_ms <= 1000,
        "cancel stop exceeded 1s: {cancel_stop_max_ms}ms"
    );
    assert!(watches <= 2, "watcher leak: {watches}");
    assert!(
        last_third_avg <= first_third_avg + 32 * 1024,
        "RSS grew by more than 32MiB between first and last third: {first_third_avg} -> {last_third_avg} KiB"
    );
}
