use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime};

use muxlayer_cleanup::execute::{execute_plan, ExecuteOptions};
use muxlayer_cleanup::fs_safety::{
    acquire_lock, probe_cargo_locks, probe_lock, CargoLockState, LockState,
};
use muxlayer_cleanup::plan::{create_plan, CreatePlanInput, PlanStore};
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::scan::{scan, ScanOptions};
use muxlayer_cleanup::types::{
    ExecProgress, OutcomeStatus, Plan, PlanState, ProtectionRule, ScanSnapshot,
};
use tempfile::TempDir;

fn base(tmp: &TempDir) -> PathBuf {
    fs::canonicalize(tmp.path()).unwrap()
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn cargo(dir: &Path, args: &[&str], slow_ms: Option<u64>) -> Command {
    let mut cmd = Command::new("cargo");
    cmd.args(args).current_dir(dir);
    cmd.env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_BUILD_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .env("CARGO_BUILD_RUSTC_WRAPPER", "")
        .env("CARGO_INCREMENTAL", "1");
    if let Some(ms) = slow_ms {
        cmd.env("SLOW_BUILD_MS", ms.to_string());
    }
    cmd
}

fn build(dir: &Path) {
    let out = cargo(dir, &["build"], None).output().unwrap();
    assert!(
        out.status.success(),
        "cargo build failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn run_ok(dir: &Path, args: &[&str]) -> String {
    let out = cargo(dir, args, None).output().unwrap();
    assert!(
        out.status.success(),
        "cargo {:?} failed in {}: {}",
        args,
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn make_project(dir: &Path, name: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    )
    .unwrap();
    fs::write(
        dir.join("src/main.rs"),
        format!(
            "fn main() {{ println!(\"{name}-ok {{}}\", add(2, 3)); }}\nfn add(a: i32, b: i32) -> i32 {{ a + b }}\n#[cfg(test)] mod tests {{ #[test] fn ok() {{ assert_eq!(super::add(2,3), 5); }} }}\n"
        ),
    )
    .unwrap();
    fs::write(
        dir.join("build.rs"),
        "fn main() { if let Ok(ms) = std::env::var(\"SLOW_BUILD_MS\") { if let Ok(ms) = ms.parse::<u64>() { std::thread::sleep(std::time::Duration::from_millis(ms)); } } }\n",
    )
    .unwrap();
}

fn setup(root: &Path, names: &[&str]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for name in names {
        let dir = root.join(name);
        make_project(&dir, name);
        build(&dir);
        out.push(dir);
    }
    out
}

fn rule(id: &str, kind: &str, value: &str) -> ProtectionRule {
    ProtectionRule {
        id: id.into(),
        kind: kind.into(),
        value: value.into(),
        note: None,
    }
}

fn scan_root(root: &Path, rules: Vec<ProtectionRule>) -> ScanSnapshot {
    let options = ScanOptions {
        scan_id: "scan-1".into(),
        generation: 1,
        roots: vec![root.to_path_buf()],
        authorized_roots: None,
        user_rules: rules,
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
    assert_eq!(snap.state, muxlayer_cleanup::types::ScanState::Completed);
    snap
}

fn ids_for(snap: &ScanSnapshot, project_path: &Path) -> Vec<String> {
    let display = project_path.to_string_lossy().to_string();
    let project = snap
        .projects
        .iter()
        .find(|p| p.path == display)
        .unwrap_or_else(|| panic!("project {display} not in scan"));
    let mut ids: Vec<String> = snap
        .candidates
        .values()
        .filter(|c| c.project_id == project.id)
        .map(|c| c.id.clone())
        .collect();
    ids.sort();
    assert!(!ids.is_empty(), "no candidates for {}", project.name);
    ids
}

fn make_plan(
    snap: &ScanSnapshot,
    selected: &[String],
    rules: &[ProtectionRule],
    roots: &[PathBuf],
    now: i64,
    ttl: i64,
    cargo_verified: bool,
) -> Result<Plan, muxlayer_cleanup::types::PlanError> {
    let policy = ProtectionPolicy::new(rules, &[]);
    let resolved_roots: Vec<PathBuf> = snap
        .authorized_roots
        .iter()
        .cloned()
        .chain(roots.iter().cloned())
        .collect::<std::collections::HashSet<_>>()
        .into_iter()
        .collect();
    create_plan(&CreatePlanInput {
        plan_id: "plan-1",
        scan_id: &snap.scan_id,
        generation: snap.generation,
        confirm_token: "token-123",
        selected_ids: selected,
        candidates: &snap.candidates,
        asset_candidates: &snap.asset_candidates,
        worktrees: &snap.worktrees,
        policy: &policy,
        authorized_roots: &resolved_roots,
        now_ms: now,
        ttl_ms: ttl,
        cargo_verified,
        live_cargo_version: &muxlayer_cleanup::rustmod::cargo_version().unwrap_or_default(),
        allowed_global_trees: &[],
        live_global_env: None,
    })
}

#[test]
fn plan_creation_validation_and_plan_store_state_machine() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let dirs = setup(&root, &["alpha", "beta"]);
    let snap = scan_root(&root, vec![]);
    let alpha_ids = ids_for(&snap, &dirs[0]);
    let beta_ids = ids_for(&snap, &dirs[1]);
    let now = now_ms();
    let roots = vec![root.clone()];

    // Zero selection rejected.
    let err = make_plan(&snap, &[], &[], &roots, now, 600_000, true).unwrap_err();
    assert_eq!(err.code, "EMPTY_SELECTION");

    // Invalid ID rejected (protected/unknown candidates are not in the map).
    let err = make_plan(
        &snap,
        &["does-not-exist".into()],
        &[],
        &roots,
        now,
        600_000,
        true,
    )
    .unwrap_err();
    assert_eq!(err.code, "CLEANUP_PLAN_INVALID_ITEM");

    // Single selection plans exactly that candidate (duplicates deduped).
    let dup = vec![alpha_ids[0].clone(), alpha_ids[0].clone()];
    let plan = make_plan(&snap, &dup, &[], &roots, now, 600_000, true).unwrap();
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.items[0].candidate.id, alpha_ids[0]);
    assert_eq!(plan.skipped.len(), 0);
    assert_eq!(plan.expires_at_ms, now + 600_000);
    assert_eq!(plan.confirm_token, "token-123");
    assert_eq!(plan.totals.item_count, 1);
    assert_eq!(
        plan.totals.freed_bytes,
        snap.candidates[&alpha_ids[0]].reclaimable_bytes
    );

    // Protection added after scan shrinks the plan and records the skip.
    let mut all: Vec<String> = alpha_ids.clone();
    all.extend(beta_ids.clone());
    let protect_alpha = vec![rule(
        "p1",
        "pattern",
        &format!("{}/target", dirs[0].display()),
    )];
    let plan2 = make_plan(&snap, &all, &protect_alpha, &roots, now, 600_000, true).unwrap();
    assert!(plan2
        .items
        .iter()
        .all(|i| i.candidate.project_name == "beta"));
    assert_eq!(plan2.items.len(), beta_ids.len());
    assert_eq!(plan2.skipped.len(), alpha_ids.len());
    assert!(plan2.skipped.iter().all(|s| s.reason_code == "PROTECTED"));

    // Only protected selections -> plan creation rejected with PROTECTED.
    let err = make_plan(
        &snap,
        &[alpha_ids[0].clone()],
        &protect_alpha,
        &roots,
        now,
        600_000,
        true,
    )
    .unwrap_err();
    assert_eq!(err.code, "PROTECTED");

    // Unverified cargo version blocks planning.
    let err = make_plan(
        &snap,
        &[alpha_ids[0].clone()],
        &[],
        &roots,
        now,
        600_000,
        false,
    )
    .unwrap_err();
    assert_eq!(err.code, "BUILD_STATE_UNKNOWN");

    // PlanStore: one-shot execution, token check, expiry.
    let mut store = PlanStore::new();
    store.insert(plan.clone());
    match store.begin_execute(&plan.id, "wrong-token", now) {
        Err(e) => assert_eq!(e.code, "INVALID_INPUT"),
        Ok(_) => panic!("wrong token must be rejected"),
    }
    let snapshot_for_exec = store
        .begin_execute(&plan.id, "token-123", now)
        .expect("begin");
    assert_eq!(snapshot_for_exec.state, PlanState::Pending);
    assert_eq!(store.get(&plan.id).unwrap().state, PlanState::Running);
    assert_eq!(
        store
            .begin_execute(&plan.id, "token-123", now)
            .unwrap_err()
            .code,
        "PLAN_ALREADY_EXECUTED"
    );
    store.finish(&plan.id, PlanState::Completed);
    assert_eq!(
        store
            .begin_execute(&plan.id, "token-123", now)
            .unwrap_err()
            .code,
        "PLAN_ALREADY_EXECUTED"
    );

    // Expired plan rejected before anything happens.
    let expiring = make_plan(&snap, &[beta_ids[0].clone()], &[], &roots, now, 1000, true).unwrap();
    let mut store2 = PlanStore::new();
    store2.insert(expiring.clone());
    let err = store2
        .begin_execute(&expiring.id, "token-123", now + 5_000)
        .unwrap_err();
    assert_eq!(err.code, "PLAN_EXPIRED");
    assert_eq!(store2.get(&expiring.id).unwrap().state, PlanState::Expired);
    // Missing plan id rejected.
    assert_eq!(
        store2.begin_execute("missing", "t", now).unwrap_err().code,
        "PLAN_EXPIRED"
    );
}

fn exec_options<'a>(
    policy: &'a ProtectionPolicy,
    roots: &'a [PathBuf],
    cancel: &'a dyn Fn() -> bool,
    now: i64,
    progress: &'a mut dyn FnMut(ExecProgress),
) -> ExecuteOptions<'a> {
    let live: &'static str = Box::leak(
        muxlayer_cleanup::rustmod::cargo_version()
            .unwrap_or_default()
            .into_boxed_str(),
    );
    ExecuteOptions {
        policy,
        authorized_roots: roots,
        cancel,
        now_ms: now,
        cargo_verified: true,
        live_cargo_version: live,
        allowed_global_trees: &[],
        live_global_env: None,
        active_tasks: &[],
        events: None,
        progress,
    }
}

