//! R9 read-only audit harness around `muxlayer-cleanup`.
//!
//! Every subcommand is read-only: it scans, measures, and prints JSON. It
//! never calls plan creation, execution, quarantine or deletion APIs.

use std::collections::{BTreeMap, HashMap};
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Instant;

use muxlayer_cleanup::accounting::summarize_dir_cancellable;
use muxlayer_cleanup::app::{discover_apps, DiscoverInput};
use muxlayer_cleanup::disk::{scan_disk_scope, DiskScanOptions};
use muxlayer_cleanup::dupes::scan_duplicates_resolved_roots;
use muxlayer_cleanup::ecosystem::resolve_global_cache_env;
use muxlayer_cleanup::large::scan_large_resolved_roots;
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::rules::{scan_smart_cancellable, SmartInput, SmartScope};
use muxlayer_cleanup::scan::{scan, ScanOptions};
use muxlayer_cleanup::snapshot::SnapshotCollectOptions;
use muxlayer_cleanup::types::{ProjectKind, ScanSnapshot, ScanState};
use serde_json::{json, Value};

fn peak_rss_kb() -> i64 {
    unsafe {
        let mut ru: libc::rusage = std::mem::zeroed();
        if libc::getrusage(libc::RUSAGE_SELF, &mut ru) == 0 {
            // macOS reports ru_maxrss in bytes; Linux in KiB.
            #[cfg(target_os = "macos")]
            {
                ru.ru_maxrss / 1024
            }
            #[cfg(not(target_os = "macos"))]
            {
                ru.ru_maxrss
            }
        } else {
            -1
        }
    }
}

fn raw_env(home: &Path) -> Vec<(OsString, OsString)> {
    let real_home = std::env::var_os("HOME");
    let mut out: Vec<(OsString, OsString)> = std::env::vars_os()
        .filter(|(k, _)| {
            matches!(
                k.to_str(),
                Some("PATH" | "TMPDIR" | "USER" | "LOGNAME" | "LANG" | "TERM")
            )
        })
        .collect();
    out.retain(|(k, _)| k != "HOME");
    out.push((OsString::from("HOME"), home.as_os_str().to_os_string()));
    let _ = real_home;
    out
}

fn arg_map(args: &[String]) -> (String, HashMap<String, String>) {
    let cmd = args.get(1).cloned().unwrap_or_default();
    let mut map = HashMap::new();
    let mut i = 2;
    while i < args.len() {
        let a = &args[i];
        if let Some(rest) = a.strip_prefix("--") {
            if let Some((k, v)) = rest.split_once('=') {
                map.insert(k.to_string(), v.to_string());
            } else if i + 1 < args.len() && !args[i + 1].starts_with("--") {
                map.insert(rest.to_string(), args[i + 1].clone());
                i += 1;
            } else {
                map.insert(rest.to_string(), "true".to_string());
            }
        }
        i += 1;
    }
    (cmd, map)
}

fn get_path(m: &HashMap<String, String>, key: &str) -> Option<PathBuf> {
    m.get(key).map(PathBuf::from)
}

fn get_flag(m: &HashMap<String, String>, key: &str) -> bool {
    matches!(m.get(key).map(|s| s.as_str()), Some("true" | "1" | "yes"))
}

fn get_u64(m: &HashMap<String, String>, key: &str, default: u64) -> u64 {
    m.get(key).and_then(|v| v.parse().ok()).unwrap_or(default)
}

fn split_list(v: Option<&String>) -> Vec<String> {
    match v {
        Some(s) => s
            .split(',')
            .map(|x| x.trim().to_string())
            .filter(|x| !x.is_empty())
            .collect(),
        None => Vec::new(),
    }
}

fn default_home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn emit(value: &Value, out: Option<&Path>) {
    let text = serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string());
    if let Some(path) = out {
        let _ = std::fs::write(path, &text);
    }
    println!("{text}");
}

