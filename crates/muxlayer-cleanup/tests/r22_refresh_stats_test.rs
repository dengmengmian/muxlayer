//! R2.2: local refresh must not present scoped timing/stats as full-scan stats.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::scan::{merge_scoped_refresh, scan, ScanOptions};
use muxlayer_cleanup::types::{ScanSnapshot, ScanState};
use tempfile::TempDir;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn opts(
    scan_id: &str,
    generation: u64,
    roots: Vec<PathBuf>,
    authorized: Option<Vec<PathBuf>>,
) -> ScanOptions {
    ScanOptions {
        scan_id: scan_id.into(),
        generation,
        roots,
        authorized_roots: authorized,
        user_rules: Vec::new(),
        extra_protected: Vec::new(),
        keep_days: 0,
        now_ms: now_ms(),
        scan_concurrency: 2,
        active_tasks: Vec::new(),
        global_cache_env: None,
        discover_authorized_roots: false,
        home_dir: None,
    }
}

fn make_node_project(dir: &Path, name: &str, bytes: usize) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("package.json"),
        format!("{{\"name\":\"{name}\",\"version\":\"1.0.0\"}}\n"),
    )
    .unwrap();
    fs::write(dir.join("src/data.bin"), vec![7u8; bytes]).unwrap();
}

fn summary(snap: &ScanSnapshot) -> Vec<(String, u64, String)> {
    let mut v: Vec<(String, u64, String)> = snap
        .projects
        .iter()
        .map(|p| (p.path.clone(), p.total_bytes, format!("{:?}", p.kind)))
        .collect();
    v.sort();
    v
}

#[test]
fn local_refresh_keeps_full_scan_stats_separate_and_merges_consistently() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let a = root.join("a");
    let b = root.join("b");
    make_node_project(&a, "a", 1024);
    make_node_project(&b, "b", 2048);

    // 1-2. Full scan of two projects; record full stats/duration.
    let full = scan(
        &opts("full-1", 1, vec![root.clone()], None),
        &|| false,
        &mut |_| {},
    );
    assert_eq!(full.state, ScanState::Completed);
    assert_eq!(full.projects.len(), 2);
    assert!(full.duration_ms > 0 || full.stats.total_ms > 0 || full.stats.finalize_ms > 0);
    assert!(full.refresh_stats.is_none() && full.refresh_duration_ms.is_none());
    let full_duration = full.duration_ms;
    let full_total_ms = full.stats.total_ms;
    let full_created = full.created_at_ms;
    let b_before = full
        .projects
        .iter()
        .find(|p| p.path == b.to_string_lossy())
        .unwrap()
        .total_bytes;
    let a_before = full
        .projects
        .iter()
        .find(|p| p.path == a.to_string_lossy())
        .unwrap()
        .total_bytes;

    // 3. Modify only project a.
    fs::write(a.join("src/extra.bin"), vec![3u8; 4096]).unwrap();

    // 4. Scoped refresh of project a.
    let scoped = scan(
        &opts("scoped-1", 2, vec![a.clone()], Some(vec![root.clone()])),
        &|| false,
        &mut |_| {},
    );
    assert_eq!(scoped.state, ScanState::Completed);
    assert_eq!(scoped.projects.len(), 1);
    let scoped_stats = scoped.stats.clone();
    let scoped_duration = scoped.duration_ms;

    let policy = ProtectionPolicy::default();
    let merged = merge_scoped_refresh(
        &full,
        &scoped,
        std::slice::from_ref(&a),
        &a.to_string_lossy(),
        false,
        "project:a",
        9_999,
        2,
        "merged-1",
        &policy,
        std::slice::from_ref(&root),
    )
    .expect("merge ok");

    // 5-6. Untouched project b stays identical; global aggregation is consistent.
    assert_eq!(merged.projects.len(), 2);
    let b_after = merged
        .projects
        .iter()
        .find(|p| p.path == b.to_string_lossy())
        .unwrap()
        .total_bytes;
    let a_after = merged
        .projects
        .iter()
        .find(|p| p.path == a.to_string_lossy())
        .unwrap()
        .total_bytes;
    assert_eq!(b_after, b_before, "untouched project must keep its data");
    assert!(
        a_after > a_before,
        "refreshed project must reflect the new file"
    );
    let sum: u64 = merged.projects.iter().map(|p| p.total_bytes).sum();
    assert_eq!(merged.totals.projects, 2);
    assert_eq!(merged.totals.total_bytes, sum);
    assert_eq!(merged.scan_id, "merged-1");
    assert_eq!(merged.generation, 2);
    assert_eq!(merged.refreshed_at_ms, Some(9_999));
    assert_eq!(merged.refresh_scope.as_deref(), Some("project:a"));
    assert_eq!(merged.created_at_ms, full_created);

    // Stats separation: full-scan stats/duration untouched; scoped timing
    // kept in dedicated refresh fields.
    assert_eq!(merged.duration_ms, full_duration);
    assert_eq!(merged.stats.total_ms, full_total_ms);
    assert_eq!(merged.refresh_duration_ms, Some(scoped_duration));
    assert_eq!(
        merged.refresh_stats.as_ref().map(|s| s.total_ms),
        Some(scoped_stats.total_ms)
    );
    assert_eq!(
        merged.refresh_stats.as_ref().map(|s| s.metadata_probes),
        Some(scoped_stats.metadata_probes)
    );

    // 7-8. A later full scan produces the same per-project bytes and totals as
    // the merged snapshot (no misleading mixed old/new statistics).
    let rescan = scan(
        &opts("full-2", 3, vec![root.clone()], None),
        &|| false,
        &mut |_| {},
    );
    assert_eq!(rescan.state, ScanState::Completed);
    assert_eq!(summary(&merged), summary(&rescan));
    assert_eq!(merged.totals.total_bytes, rescan.totals.total_bytes);
    assert_eq!(merged.totals.projects, rescan.totals.projects);

    // 9. Cancelled scoped scan must never be merged (no partial mix).
    let cancelled = scan(
        &opts(
            "scoped-cancel",
            4,
            vec![a.clone()],
            Some(vec![root.clone()]),
        ),
        &|| true,
        &mut |_| {},
    );
    assert_eq!(cancelled.state, ScanState::Cancelled);
    let err = merge_scoped_refresh(
        &rescan,
        &cancelled,
        std::slice::from_ref(&a),
        &a.to_string_lossy(),
        false,
        "project:a",
        10_000,
        4,
        "bad",
        &policy,
        std::slice::from_ref(&root),
    )
    .unwrap_err();
    assert_eq!(err, "SCAN_CANCELLED");

    // 10. Errors from a scoped refresh are folded conservatively (incomplete
    // stays true, errors never shrink), and untouched errors never disappear.
    let mut scoped_with_error = scoped.clone();
    scoped_with_error.state = ScanState::Completed;
    scoped_with_error.incomplete = true;
    scoped_with_error.errors.permission_denied = 2;
    let merged2 = merge_scoped_refresh(
        &full,
        &scoped_with_error,
        std::slice::from_ref(&a),
        &a.to_string_lossy(),
        false,
        "project:a",
        10_001,
        5,
        "merged-2",
        &policy,
        std::slice::from_ref(&root),
    )
    .unwrap();
    assert!(merged2.incomplete);
    assert_eq!(
        merged2.errors.permission_denied,
        2.max(full.errors.permission_denied)
    );
    assert_eq!(merged2.duration_ms, full_duration);
}
