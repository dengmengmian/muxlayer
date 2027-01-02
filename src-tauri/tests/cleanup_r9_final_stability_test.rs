//! Batch A Final Closure: repeated scan / cancel stability evidence.
//! Read/write only isolated temp fixture; no real user data touched.

use std::fs;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use agentgate_lib::cleanup::manager::CleanupManager;
use agentgate_lib::cleanup::store;
use agentgate_lib::cleanup::unified;
use muxlayer_cleanup::scope::ScanScope;
use serde_json::json;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    key: &'static str,
    old: Option<std::ffi::OsString>,
}
impl EnvGuard {
    fn capture(key: &'static str) -> Self {
        Self { key, old: std::env::var_os(key) }
    }
    fn set(&self, v: &std::path::Path) {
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

fn wait_terminal(manager: &std::sync::Arc<CleanupManager>, deadline: Duration) -> (unified::UnifiedStatus, u64) {
    let started = Instant::now();
    loop {
        if let Some(s) = unified::unified_status(manager.shared_state()) {
            if s.state != "running" {
                return (s, started.elapsed().as_millis() as u64);
            }
        }
        if started.elapsed() > deadline {
            return (unified::unified_status(manager.shared_state()).unwrap(), started.elapsed().as_millis() as u64);
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

#[test]
fn repeated_no_change_scans_and_cancel_cycles_are_stable() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
    fs::write(home.join("work/app/package.json"), "{\"name\":\"app\"}").unwrap();
    fs::write(home.join("work/app/package-lock.json"), "{}").unwrap();
    fs::write(home.join("work/app/src/index.js"), vec![1u8; 4096]).unwrap();
    fs::write(home.join("data.txt"), vec![2u8; 4096]).unwrap();
    // Enough directories/files to make forced full scans cancellable.
    for d in 0..120 {
        let dir = home.join(format!("bulk/d{d:03}"));
        fs::create_dir_all(&dir).unwrap();
        for f in 0..20 {
            fs::write(dir.join(format!("f{f:02}.txt")), b"x").unwrap();
        }
    }
    std::env::set_var("HOME", &home);
    let scope = ScanScope::directories(vec![home.to_string_lossy().into_owned()]);
    let scope_json = serde_json::to_string(&scope).unwrap();
    let pool = agentgate_lib::storage::db::init_database(&data).unwrap();
    let manager = CleanupManager::new_headless(pool, data.clone()).unwrap();
    let mut settings = manager.shared_state().load_settings().unwrap();
    settings.large_file_threshold_mb = 1;
    settings.duplicate_min_size_mb = 1;
    settings.scan_scope_json = scope_json.clone();
    manager
        .shared_state()
        .with_conn(|c| store::save_settings(c, &settings))
        .unwrap();

    unified::start_unified_scan(manager.clone(), Some(scope_json.clone()), true).unwrap();
    let (first, first_ms) = wait_terminal(&manager, Duration::from_secs(120));
    assert_eq!(first.state, "completed", "first scan failed: {:?}", first.error_code);

    // 30 consecutive no-change rescans.
    let mut nochange_ms = Vec::new();
    let mut rss_series = Vec::new();
    let mut skipped_count = 0usize;
    for _ in 0..30 {
        let t = Instant::now();
        unified::start_unified_scan(manager.clone(), Some(scope_json.clone()), false).unwrap();
        let (s, _) = wait_terminal(&manager, Duration::from_secs(60));
        assert_ne!(s.state, "failed", "no-change scan failed: {:?}", s.error_code);
        if s.metrics.modules_skipped_unchanged {
            skipped_count += 1;
        }
        nochange_ms.push(t.elapsed().as_millis() as u64);
        rss_series.push(rss_kib());
        std::thread::sleep(Duration::from_millis(10));
    }
    let watchers = manager.shared_state().index_watchers.lock().map(|w| w.len()).unwrap_or(0);
    let index_bytes = unified::index_db_path(manager.shared_state())
        .metadata()
        .map(|m| m.len())
        .unwrap_or(0);
    let wal_bytes = {
        let p = unified::index_db_path(manager.shared_state());
        PathBuf::from(format!("{}-wal", p.display()))
            .metadata()
            .map(|m| m.len())
            .unwrap_or(0)
    };
    let gen_after_nochange = manager.shared_state().generation();
    let min_rss = rss_series.iter().copied().min().unwrap_or(0);
    let max_rss = rss_series.iter().copied().max().unwrap_or(0);
    let last_rss = *rss_series.last().unwrap_or(&0);

    // 20 cancel cycles: call cancel immediately after start and measure response.
    let mut cancel_calls = Vec::new();
    let mut cancel_stop_ms = Vec::new();
    let mut cancel_states = std::collections::BTreeMap::new();
    for _ in 0..20 {
        unified::start_unified_scan(manager.clone(), Some(scope_json.clone()), true).unwrap();
        let t = Instant::now();
        let _ = unified::cancel_unified_scan(manager.shared_state());
        cancel_calls.push(t.elapsed().as_millis() as u64);
        let (s, stop_ms) = wait_terminal(&manager, Duration::from_secs(5));
        cancel_stop_ms.push(stop_ms);
        *cancel_states.entry(s.state.clone()).or_insert(0usize) += 1;
    }
    // Final scan after cancels proves coordinator is reusable.
    unified::start_unified_scan(manager.clone(), Some(scope_json.clone()), false).unwrap();
    let (final_status, final_ms) = wait_terminal(&manager, Duration::from_secs(120));
    assert_ne!(final_status.state, "failed", "post-cancel scan failed");
    let max_nochange = nochange_ms.iter().copied().max().unwrap_or(0);
    let max_cancel_call = cancel_calls.iter().copied().max().unwrap_or(0);
    let max_cancel_stop = cancel_stop_ms.iter().copied().max().unwrap_or(0);
    println!(
        "STABILITY_JSON:{}",
        json!({
            "first_scan_ms": first_ms,
            "no_change_cycles": 30,
            "no_change_skipped_cycles": skipped_count,
            "no_change_ms_min": nochange_ms.iter().min().copied().unwrap_or(0),
            "no_change_ms_max": max_nochange,
            "rss_kib_min": min_rss,
            "rss_kib_max": max_rss,
            "rss_kib_last": last_rss,
            "watchers": watchers,
            "index_bytes": index_bytes,
            "wal_bytes": wal_bytes,
            "generation_after_nochange": gen_after_nochange,
            "cancel_cycles": 20,
            "cancel_call_ms_max": max_cancel_call,
            "cancel_stop_ms_max": max_cancel_stop,
            "cancel_states": cancel_states,
            "post_cancel_scan_state": final_status.state,
            "post_cancel_scan_ms": final_ms,
        })
    );
    assert_eq!(skipped_count, 30, "after settle all no-change cycles should skip modules");
    assert!(max_cancel_stop <= 1000, "cancel stop exceeded 1s: {max_cancel_stop}ms");
}