fn command_dev_scan(m: &HashMap<String, String>) {
    let home = get_path(m, "home").unwrap_or_else(default_home);
    let roots: Vec<PathBuf> = if let Some(r) = m.get("roots") {
        split_list(Some(r)).into_iter().map(PathBuf::from).collect()
    } else {
        vec![PathBuf::from("/")]
    };
    let concurrency = get_u64(m, "concurrency", 2) as usize;
    let keep_days = get_u64(m, "keep-days", 7) as u32;
    let discover = get_flag(m, "discover-authorized");
    let with_global = !get_flag(m, "no-global");
    let env = raw_env(&home);
    let cancel = || false;
    let global_cache_env = if with_global {
        Some(resolve_global_cache_env(&env, &cancel))
    } else {
        None
    };
    let options = ScanOptions {
        scan_id: "r9-audit-scan".to_string(),
        generation: 1,
        roots,
        authorized_roots: None,
        user_rules: Vec::new(),
        extra_protected: Vec::new(),
        keep_days,
        now_ms: muxlayer_cleanup::util::now_ms(),
        scan_concurrency: concurrency,
        active_tasks: Vec::new(),
        global_cache_env,
        discover_authorized_roots: discover,
        home_dir: Some(home),
    };
    let mut phase_log: Vec<Value> = Vec::new();
    let started = Instant::now();
    let mut last_phase = String::new();
    let mut progress = |p: muxlayer_cleanup::types::ScanProgress| {
        if p.phase != last_phase {
            last_phase = p.phase.to_string();
            phase_log.push(json!({
                "phase": p.phase,
                "atMs": started.elapsed().as_millis() as u64,
                "entriesScanned": p.entries_scanned,
                "projectsFound": p.projects_found,
                "candidatesFound": p.candidates_found,
                "errorsTotal": p.errors_total,
            }));
        }
    };
    let snapshot: ScanSnapshot = scan(&options, &cancel, &mut progress);
    let total_wall_ms = started.elapsed().as_millis() as u64;

    let mut sum_build = 0u64;
    let mut sum_source = 0u64;
    let mut sum_deps = 0u64;
    let mut sum_other = 0u64;
    let mut sum_total = 0u64;
    let mut sum_cleanable = 0u64;
    let mut sum_protected = 0u64;
    let mut rust_cleanable = 0u64;
    let mut rust_profile_cleanable = 0u64;
    let mut rust_std_cleanable = 0u64;
    let mut rust_projects = 0u64;
    let mut rust_error = 0u64;
    let mut rust_unverified = 0u64;
    let mut rust_shared = 0u64;
    let mut rust_outside = 0u64;
    let mut rust_with_target = 0u64;
    let mut rust_build_bytes = 0u64;
    let mut rust_build_cleanable = 0u64;
    // Per-project row breakdown for Rust projects.
    let mut row_alloc = [0u64; 9];
    let mut row_reclaim = [0u64; 9];
    let mut row_count = [0u64; 9];
    let mut status_counts: BTreeMap<String, u64> = BTreeMap::new();
    let mut build_not_cleanable_projects = 0u64;
    let mut build_not_cleanable_bytes = 0u64;
    // Where does `build_bytes` come from when project is not Rust?
    let mut build_by_project_kind: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    // Project status breakdown
    let mut project_status: BTreeMap<String, u64> = BTreeMap::new();
    let mut details: Vec<Value> = Vec::new();

    for p in &snapshot.projects {
        sum_total = sum_total.saturating_add(p.total_bytes);
        sum_build = sum_build.saturating_add(p.build_bytes);
        sum_source = sum_source.saturating_add(p.source_bytes);
        sum_deps = sum_deps.saturating_add(p.deps_bytes);
        sum_other = sum_other.saturating_add(p.other_bytes);
        sum_cleanable = sum_cleanable.saturating_add(p.cleanable_bytes);
        sum_protected = sum_protected.saturating_add(p.protected_bytes);
        let pk = format!("{:?}", p.kind).to_ascii_lowercase();
        let entry = build_by_project_kind.entry(pk).or_default();
        entry.0 += p.build_bytes;
        entry.1 += p.cleanable_bytes;
        let st = format!("{:?}", p.status).to_ascii_lowercase();
        *project_status.entry(st).or_default() += 1;
        if p.build_bytes > p.cleanable_bytes {
            build_not_cleanable_projects += 1;
            build_not_cleanable_bytes += p.build_bytes - p.cleanable_bytes;
        }
        if let Some(rust) = &p.rust {
            rust_projects += 1;
            rust_cleanable = rust_cleanable.saturating_add(rust.cleanable_bytes);
            rust_profile_cleanable =
                rust_profile_cleanable.saturating_add(rust.profile_cleanable_bytes);
            rust_std_cleanable = rust_std_cleanable.saturating_add(rust.standard_cleanable_bytes);
            if rust.error.is_some() {
                rust_error += 1;
            }
            if !rust.cargo_version_verified {
                rust_unverified += 1;
            }
            if rust.shared {
                rust_shared += 1;
            }
            if rust.outside_authorized {
                rust_outside += 1;
            }
            if rust.target_dir.is_some() {
                rust_with_target += 1;
            }
            rust_build_bytes = rust_build_bytes.saturating_add(p.build_bytes);
            rust_build_cleanable = rust_build_cleanable.saturating_add(p.cleanable_bytes);
            for prof in &rust.profiles {
                for row in &prof.rows {
                    let idx = match row.kind {
                        muxlayer_cleanup::types::RowKind::IncrementalUnit => 0,
                        muxlayer_cleanup::types::RowKind::ProfileArtifacts => 1,
                        muxlayer_cleanup::types::RowKind::UnitArtifacts => 2,
                        muxlayer_cleanup::types::RowKind::Fingerprint => 3,
                        muxlayer_cleanup::types::RowKind::Deps => 4,
                        muxlayer_cleanup::types::RowKind::Build => 5,
                        muxlayer_cleanup::types::RowKind::Doc => 6,
                        muxlayer_cleanup::types::RowKind::Examples => 7,
                        muxlayer_cleanup::types::RowKind::Binary | muxlayer_cleanup::types::RowKind::Unknown => 8,
                    };
                    row_alloc[idx] = row_alloc[idx].saturating_add(row.allocated_bytes);
                    row_reclaim[idx] = row_reclaim[idx].saturating_add(row.reclaimable_bytes);
                    row_count[idx] += 1;
                    let s = format!("{:?}", row.status).to_ascii_lowercase();
                    *status_counts.entry(s).or_default() += 1;
                }
            }
        }
        if get_flag(m, "details") {
            details.push(json!({
                "path": p.path,
                "kind": format!("{:?}", p.kind),
                "kinds": p.kinds.iter().map(|k| format!("{:?}", k)).collect::<Vec<_>>(),
                "status": format!("{:?}", p.status),
                "totalBytes": p.total_bytes,
                "buildBytes": p.build_bytes,
                "sourceBytes": p.source_bytes,
                "depsBytes": p.deps_bytes,
                "otherBytes": p.other_bytes,
                "cleanableBytes": p.cleanable_bytes,
                "cleanableCount": p.cleanable_count,
                "protectedBytes": p.protected_bytes,
                "statusReasons": p.status_reasons,
                "protectedReasons": p.protected_reasons,
                "rust": p.rust.as_ref().map(|r| json!({
                    "error": r.error,
                    "cargoVersion": r.cargo_version,
                    "verified": r.cargo_version_verified,
                    "cleanableBytes": r.cleanable_bytes,
                    "profileCleanableBytes": r.profile_cleanable_bytes,
                    "standardCleanableBytes": r.standard_cleanable_bytes,
                    "shared": r.shared,
                    "buildState": format!("{:?}", r.build_state),
                    "profiles": r.profiles.iter().map(|pr| json!({
                        "dir": pr.dir,
                        "label": pr.label,
                        "incrementalBytes": pr.incremental_bytes,
                        "fingerprintBytes": pr.fingerprint_bytes,
                        "depsBytes": pr.deps_bytes,
                        "buildBytes": pr.build_bytes,
                        "docBytes": pr.doc_bytes,
                        "examplesBytes": pr.examples_bytes,
                        "binaryBytes": pr.binary_bytes,
                        "unknownBytes": pr.unknown_bytes,
                        "cleanableBytes": pr.cleanable_bytes,
                    })).collect::<Vec<_>>(),
                })),
            }));
        }
    }

    // Asset breakdown by kind.
    let mut asset_kinds: BTreeMap<String, Value> = BTreeMap::new();
    for a in snapshot.asset_candidates.values() {
        let e = asset_kinds.entry(a.kind.clone()).or_insert_with(|| {
            json!({
                "count": 0u64, "allocatedBytes": 0u64, "reclaimableBytes": 0u64,
                "cleanable": 0u64, "defaultSelected": 0u64, "reinstall": 0u64,
                "network": 0u64, "commandAction": 0u64, "sharedHardlinkBytes": 0u64,
                "reasonSamples": Vec::<String>::new(),
            })
        });
        e["count"] = json!(e["count"].as_u64().unwrap_or(0) + 1);
        e["allocatedBytes"] = json!(e["allocatedBytes"].as_u64().unwrap_or(0) + a.allocated_bytes);
        e["reclaimableBytes"] =
            json!(e["reclaimableBytes"].as_u64().unwrap_or(0) + a.reclaimable_bytes);
        e["cleanable"] = json!(e["cleanable"].as_u64().unwrap_or(0) + u64::from(a.cleanable));
        e["defaultSelected"] =
            json!(e["defaultSelected"].as_u64().unwrap_or(0) + u64::from(a.default_selected));
        e["reinstall"] = json!(e["reinstall"].as_u64().unwrap_or(0) + u64::from(a.requires_reinstall));
        e["network"] = json!(e["network"].as_u64().unwrap_or(0) + u64::from(a.requires_network));
        e["commandAction"] =
            json!(e["commandAction"].as_u64().unwrap_or(0) + u64::from(a.command_action.is_some()));
        e["sharedHardlinkBytes"] = json!(e["sharedHardlinkBytes"].as_u64().unwrap_or(0)
            + a.shared_hardlink_bytes);
    }
    let asset_cleanable_bytes: u64 = snapshot
        .asset_candidates
        .values()
        .filter(|a| a.cleanable)
        .map(|a| a.reclaimable_bytes)
        .sum();
    let asset_allocated_bytes: u64 = snapshot
        .asset_candidates
        .values()
        .map(|a| a.allocated_bytes)
        .sum();

    let artifacts: Vec<Value> = snapshot
        .candidates
        .values()
        .map(|c| {
            json!({
                "project": c.project_name,
                "unitPath": c.unit_path,
                "allocatedBytes": c.allocated_bytes,
                "reclaimableBytes": c.reclaimable_bytes,
                "sharedHardlinkBytes": c.shared_hardlink_bytes,
                "files": c.files,
                "defaultSelected": c.default_selected,
                "profile": c.profile_label,
            })
        })
        .collect();

    let value = json!({
        "command": "dev-scan",
        "roots": snapshot.roots,
        "authorizedRootsCount": snapshot.authorized_roots.len(),
        "state": match snapshot.state { ScanState::Completed => "completed", ScanState::Cancelled => "cancelled", _ => "other" },
        "totalWallMs": total_wall_ms,
        "peakRssKb": peak_rss_kb(),
        "stats": snapshot.stats,
        "phaseLog": phase_log,
        "errors": {
            "permissionDenied": snapshot.errors.permission_denied,
            "notFound": snapshot.errors.not_found,
            "other": snapshot.errors.other,
            "metadataFailed": snapshot.errors.metadata_failed,
            "truncated": snapshot.errors.truncated,
            "incomplete": snapshot.incomplete,
        },
        "counts": {
            "projects": snapshot.projects.len(),
            "candidates": snapshot.candidates.len(),
            "assets": snapshot.asset_candidates.len(),
            "worktrees": snapshot.worktrees.len(),
            "globalCaches": snapshot.global_caches.len(),
            "rustProjects": rust_projects,
            "rustErrors": rust_error,
            "rustUnverified": rust_unverified,
            "rustShared": rust_shared,
            "rustOutsideAuthorized": rust_outside,
            "rustWithTarget": rust_with_target,
        },
        "projectStatus": project_status,
        "bytes": {
            "projectsTotal": sum_total,
            "build": sum_build,
            "source": sum_source,
            "deps": sum_deps,
            "other": sum_other,
            "projectsCleanable": sum_cleanable,
            "projectsProtected": sum_protected,
            "rustCleanable": rust_cleanable,
            "rustProfileCleanable": rust_profile_cleanable,
            "rustStandardCleanable": rust_std_cleanable,
            "assetAllocated": asset_allocated_bytes,
            "assetCleanableReclaimable": asset_cleanable_bytes,
            "buildNotCleanableProjects": build_not_cleanable_projects,
            "buildNotCleanableBytes": build_not_cleanable_bytes,
        },
        "buildByProjectKind": build_by_project_kind.iter().map(|(k, (b, c))| (k.clone(), json!({"build": b, "cleanable": c}))).collect::<BTreeMap<_, _>>(),
        "rustRows": {
            "order": ["incremental_unit","profile_artifacts","unit_artifacts","fingerprint","deps","build","doc","examples","binary_or_unknown"],
            "allocatedBytes": row_alloc,
            "reclaimableBytes": row_reclaim,
            "counts": row_count,
            "statusCounts": status_counts,
        },
        "assetKinds": asset_kinds,
        "totals": snapshot.totals,
        "topCandidates": artifacts.into_iter().take(20).collect::<Vec<_>>(),
        "details": details,
    });
    emit(&value, get_path(m, "out").as_deref());
}