#[test]
fn single_project_cleanup_removes_only_incremental_and_rebuilds() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let dirs = setup(&root, &["alpha"]);
    let proj = &dirs[0];
    fs::write(proj.join(".env"), "KEEP=1\n").unwrap();
    let secret_bytes = fs::read(proj.join(".env")).unwrap();
    let source_bytes = fs::read(proj.join("src/main.rs")).unwrap();
    let snap = scan_root(&root, vec![]);
    let ids = ids_for(&snap, proj);
    let now = now_ms();
    let roots = vec![root.clone()];
    let plan = make_plan(&snap, &ids, &[], &roots, now, 600_000, true).unwrap();
    let units: Vec<PathBuf> = plan
        .items
        .iter()
        .map(|i| PathBuf::from(&i.candidate.unit_path))
        .collect();
    assert!(!units.is_empty());
    let planned: u64 = plan
        .items
        .iter()
        .map(|i| i.candidate.reclaimable_bytes)
        .sum();

    let policy = ProtectionPolicy::new(&[], &[]);
    let cancel = || false;
    let mut progress_events = Vec::new();
    let mut progress = |p: ExecProgress| progress_events.push(p);
    let mut opts = exec_options(&policy, &roots, &cancel, now + 1000, &mut progress);
    let report = execute_plan(&plan, &mut opts).expect("execute");
    assert_eq!(report.status, PlanState::Completed, "{:?}", report.outcomes);
    assert_eq!(report.totals.total, ids.len());
    assert_eq!(report.totals.completed, ids.len());
    assert_eq!(report.totals.freed_bytes, planned);
    assert_eq!(report.totals.planned_bytes, planned);
    assert_eq!(report.totals.skipped_bytes, 0);
    assert_eq!(report.totals.failed_bytes, 0);
    assert!(report.totals.observed_volume_delta_bytes.is_some());
    assert!(progress_events
        .iter()
        .any(|e| e.current_project.as_deref() == Some("alpha")));
    assert_eq!(progress_events.last().unwrap().done_items, ids.len());

    for item in &plan.items {
        let c = &item.candidate;
        assert!(
            !Path::new(&c.unit_path).exists(),
            "unit should be deleted: {}",
            c.unit_path
        );
        assert!(
            Path::new(&c.lock.path).exists(),
            "lock file must be preserved"
        );
    }
    let profile = proj.join("target/debug");
    assert!(profile.join(".cargo-lock").exists());
    assert!(profile.join("alpha").exists(), "final binary preserved");
    assert!(profile.join(".fingerprint").exists());
    assert!(profile.join("deps").exists());
    assert!(profile.join("build").exists());
    assert!(proj.join(".env").exists());
    assert_eq!(fs::read(proj.join(".env")).unwrap(), secret_bytes);
    assert_eq!(fs::read(proj.join("src/main.rs")).unwrap(), source_bytes);

    // Rebuild, test and run after cleanup.
    build(proj);
    let test_out = run_ok(proj, &["test"]);
    assert!(test_out.contains("1 passed"), "{test_out}");
    let run_out = run_ok(proj, &["run", "-q"]);
    assert!(run_out.contains("alpha-ok 5"), "{run_out}");
}

