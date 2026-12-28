//! Synchronous read-only scan benchmark harness (R2.1). Used only for local
//! performance measurement; not part of the product runtime.
use std::time::Instant;

use muxlayer_cleanup::scan::{scan, ScanOptions};

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let root = args.get(1).expect("usage: scan_bench <root> [concurrency]");
    let concurrency: usize = args.get(2).and_then(|s| s.parse().ok()).unwrap_or(4);
    let root = std::fs::canonicalize(root).expect("root must exist");
    let started = Instant::now();
    let options = ScanOptions {
        scan_id: "bench".into(),
        generation: 1,
        roots: vec![root],
        authorized_roots: None,
        user_rules: Vec::new(),
        extra_protected: Vec::new(),
        keep_days: 0,
        now_ms: 1_700_000_000_000,
        scan_concurrency: concurrency,
        active_tasks: Vec::new(),
        global_cache_env: None,
    };
    let snap = scan(&options, &|| false, &mut |_| {});
    let elapsed = started.elapsed().as_millis();
    let out = serde_json::json!({
        "elapsed_ms": elapsed,
        "state": format!("{:?}", snap.state),
        "projects": snap.projects.len(),
        "worktrees": snap.worktrees.len(),
        "main_worktrees": snap.totals.main_worktrees,
        "linked_worktrees": snap.totals.linked_worktrees,
        "candidates": snap.candidates.len(),
        "assets": snap.assets.len(),
        "total_bytes": snap.totals.total_bytes,
        "cleanable_bytes": snap.totals.cleanable_bytes,
        "entries_discovered": snap.stats.entries_discovered,
        "entries_sized": snap.stats.entries_sized,
        "discovery_ms": snap.stats.discovery_ms,
        "metadata_ms": snap.stats.metadata_ms,
        "sizing_ms": snap.stats.sizing_ms,
        "worktrees_ms": snap.stats.worktrees_ms,
        "analysis_ms": snap.stats.analysis_ms,
        "global_ms": snap.stats.global_ms,
        "finalize_ms": snap.stats.finalize_ms,
        "metadata_probes": snap.stats.metadata_probes,
        "metadata_failures": snap.stats.metadata_failures,
        "subprocess_commands": snap.stats.subprocess_commands,
        "errors": snap.errors.permission_denied + snap.errors.not_found + snap.errors.other + snap.errors.metadata_failed,
    });
    if std::env::var("R21_BENCH_DUMP").is_ok() {
        for p in &snap.projects {
            if let Some(r) = &p.rust {
                eprintln!("PROJECT {} status={:?} verified={} eff={} pin={:?} reasons={:?} fully_regen={:?}", p.name, p.status, r.cargo_version_verified, r.effective_cargo_version, r.toolchain_pin, r.build_state_reasons, r.fully_regenerable_dirs);
                for pr in &r.profiles {
                    for row in &pr.rows {
                        if row.kind == muxlayer_cleanup::types::RowKind::ProfileArtifacts
                            || row.status == muxlayer_cleanup::types::RowStatus::Cleanable
                        {
                            eprintln!(
                                "  ROW {:?} {} {:?} reason={:?}",
                                row.kind, row.name, row.status, row.reasons
                            );
                        }
                    }
                }
            }
            for a in snap
                .assets
                .iter()
                .filter(|a| a.project_id.as_deref() == Some(p.id.as_str()))
            {
                eprintln!(
                    "  ASSET {} {} cleanable={} reasons={:?}",
                    a.kind, a.path, a.cleanable, a.reasons
                );
            }
        }
    }
    println!("{out}");
}

// (debug dump helper is enabled via env R21_BENCH_DUMP=1)