fn command_disk_scan(m: &HashMap<String, String>) {
    let roots: Vec<PathBuf> = m
        .get("roots")
        .map(|r| split_list(Some(r)).into_iter().map(PathBuf::from).collect())
        .unwrap_or_else(|| vec![PathBuf::from("/")]);
    let with_snapshot = get_flag(m, "snapshot");
    let opts = DiskScanOptions {
        exclusions: Vec::new(),
        tree_node_limit: None,
        snapshot: if with_snapshot {
            Some(SnapshotCollectOptions {
                min_record_bytes: get_u64(m, "min-record-bytes", 256 * 1024),
                home: get_path(m, "home"),
                exclusions: Vec::new(),
                scope_kind: m
                    .get("scope-kind")
                    .cloned()
                    .unwrap_or_else(|| "entireMac".to_string()),
                scope_label_key: "cleanup.scope.entireMac".to_string(),
                scope_fingerprint: "r9".to_string(),
                roots_display: roots.iter().map(|p| p.display().to_string()).collect(),
                volume_ids: Vec::new(),
                generation: 1,
                record_limit: 4_000_000,
            })
        } else {
            None
        },
        home: get_path(m, "home"),
        ..Default::default()
    };
    let started = Instant::now();
    let progress_count = std::sync::atomic::AtomicU64::new(0);
    let out = scan_disk_scope(
        &roots,
        &opts,
        &|| false,
        &|_p| {
            progress_count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        },
    );
    let wall_ms = started.elapsed().as_millis() as u64;
    let d = &out.disk;
    let snapshot_summary = out.scan_snapshot.as_ref().map(|s| {
        let mut package_dirs = 0u64;
        let mut hidden_dirs = 0u64;
        for d in &s.dirs {
            if d.flags & muxlayer_cleanup::snapshot::DIR_PACKAGE != 0 {
                package_dirs += 1;
            }
            if d.flags & muxlayer_cleanup::snapshot::DIR_HIDDEN != 0 {
                hidden_dirs += 1;
            }
        }
        json!({
            "metaDirs": s.dirs.len(),
            "files": s.files.len(),
            "packageDirs": package_dirs,
            "hiddenDirs": hidden_dirs,
            "recordedAllocatedBytes": s.meta.recorded_allocated_bytes,
            "recordedLogicalBytes": s.meta.recorded_logical_bytes,
            "recordedFileCount": s.meta.recorded_files,
            "recordTruncated": s.meta.snapshot_record_truncated,
        })
    });
    let value = json!({
        "command": "disk-scan",
        "roots": roots,
        "wallMs": wall_ms,
        "peakRssKb": peak_rss_kb(),
        "durationMs": d.duration_ms,
        "state": d.state,
        "totalAllocatedBytes": d.total_allocated_bytes,
        "totalLogicalBytes": d.total_logical_bytes,
        "totalFiles": d.total_files,
        "totalDirs": d.total_dirs,
        "totalSymlinks": d.total_symlinks,
        "inaccessibleDirs": d.inaccessible_dirs,
        "cloneUncertain": d.clone_uncertain,
        "fsType": d.fs_type,
        "nodes": d.nodes.len(),
        "errors": d.errors,
        "coverage": d.coverage,
        "counters": out.counters,
        "snapshot": snapshot_summary,
        "progressEvents": progress_count.load(std::sync::atomic::Ordering::Relaxed),
        "topChildren": d.nodes.get(d.root_id).map(|root| {
            let mut kids: Vec<&muxlayer_cleanup::disk::DiskNode> = root.children.iter().filter_map(|id| d.nodes.get(*id)).collect();
            kids.sort_by_key(|n| std::cmp::Reverse(n.allocated_bytes));
            kids.into_iter().take(20).map(|n| json!({
                "name": n.name, "path": n.path, "allocatedBytes": n.allocated_bytes,
                "logicalBytes": n.logical_bytes, "files": n.file_count, "dirs": n.dir_count,
                "package": n.package, "mountPoint": n.mount_point,
            })).collect::<Vec<_>>()
        }),
    });
    emit(&value, get_path(m, "out").as_deref());
}