#[test]
fn negative_controls_changed_content_missing_lock_protection_rename_expiry_and_busy_lock() {
    let policy = ProtectionPolicy::new(&[], &[]);
    let cancel = || false;
    let mut prog = |_p: ExecProgress| {};

    // Helper: fresh project + scan + single-candidate selection.
    let setup_single = |name: &str| -> (TempDir, PathBuf, Vec<PathBuf>, ScanSnapshot, String) {
        let tmp = TempDir::new().unwrap();
        let root = base(&tmp);
        let dirs = setup(&root, &[name]);
        let snap = scan_root(&root, vec![]);
        let ids = ids_for(&snap, &dirs[0]);
        (tmp, root, dirs, snap, ids[0].clone())
    };

    // (a) Unit content modified after plan.
    {
        let (_tmp, root, dirs, snap, id) = setup_single("neg-a");
        let now = now_ms();
        let roots = vec![root.clone()];
        let plan = make_plan(
            &snap,
            std::slice::from_ref(&id),
            &[],
            &roots,
            now,
            600_000,
            true,
        )
        .unwrap();
        let unit = PathBuf::from(&plan.items[0].candidate.unit_path);
        fs::write(unit.join("extra.txt"), b"new content").unwrap();
        let mut opts = exec_options(&policy, &roots, &cancel, now + 10, &mut prog);
        let report = execute_plan(&plan, &mut opts).unwrap();
        assert_eq!(report.outcomes[0].status, OutcomeStatus::Skipped);
        assert_eq!(
            report.outcomes[0].reason_code.as_deref(),
            Some("DIR_CHANGED")
        );
        assert_eq!(report.totals.freed_bytes, 0);
        assert!(unit.exists());
        assert_eq!(fs::read(unit.join("extra.txt")).unwrap(), b"new content");
        assert!(dirs[0].join("target/debug/neg-a").exists());
    }

    // (b) Unit directory renamed after plan -> skipped, renamed dir intact.
    {
        let (_tmp, root, dirs, snap, id) = setup_single("neg-b");
        let now = now_ms();
        let roots = vec![root.clone()];
        let plan = make_plan(&snap, &[id], &[], &roots, now, 600_000, true).unwrap();
        let unit = PathBuf::from(&plan.items[0].candidate.unit_path);
        let moved = unit.with_file_name("s-renamed-by-user");
        fs::rename(&unit, &moved).unwrap();
        let mut opts = exec_options(&policy, &roots, &cancel, now + 10, &mut prog);
        let report = execute_plan(&plan, &mut opts).unwrap();
        assert_eq!(report.outcomes[0].status, OutcomeStatus::Skipped);
        assert_eq!(report.totals.freed_bytes, 0);
        assert!(moved.exists());
        assert!(dirs[0].join("target/debug/neg-b").exists());
    }

    // (c) Lock missing after plan.
    {
        let (_tmp, root, dirs, snap, id) = setup_single("neg-c");
        let now = now_ms();
        let roots = vec![root.clone()];
        let plan = make_plan(&snap, &[id], &[], &roots, now, 600_000, true).unwrap();
        let lock = PathBuf::from(&plan.items[0].candidate.lock.path);
        fs::remove_file(&lock).unwrap();
        let unit = PathBuf::from(&plan.items[0].candidate.unit_path);
        let mut opts = exec_options(&policy, &roots, &cancel, now + 10, &mut prog);
        let report = execute_plan(&plan, &mut opts).unwrap();
        assert_eq!(report.outcomes[0].status, OutcomeStatus::Skipped);
        assert_eq!(
            report.outcomes[0].reason_code.as_deref(),
            Some("BUILD_STATE_UNKNOWN")
        );
        assert!(unit.exists());
        assert_eq!(report.totals.freed_bytes, 0);
        assert!(dirs[0].join("target/debug/neg-c").exists());
    }

    // (d) Lock replaced by a directory -> unknown state, skipped.
    {
        let (_tmp, root, dirs, snap, id) = setup_single("neg-d");
        let now = now_ms();
        let roots = vec![root.clone()];
        let plan = make_plan(&snap, &[id], &[], &roots, now, 600_000, true).unwrap();
        let lock = PathBuf::from(&plan.items[0].candidate.lock.path);
        let unit = PathBuf::from(&plan.items[0].candidate.unit_path);
        fs::remove_file(&lock).unwrap();
        fs::create_dir(&lock).unwrap();
        let mut opts = exec_options(&policy, &roots, &cancel, now + 10, &mut prog);
        let report = execute_plan(&plan, &mut opts).unwrap();
        assert!(report
            .outcomes
            .iter()
            .all(|o| o.status == OutcomeStatus::Skipped));
        assert_eq!(report.totals.freed_bytes, 0);
        assert!(unit.exists());
        assert!(dirs[0].join("target/debug/neg-d").exists());
    }

    // (e) Protection added after plan creation -> skipped PROTECTED.
    {
        let (_tmp, root, dirs, snap, id) = setup_single("neg-e");
        let now = now_ms();
        let roots = vec![root.clone()];
        let plan = make_plan(&snap, &[id], &[], &roots, now, 600_000, true).unwrap();
        let protected_policy = ProtectionPolicy::new(
            &[rule(
                "late",
                "path",
                dirs[0].join("target").to_str().unwrap(),
            )],
            &[],
        );
        let mut opts = exec_options(&protected_policy, &roots, &cancel, now + 10, &mut prog);
        let report = execute_plan(&plan, &mut opts).unwrap();
        assert_eq!(report.outcomes[0].status, OutcomeStatus::Skipped);
        assert_eq!(report.outcomes[0].reason_code.as_deref(), Some("PROTECTED"));
        assert_eq!(report.totals.freed_bytes, 0);
        assert!(Path::new(&plan.items[0].candidate.unit_path).exists());
        // Expired plan rejected before acting.
        let mut opts = exec_options(&protected_policy, &roots, &cancel, now + 999_999, &mut prog);
        assert_eq!(
            execute_plan(&plan, &mut opts).unwrap_err().code,
            "PLAN_EXPIRED"
        );
    }

    // (f) Unit replaced with a fresh identical-looking directory (new inode).
    {
        let (_tmp, root, _dirs, snap, id) = setup_single("neg-f");
        let now = now_ms();
        let roots = vec![root.clone()];
        let plan = make_plan(&snap, &[id], &[], &roots, now, 600_000, true).unwrap();
        let unit = PathBuf::from(&plan.items[0].candidate.unit_path);
        let snapshot = plan.items[0].candidate.snapshot.clone();
        fs::remove_dir_all(&unit).unwrap();
        fs::create_dir_all(&unit).unwrap();
        for f in &snapshot.files {
            fs::write(unit.join(&f.name), vec![b'z'; f.size as usize]).unwrap();
        }
        let mut opts = exec_options(&policy, &roots, &cancel, now + 10, &mut prog);
        let report = execute_plan(&plan, &mut opts).unwrap();
        assert_eq!(report.outcomes[0].status, OutcomeStatus::Skipped);
        assert_eq!(report.totals.freed_bytes, 0);
        for f in &snapshot.files {
            assert!(unit.join(&f.name).exists(), "replacement files must stay");
        }
    }

    // (g) Lock held externally (concurrent build lock) -> skipped BUILD_IN_PROGRESS.
    {
        let (_tmp, root, _dirs, snap, id) = setup_single("neg-g");
        let now = now_ms();
        let roots = vec![root.clone()];
        let plan = make_plan(&snap, &[id], &[], &roots, now, 600_000, true).unwrap();
        let lock_path = PathBuf::from(&plan.items[0].candidate.lock.path);
        let profile_dir = lock_path.parent().unwrap().to_path_buf();
        let identity = match probe_lock(&profile_dir) {
            LockState::Idle(id) => id,
            other => panic!("expected idle, got {other:?}"),
        };
        let guard = acquire_lock(&lock_path, &identity).unwrap();
        let mut opts = exec_options(&policy, &roots, &cancel, now + 10, &mut prog);
        let report = execute_plan(&plan, &mut opts).unwrap();
        assert_eq!(report.outcomes[0].status, OutcomeStatus::Skipped);
        assert_eq!(
            report.outcomes[0].reason_code.as_deref(),
            Some("BUILD_IN_PROGRESS")
        );
        assert_eq!(report.totals.freed_bytes, 0);
        assert!(Path::new(&plan.items[0].candidate.unit_path).exists());
        guard.unlock();
    }

    // (h) Real cargo build in progress when planning -> BUILD_IN_PROGRESS.
    {
        let (_tmp, root, dirs, snap, id) = setup_single("neg-h");
        let now = now_ms();
        let roots = vec![root.clone()];
        let main_rs = dirs[0].join("src/main.rs");
        let src = fs::read_to_string(&main_rs).unwrap();
        fs::write(&main_rs, format!("{src}\n// trigger slow rebuild\n")).unwrap();
        let mut child = cargo(&dirs[0], &["build"], Some(1500))
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let profile = dirs[0].join("target/debug");
        let saw_building = {
            let start = Instant::now();
            loop {
                if matches!(probe_lock(&profile), LockState::Building) {
                    break true;
                }
                if start.elapsed() > Duration::from_secs(10) {
                    break false;
                }
                std::thread::sleep(Duration::from_millis(30));
            }
        };
        assert!(saw_building, "cargo build should be holding profile lock");
        let err = make_plan(&snap, &[id], &[], &roots, now, 600_000, true).unwrap_err();
        assert_eq!(err.code, "BUILD_IN_PROGRESS");
        let status = child.wait().unwrap();
        assert!(status.success());
    }

    // (i) Holding only a secondary Cargo lock (artifact/build lock) must block
    // the plan even while `.cargo-lock` itself is idle.
    {
        let (_tmp, root, _dirs, snap, id) = setup_single("neg-i");
        let now = now_ms();
        let roots = vec![root.clone()];
        let plan = make_plan(&snap, &[id.clone()], &[], &roots, now, 600_000, true).unwrap();
        let locks = match probe_cargo_locks(Path::new(&plan.items[0].candidate.profile_dir)) {
            CargoLockState::Idle(locks) => locks,
            other => panic!("expected idle locks, got {other:?}"),
        };
        assert_eq!(
            plan.items[0].candidate.locks.len(),
            locks.len(),
            "plan must snapshot every Cargo lock present in the profile dir"
        );
        if locks.len() < 2 {
            eprintln!("skip secondary-lock assertion: this Cargo writes only {} lock file", locks.len());
            return;
        }
        let (secondary_path, secondary_id) = locks.last().unwrap().clone();
        let guard = acquire_lock(&secondary_path, &secondary_id).unwrap();
        let err = make_plan(&snap, &[id], &[], &roots, now, 600_000, true).unwrap_err();
        assert_eq!(err.code, "BUILD_IN_PROGRESS", "{err:?}");
        guard.unlock();
    }

    // (j) A lock file appearing after scan (lock set changed) must make the
    // stale plan fail closed instead of assuming the old lock set is complete.
    {
        let (_tmp, root, _dirs, snap, id) = setup_single("neg-j");
        let now = now_ms();
        let roots = vec![root.clone()];
        let plan = make_plan(&snap, &[id], &[], &roots, now, 600_000, true).unwrap();
        let profile = PathBuf::from(&plan.items[0].candidate.profile_dir);
        // Remove a lock before scanning: scan snapshots the reduced set.
        let extra = profile.join(".cargo-artifact-lock");
        let had_extra = extra.is_file();
        let extra_data = if had_extra { fs::read(&extra).unwrap() } else { Vec::new() };
        if had_extra {
            fs::remove_file(&extra).unwrap();
        }
        let snap2 = scan_root(&root, vec![]);
        let id2 = ids_for(&snap2, &root.join("neg-j")).pop().expect("candidate");
        let plan2 = make_plan(&snap2, &[id2.clone()], &[], &roots, now + 1, 600_000, true).unwrap();
        // Restore/create the extra lock after scan -> set differs from snapshot.
        fs::write(&extra, &extra_data).unwrap();
        let err = make_plan(&snap2, &[id2], &[], &roots, now + 2, 600_000, true).unwrap_err();
        assert_eq!(err.code, "BUILD_STATE_UNKNOWN", "{err:?}");
        let _ = plan;
        let _ = plan2;
    }
}

