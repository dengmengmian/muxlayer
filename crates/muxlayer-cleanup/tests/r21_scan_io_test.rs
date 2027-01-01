//! R2.1-D scan streaming, cancellation and scoped-refresh primitives.

use std::fs;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use muxlayer_cleanup::scan::{scan, scan_with_observer, ScanOptions, ScanPartialEvent};
use muxlayer_cleanup::types::{ProjectStatus, ScanState};
use tempfile::TempDir;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn make_node_project(dir: &std::path::Path, name: &str) {
    fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
    fs::write(
        dir.join("package.json"),
        format!("{{\"name\":\"{name}\",\"version\":\"1.0.0\"}}\n"),
    )
    .unwrap();
    fs::write(dir.join("package-lock.json"), "{}\n").unwrap();
    fs::write(dir.join("node_modules/pkg/index.js"), "module.exports=1\n").unwrap();
}

#[test]
fn scan_emits_skeletons_before_ready_projects_and_finishes_consistently() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    for i in 0..6 {
        make_node_project(&root.join(format!("p{i}")), &format!("p{i}"));
    }
    let options = ScanOptions {
        scan_id: "stream-scan".into(),
        generation: 1,
        roots: vec![root.clone()],
        authorized_roots: None,
        user_rules: Vec::new(),
        extra_protected: Vec::new(),
        keep_days: 0,
        now_ms: now_ms(),
        scan_concurrency: 3,
        active_tasks: Vec::new(),
        global_cache_env: None,
        discover_authorized_roots: false,
        home_dir: None,
    };
    let mut events: Vec<String> = Vec::new();
    let mut skeleton_seen_before_ready = false;
    let snap = scan_with_observer(&options, &|| false, &mut |_| {}, &mut |ev| match ev {
        ScanPartialEvent::Skeleton(list) => {
            assert_eq!(list.len(), 6);
            assert!(list.iter().all(|p| p.status == ProjectStatus::Analyzing));
            assert!(events.iter().all(|e| !e.starts_with("ready:")));
            skeleton_seen_before_ready = true;
            events.push(format!("skeleton:{}", list.len()));
        }
        ScanPartialEvent::ProjectReady(p) => {
            assert_ne!(p.status, ProjectStatus::Analyzing);
            events.push(format!("ready:{}", p.name));
        }
    });
    assert!(skeleton_seen_before_ready);
    assert_eq!(snap.state, ScanState::Completed);
    assert_eq!(snap.projects.len(), 6);
    assert_eq!(
        events.iter().filter(|e| e.starts_with("ready:")).count(),
        6,
        "{events:?}"
    );
    assert!(snap.stats.discovery_ms <= snap.stats.total_ms);
    assert!(snap.stats.entries_discovered > 0);
    // This fixture has no Git repository and no global cache env, so after
    // the static worktree fast path and batched node_modules check no
    // external probe is required. The counter must still never exceed the
    // process-wide observed spawn count.
    assert!(
        snap.stats.subprocess_commands <= muxlayer_cleanup::proc::commands_executed(),
        "subprocess counter must reflect observed spawns"
    );
    assert!(!snap.historical && !snap.stale);
}

#[test]
fn scan_cancels_promptly_mid_sizing() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    // Enough files that sizing takes a measurable amount of time.
    for p in 0..8 {
        let dir = root.join(format!("big{p}"));
        // Source-like files (not in a pruned dir) so discovery also visits them.
        fs::create_dir_all(dir.join("src")).unwrap();
        for i in 0..600 {
            fs::write(dir.join(format!("src/f{i}.txt")), b"x").unwrap();
        }
        fs::write(dir.join("package.json"), "{\"name\":\"big\"}\n").unwrap();
    }
    let options = ScanOptions {
        scan_id: "cancel-scan".into(),
        generation: 1,
        roots: vec![root],
        authorized_roots: None,
        user_rules: Vec::new(),
        extra_protected: Vec::new(),
        keep_days: 0,
        now_ms: now_ms(),
        scan_concurrency: 1,
        active_tasks: Vec::new(),
        global_cache_env: None,
        discover_authorized_roots: false,
        home_dir: None,
    };
    let flag = Arc::new(AtomicBool::new(false));
    let flag2 = flag.clone();
    let handle = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(5));
        flag2.store(true, Ordering::Relaxed);
    });
    let start = Instant::now();
    let snap = scan(&options, &move || flag.load(Ordering::Relaxed), &mut |_| {});
    let elapsed = start.elapsed();
    handle.join().unwrap();
    assert_eq!(snap.state, ScanState::Cancelled);
    assert!(
        elapsed < Duration::from_millis(800),
        "cancel took {elapsed:?}"
    );
    assert!(snap.projects.is_empty());
}

#[test]
fn scoped_scan_authorizes_full_roots_while_walking_subset() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    make_node_project(&root.join("a"), "a");
    make_node_project(&root.join("b"), "b");
    let options = ScanOptions {
        scan_id: "scoped".into(),
        generation: 2,
        roots: vec![root.join("a")],
        authorized_roots: Some(vec![root.clone()]),
        user_rules: Vec::new(),
        extra_protected: Vec::new(),
        keep_days: 0,
        now_ms: now_ms(),
        scan_concurrency: 2,
        active_tasks: Vec::new(),
        global_cache_env: None,
        discover_authorized_roots: false,
        home_dir: None,
    };
    let snap = scan(&options, &|| false, &mut |_| {});
    assert_eq!(snap.state, ScanState::Completed);
    assert_eq!(snap.projects.len(), 1);
    assert_eq!(snap.projects[0].name, "a");
    assert_eq!(
        snap.projects[0].root,
        root.to_string_lossy().to_string(),
        "display root must come from full authorized roots"
    );
    assert_eq!(snap.authorized_roots, vec![root.clone()]);
    assert!(!snap.asset_candidates.is_empty());
    // Ensure PathBuf import used.
    let _: PathBuf = snap.projects[0].root.clone().into();
}