fn command_accounting(m: &HashMap<String, String>) {
    let path = get_path(m, "path").unwrap_or_else(|| PathBuf::from("."));
    let started = Instant::now();
    let summary = summarize_dir_cancellable(&path, &|_| false, None);
    let wall_ms = started.elapsed().as_millis() as u64;
    emit(
        &json!({
            "command": "accounting",
            "path": path,
            "wallMs": wall_ms,
            "peakRssKb": peak_rss_kb(),
            "allocatedBytes": summary.size.allocated_bytes,
            "logicalBytes": summary.size.logical_bytes,
            "files": summary.size.files,
            "symlinks": summary.size.symlinks,
            "hardlinksDeduped": summary.size.hardlinks_deduped,
            "newestMtimeMs": summary.newest_mtime_ms,
            "error": summary.error,
        }),
        get_path(m, "out").as_deref(),
    );
}

fn command_accounting_fast(m: &HashMap<String, String>) {
    let path = get_path(m, "path").unwrap_or_else(|| PathBuf::from("."));
    let cancel = || false;
    let started = Instant::now();
    let summary = muxlayer_cleanup::accounting::summarize_dir_cancellable_fast(
        &path,
        Some(&cancel),
    );
    let wall_ms = started.elapsed().as_millis() as u64;
    emit(
        &json!({
            "command": "accounting-fast",
            "path": path,
            "wallMs": wall_ms,
            "peakRssKb": peak_rss_kb(),
            "allocatedBytes": summary.size.allocated_bytes,
            "logicalBytes": summary.size.logical_bytes,
            "files": summary.size.files,
            "symlinks": summary.size.symlinks,
            "hardlinksDeduped": summary.size.hardlinks_deduped,
            "error": summary.error,
        }),
        get_path(m, "out").as_deref(),
    );
}