#[test]
fn batch_execution_skips_protected_and_busy_but_cleans_eligible() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let dirs = setup(&root, &["p1", "p2", "p3"]);
    let snap = scan_root(&root, vec![]);
    let ids1 = ids_for(&snap, &dirs[0]);
    let ids2 = ids_for(&snap, &dirs[1]);
    let ids3 = ids_for(&snap, &dirs[2]);
    let mut all = Vec::new();
    all.extend(ids1.clone());
    all.extend(ids2.clone());
    all.extend(ids3.clone());
    let now = now_ms();
    let roots = vec![root.clone()];
    let plan = make_plan(&snap, &all, &[], &roots, now, 600_000, true).unwrap();
    assert_eq!(plan.items.len(), all.len());

    // After plan creation: protect p2, hold p3's lock externally.
    let policy = ProtectionPolicy::new(
        &[rule(
            "late-p2",
            "path",
            dirs[1].join("target").to_str().unwrap(),
        )],
        &[],
    );
    let p3_lock = dirs[2].join("target/debug/.cargo-lock");
    let p3_identity = match probe_lock(&dirs[2].join("target/debug")) {
        LockState::Idle(id) => id,
        other => panic!("expected idle, got {other:?}"),
    };
    let guard = acquire_lock(&p3_lock, &p3_identity).unwrap();
    let cancel = || false;
    let mut prog = |_p: ExecProgress| {};
    let mut opts = exec_options(&policy, &roots, &cancel, now + 100, &mut prog);
    let report = execute_plan(&plan, &mut opts).unwrap();
    guard.unlock();

    let p1_ok = report
        .outcomes
        .iter()
        .filter(|o| o.project_name == "p1")
        .all(|o| o.status == OutcomeStatus::Completed);
    let p2_skipped = report
        .outcomes
        .iter()
        .filter(|o| o.project_name == "p2")
        .all(|o| {
            o.status == OutcomeStatus::Skipped && o.reason_code.as_deref() == Some("PROTECTED")
        });
    let p3_busy = report
        .outcomes
        .iter()
        .filter(|o| o.project_name == "p3")
        .all(|o| {
            o.status == OutcomeStatus::Skipped
                && o.reason_code.as_deref() == Some("BUILD_IN_PROGRESS")
        });
    assert!(p1_ok && p2_skipped && p3_busy, "{:?}", report.outcomes);
    assert_eq!(report.status, PlanState::PartiallyCompleted);
    let expected_freed: u64 = plan
        .items
        .iter()
        .filter(|i| i.candidate.project_name == "p1")
        .map(|i| i.candidate.reclaimable_bytes)
        .sum();
    assert_eq!(report.totals.freed_bytes, expected_freed);
    assert_eq!(report.totals.completed, ids1.len());
    assert_eq!(report.totals.skipped, ids2.len() + ids3.len());
    assert!(report.totals.skipped_bytes > 0);
    // p2/p3 files untouched.
    for item in plan
        .items
        .iter()
        .filter(|i| i.candidate.project_name != "p1")
    {
        assert!(Path::new(&item.candidate.unit_path).exists());
    }
    // p1 still builds after cleanup.
    build(&dirs[0]);
}