fn command_smart_scan(m: &HashMap<String, String>) {
    let home = get_path(m, "home").unwrap_or_else(default_home);
    let policy = ProtectionPolicy::new(&[], &[]);
    let started = Instant::now();
    let app_discovery = discover_apps(&DiscoverInput {
        home: &home,
        extra_dirs: &[],
        running: &[],
        running_known: false,
        self_path: None,
        policy: &policy,
        probe_tools: get_flag(m, "probe-tools"),
        pkg_receipts: &[],
        caskroom_dirs: &[],
        include_system: false,
        apps_dir: None,
        system_dir: None,
    });
    let apps_ms = started.elapsed().as_millis() as u64;
    let scan_started = Instant::now();
    let scope = SmartScope::default();
    let scan = scan_smart_cancellable(
        &SmartInput {
            home: &home,
            temp_dir: &std::env::temp_dir(),
            installed_apps: &app_discovery.apps,
            running: &[],
            running_known: false,
            policy: &policy,
            now_ms: muxlayer_cleanup::util::now_ms(),
            temp_min_age_days: 7,
            temp_dir_min_age_days: 30,
            log_min_age_days: 7,
            crash_min_age_days: 7,
            scope: &scope,
        },
        &|| false,
    );
    let scan_ms = scan_started.elapsed().as_millis() as u64;
    let items: Vec<Value> = scan
        .items
        .iter()
        .map(|i| {
            json!({
                "path": i.path,
                "ruleId": i.rule_id,
                "category": i.category,
                "allocatedBytes": i.allocated_bytes,
                "logicalBytes": i.logical_bytes,
                "files": i.files,
                "defaultSelected": i.default_selected,
                "selectable": i.selectable,
                "blocked": i.blocked,
                "blockedReason": i.blocked_reason,
                "protected": i.protected,
                "tier": i.tier,
                "risk": i.risk,
                "confidence": i.confidence,
                "guard": i.guard,
                "reason": i.reason,
            })
        })
        .collect();
    emit(
        &json!({
            "command": "smart-scan",
            "home": home,
            "appDiscoveryMs": apps_ms,
            "apps": app_discovery.apps.len(),
            "appErrors": app_discovery.errors.len(),
            "scanMs": scan_ms,
            "peakRssKb": peak_rss_kb(),
            "rulesVersion": scan.rules_version,
            "itemCount": scan.items.len(),
            "defaultBytes": scan.default_bytes,
            "selectableBytes": scan.selectable_bytes,
            "totalBytes": scan.total_bytes,
            "protectedCount": scan.protected_count,
            "blockedCount": scan.blocked_count,
            "inaccessibleCount": scan.inaccessible_count,
            "categories": scan.categories,
            "warnings": scan.warnings,
            "trash": scan.trash,
            "items": items,
        }),
        get_path(m, "out").as_deref(),
    );
}

fn command_dupes(m: &HashMap<String, String>) {
    let roots = split_list(m.get("roots"));
    let min_size = get_u64(m, "min-size", 4 * 1024 * 1024);
    let max_groups = get_u64(m, "max-groups", 2000) as usize;
    let home = get_path(m, "home");
    let policy = ProtectionPolicy::new(&[], &[]);
    let started = Instant::now();
    let result = scan_duplicates_resolved_roots(
        &roots,
        min_size,
        max_groups,
        home.as_deref(),
        &policy,
        &|| false,
        &|_p| {},
    );
    let wall_ms = started.elapsed().as_millis() as u64;
    emit(
        &json!({
            "command": "dupes-scan",
            "wallMs": wall_ms,
            "peakRssKb": peak_rss_kb(),
            "durationMs": result.duration_ms,
            "state": result.state,
            "roots": result.roots,
            "minSizeBytes": result.min_size_bytes,
            "groups": result.groups.len(),
            "hardlinkGroups": result.hardlink_groups.len(),
            "duplicateFileCount": result.duplicate_file_count,
            "reclaimableEstimatedBytes": result.reclaimable_estimated_bytes,
            "candidatesScanned": result.candidates_scanned,
            "unconfirmedCount": result.unconfirmed_count,
            "bytesHashed": result.bytes_hashed,
            "truncated": result.truncated,
            "maxGroups": result.max_groups,
            "errors": result.errors,
            "warnings": result.warnings,
            "counters": result.counters,
            "cloneUncertain": result.clone_uncertain,
            "groupsDetail": result.groups.iter().map(|g| json!({
                "sizeBytes": g.size_bytes,
                "copies": g.copies.iter().map(|c| json!({
                    "name": c.name,
                    "dir": c.dir,
                    "allocatedBytes": c.allocated_bytes,
                    "selectable": c.selectable,
                    "recommendedKeep": c.recommended_keep,
                    "warningTags": c.warning_tags,
                })).collect::<Vec<_>>(),
                "totalAllocatedBytes": g.total_allocated_bytes,
                "reclaimableEstimatedBytes": g.reclaimable_estimated_bytes,
                "cloneUncertain": g.clone_uncertain,
            })).collect::<Vec<_>>(),
            "hardlinkGroupsDetail": result.hardlink_groups.iter().map(|h| json!({
                "dev": h.dev, "ino": h.ino, "sizeBytes": h.size_bytes, "allocatedBytes": h.allocated_bytes,
                "paths": h.paths.len(), "note": h.note,
            })).collect::<Vec<_>>(),
        }),
        get_path(m, "out").as_deref(),
    );
}

fn command_large(m: &HashMap<String, String>) {
    let roots = split_list(m.get("roots"));
    let min_size = get_u64(m, "min-size", 500 * 1024 * 1024);
    let home = get_path(m, "home");
    let policy = ProtectionPolicy::new(&[], &[]);
    let started = Instant::now();
    let result = scan_large_resolved_roots(
        &roots,
        min_size,
        home.as_deref(),
        &policy,
        &|| false,
        &|_p| {},
    );
    let wall_ms = started.elapsed().as_millis() as u64;
    emit(
        &json!({
            "command": "large-scan",
            "wallMs": wall_ms,
            "peakRssKb": peak_rss_kb(),
            "durationMs": result.duration_ms,
            "state": result.state,
            "roots": result.roots,
            "minSizeBytes": result.min_size_bytes,
            "totalFound": result.total_found,
            "filesReturned": result.files.len(),
            "truncated": result.truncated,
            "scannedFiles": result.scanned_files,
            "errors": result.errors,
            "warnings": result.warnings,
            "counters": result.counters,
        }),
        get_path(m, "out").as_deref(),
    );
}