#[test]
fn cancel_midway_keeps_completed_items_and_cancels_the_rest() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let dirs = setup(&root, &["c1", "c2", "c3"]);
    let snap = scan_root(&root, vec![]);
    let mut all = Vec::new();
    for d in &dirs {
        all.extend(ids_for(&snap, d));
    }
    let now = now_ms();
    let roots = vec![root.clone()];
    let plan = make_plan(&snap, &all, &[], &roots, now, 600_000, true).unwrap();
    assert!(plan.items.len() >= 3);
    let policy = ProtectionPolicy::new(&[], &[]);
    let cancel_flag = Arc::new(AtomicBool::new(false));
    let flag_for_progress = cancel_flag.clone();
    let cancel_closure = {
        let flag = cancel_flag.clone();
        move || flag.load(Ordering::Relaxed)
    };
    let mut progress = move |p: ExecProgress| {
        if p.done_items >= 1 {
            flag_for_progress.store(true, Ordering::Relaxed);
        }
    };
    let mut opts = exec_options(&policy, &roots, &cancel_closure, now + 100, &mut progress);
    let report = execute_plan(&plan, &mut opts).unwrap();
    assert_eq!(report.status, PlanState::Cancelled);
    let completed: Vec<_> = report
        .outcomes
        .iter()
        .filter(|o| o.status == OutcomeStatus::Completed)
        .collect();
    let cancelled: Vec<_> = report
        .outcomes
        .iter()
        .filter(|o| o.status == OutcomeStatus::Cancelled)
        .collect();
    assert!(
        !completed.is_empty(),
        "first item should complete before cancel"
    );
    assert!(!cancelled.is_empty(), "remaining items should be cancelled");
    assert_eq!(completed.len() + cancelled.len(), report.outcomes.len());
    assert_eq!(
        report.totals.freed_bytes,
        completed.iter().map(|o| o.freed_bytes).sum::<u64>()
    );
    for o in &cancelled {
        assert!(
            Path::new(&o.unit_path).exists(),
            "cancelled items stay untouched"
        );
    }
    for o in &completed {
        assert!(!Path::new(&o.unit_path).exists());
    }
}

#[test]
fn plan_from_non_current_scan_is_not_silently_expanded() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let dirs = setup(&root, &["alpha"]);
    let snap = scan_root(&root, vec![]);
    let ids = ids_for(&snap, &dirs[0]);
    let now = now_ms();
    let roots = vec![root.clone()];
    // Select one id only; other candidates exist in scan but must not enter plan.
    let plan = make_plan(&snap, &ids[..1], &[], &roots, now, 600_000, true).unwrap();
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.items[0].candidate.id, ids[0]);
    assert!(snap.candidates.len() > 1);
}