fn command_apps(m: &HashMap<String, String>) {
    let home = get_path(m, "home").unwrap_or_else(default_home);
    let policy = ProtectionPolicy::new(&[], &[]);
    let started = Instant::now();
    let disc = discover_apps(&DiscoverInput {
        home: &home,
        extra_dirs: &[],
        running: &[],
        running_known: false,
        self_path: None,
        policy: &policy,
        probe_tools: get_flag(m, "probe-tools"),
        pkg_receipts: &[],
        caskroom_dirs: &[],
        include_system: false,
        apps_dir: None,
        system_dir: None,
    });
    let discovery_ms = started.elapsed().as_millis() as u64;
    let leftover_started = Instant::now();
    let installed = muxlayer_cleanup::app::installed_bundle_id_set(&disc.apps);
    let leftovers = muxlayer_cleanup::app::scan_leftovers(&muxlayer_cleanup::app::LeftoverInput {
        home: &home,
        installed_bundle_ids: &installed,
        policy: &policy,
    });
    let leftover_ms = leftover_started.elapsed().as_millis() as u64;
    let apps: Vec<Value> = disc
        .apps
        .iter()
        .map(|a| {
            json!({
                "name": a.name, "path": a.path, "bundleId": a.bundle_id,
                "source": a.source, "sourceDetail": a.source_detail,
                "signed": a.signed, "officialUninstall": a.official_uninstall,
                "officialReasons": a.official_reasons, "uninstallable": a.uninstallable,
                "batchEligible": a.batch_eligible, "protected": a.protected,
                "protectedReason": a.protected_reason, "sensitive": a.sensitive,
                "allocatedBytes": a.size.allocated_bytes, "sizeKnown": a.size.size_known,
                "hasMasReceipt": a.has_mas_receipt, "incomplete": a.incomplete_bundle,
                "blockedReasons": a.blocked_reasons,
            })
        })
        .collect();
    let leftovers_json: Vec<Value> = leftovers
        .items
        .iter()
        .map(|l| {
            json!({
                "path": l.path, "category": l.category, "evidence": l.evidence,
                "confidence": l.confidence, "selectable": l.selectable,
                "shared": l.shared, "protected": l.protected, "reason": l.reason,
                "allocatedBytes": l.allocated_bytes,
            })
        })
        .collect();
    emit(
        &json!({
            "command": "apps",
            "home": home,
            "discoveryMs": discovery_ms,
            "leftoverMs": leftover_ms,
            "peakRssKb": peak_rss_kb(),
            "appCount": disc.apps.len(),
            "errors": disc.errors,
            "apps": apps,
            "leftoverCount": leftovers.items.len(),
            "leftoverWarnings": leftovers.warnings,
            "leftovers": leftovers_json,
        }),
        get_path(m, "out").as_deref(),
    );
}

fn command_kinds(m: &HashMap<String, String>) {
    let roots = split_list(m.get("roots"));
    let home = get_path(m, "home").unwrap_or_else(default_home);
    let cancel = || false;
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    for root in &roots {
        for entry in walkdir::WalkDir::new(root)
            .max_depth(26)
            .follow_links(false)
            .into_iter()
            .filter_map(|e| e.ok())
        {
            let name = entry.file_name().to_string_lossy().to_string();
            if matches!(
                name.as_str(),
                "Cargo.toml"
                    | "package.json"
                    | "go.mod"
                    | "pyproject.toml"
                    | "requirements.txt"
                    | "setup.py"
                    | "Package.swift"
                    | "pom.xml"
                    | "build.gradle"
                    | "CMakeLists.txt"
                    | "Podfile"
                    | "composer.json"
                    | "Gemfile"
                    | "mix.exs"
                    | "pubspec.yaml"
                    | "Dockerfile"
                    | "docker-compose.yml"
                    | "flake.nix"
                    | "build.zig"
                    | "tsconfig.json"
            ) {
                *counts.entry(name).or_default() += 1;
            }
        }
    }
    let _ = home;
    let _ = cancel;
    emit(
        &json!({
            "command": "marker-census",
            "roots": roots,
            "markers": counts,
        }),
        get_path(m, "out").as_deref(),
    );
}


fn command_quarantine_probe(m: &HashMap<String, String>) {
    use muxlayer_cleanup::fileops::{
        capture_target, purge_quarantined, quarantine_move, restore_quarantined,
    };
    let target = get_path(m, "target").expect("--target required");
    let qroot = get_path(m, "qroot").expect("--qroot required");
    let plan_id = "r9probeplan".to_string();
    let entry_id = "r9probeentry".to_string();
    let avail0 = muxlayer_cleanup::fs_safety::volume_available_bytes(&qroot);
    let (planned, meta) = match capture_target(&target) {
        Ok(v) => v,
        Err(e) => {
            emit(
                &json!({"command":"quarantine-probe","target":target,"error":e.kind,"message":e.message}),
                get_path(m, "out").as_deref(),
            );
            return;
        }
    };
    let moved = match quarantine_move(&target, &qroot, &plan_id, &entry_id, &planned) {
        Ok(v) => v,
        Err(e) => {
            emit(
                &json!({"command":"quarantine-probe","target":target,"stage":"move","error":e.kind,"message":e.message}),
                get_path(m, "out").as_deref(),
            );
            return;
        }
    };
    let avail1 = muxlayer_cleanup::fs_safety::volume_available_bytes(&qroot);
    let qpath = PathBuf::from(&moved.quarantine_path);
    let parent = target.parent().map(|p| p.to_path_buf()).unwrap_or_else(|| PathBuf::from("/"));
    let restored = match restore_quarantined(
        &qroot,
        &qpath,
        &target,
        &planned,
        true,
        std::slice::from_ref(&parent),
    ) {
        Ok(v) => v,
        Err(e) => {
            emit(
                &json!({
                    "command":"quarantine-probe","target":target,"stage":"restore",
                    "error":e.kind,"message":e.message,
                    "capturedAllocatedBytes":meta.allocated_bytes,
                    "capturedLogicalBytes":meta.logical_bytes,
                    "movedAllocatedBytes":moved.allocated_bytes,
                    "availableBefore":avail0,"availableAfterMove":avail1,
                }),
                get_path(m, "out").as_deref(),
            );
            return;
        }
    };
    let avail2 = muxlayer_cleanup::fs_safety::volume_available_bytes(&qroot);
    // Second cycle: quarantine then purge.
    let (planned2, meta2) = capture_target(&target).unwrap();
    let moved2 = quarantine_move(&target, &qroot, &plan_id, "r9probeentry2", &planned2).unwrap();
    let qpath2 = PathBuf::from(&moved2.quarantine_path);
    let purge = purge_quarantined(
        &qroot,
        &qpath2,
        planned2.identity.dev,
        planned2.identity.ino,
        &planned2.kind,
        &|| false,
    );
    let avail3 = muxlayer_cleanup::fs_safety::volume_available_bytes(&qroot);
    let purge_json = match &purge {
        Ok(p) => json!({
            "status": format!("{:?}", p.status),
            "reasonCode": p.reason_code,
            "reason": p.reason,
            "freedBytes": p.freed_bytes,
            "sharedHardlinkBytes": p.shared_hardlink_bytes,
            "filesDeleted": p.files_deleted,
            "filesRemaining": p.files_remaining,
        }),
        Err(e) => json!({"ok": false, "kind": e.kind, "message": e.message}),
    };
    let purge_error_json = match &purge {
        Err(e) => json!({"kind": e.kind, "message": e.message}),
        Ok(_) => Value::Null,
    };
    let value = json!({
        "command": "quarantine-probe",
        "target": target,
        "kind": planned.kind,
        "capturedAllocatedBytes": meta.allocated_bytes,
        "capturedLogicalBytes": meta.logical_bytes,
        "capturedFiles": meta.files,
        "capturedDirs": meta.dirs,
        "movedAllocatedBytes": moved.allocated_bytes,
        "quarantinePath": moved.quarantine_path,
        "restoredPath": restored.original_path,
        "restoreCreatedParent": restored.created_parent,
        "purge": purge_json,
        "purgeError": purge_error_json,
        "availableBefore": avail0,
        "availableAfterMove": avail1,
        "availableAfterRestore": avail2,
        "availableAfterPurge": avail3,
        "reportedFreedBytes": purge.as_ref().ok().map(|p| p.freed_bytes),
        "actualAvailableDeltaFromBefore": avail3.zip(avail0).map(|(a,b)| a as i64 - b as i64),
        "actualAvailableDeltaFromRestoreToPurge": avail3.zip(avail2).map(|(a,b)| a as i64 - b as i64),
        "capturedSecondAllocatedBytes": meta2.allocated_bytes,
    });
    emit(&value, get_path(m, "out").as_deref());
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let (cmd, m) = arg_map(&args);
    match cmd.as_str() {
        "dev-scan" => command_dev_scan(&m),
        "disk-scan" => command_disk_scan(&m),
        "accounting" => command_accounting(&m),
        "accounting-fast" => command_accounting_fast(&m),
        "smart-scan" => command_smart_scan(&m),
        "dupes-scan" => command_dupes(&m),
        "large-scan" => command_large(&m),
        "apps" => command_apps(&m),
        "marker-census" => command_kinds(&m),
        "quarantine-probe" => command_quarantine_probe(&m),
        other => {
            eprintln!("unknown command: {other}");
            std::process::exit(2);
        }
    }
    let _ = ProjectKind::Git;
}
