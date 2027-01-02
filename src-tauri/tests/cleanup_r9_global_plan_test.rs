//! R9 Batch A (A4) unified global candidate registry -> authoritative cleanup
//! plan -> quarantine -> restore -> history over an isolated fixture.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use agentgate_lib::cleanup::fileplans;
use agentgate_lib::cleanup::global_candidates;
use agentgate_lib::cleanup::manager::CleanupManager;
use agentgate_lib::cleanup::store;
use agentgate_lib::cleanup::unified;
use muxlayer_cleanup::scope::ScanScope;

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct Env {
    _tmp: tempfile::TempDir,
    home: PathBuf,
    data: PathBuf,
    root: PathBuf,
}

fn setup_fixture() -> Env {
    let tmp = tempfile::tempdir().unwrap();
    let base = fs::canonicalize(tmp.path()).unwrap();
    let home = base.join("home");
    let data = base.join("appdata");
    fs::create_dir_all(&data).unwrap();
    let root = home.join("work");
    fs::create_dir_all(&root).unwrap();
    let big = vec![7u8; 2 * 1024 * 1024];
    fs::write(root.join("big.bin"), &big).unwrap();
    fs::write(root.join("dup-a.bin"), &big).unwrap();
    fs::write(root.join("dup-b.bin"), &big).unwrap();
    fs::create_dir_all(home.join("Library/Caches/Homebrew")).unwrap();
    fs::write(
        home.join("Library/Caches/Homebrew/brew.tar.gz"),
        vec![5u8; 4096],
    )
    .unwrap();
    Env {
        _tmp: tmp,
        home,
        data,
        root,
    }
}

fn start_unified(
    manager: &std::sync::Arc<CleanupManager>,
    env: &Env,
    force_full: bool,
) -> unified::UnifiedStatus {
    let scope = ScanScope {
        kind: muxlayer_cleanup::scope::ScanScopeKind::Directories,
        volumes: Vec::new(),
        directories: vec![env.home.to_string_lossy().into_owned()],
        exclusions: Vec::new(),
    };
    let scope_json = serde_json::to_string(&scope).unwrap();
    unified::start_unified_scan(manager.clone(), Some(scope_json), force_full).unwrap()
}

fn wait_done(manager: &CleanupManager, timeout: Duration) -> unified::UnifiedStatus {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(status) = unified::unified_status(manager.shared_state()) {
            if status.state != "running" {
                return status;
            }
            if Instant::now() > deadline {
                return status;
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

fn wait_plan_result(
    shared: &agentgate_lib::cleanup::shared::CleanupShared,
    plan_id: &str,
    timeout: Duration,
) -> fileplans::FilePlanResult {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(res) = fileplans::file_plan_result(shared, plan_id).unwrap() {
            return res;
        }
        assert!(Instant::now() < deadline, "plan did not finish in time");
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn global_selection_creates_executes_quarantines_restores_and_records_history() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = setup_fixture();
    std::env::set_var("HOME", &env.home);
    let pool = agentgate_lib::storage::db::init_database(&env.data).unwrap();
    let manager = CleanupManager::new_headless(pool, env.data.clone()).unwrap();
    let mut settings = manager.shared_state().load_settings().unwrap();
    settings.large_file_threshold_mb = 1;
    settings.duplicate_min_size_mb = 1;
    settings.scan_scope_json = serde_json::to_string(&ScanScope {
        kind: muxlayer_cleanup::scope::ScanScopeKind::Directories,
        volumes: Vec::new(),
        directories: vec![env.home.to_string_lossy().into_owned()],
        exclusions: Vec::new(),
    })
    .unwrap();
    manager
        .shared_state()
        .with_conn(|conn| store::save_settings(conn, &settings))
        .unwrap();

    let _ = start_unified(&manager, &env, true);
    let status = wait_done(&manager, Duration::from_secs(90));
    assert_eq!(
        status.state, "completed",
        "error={:?} {}",
        status.error_code,
        status.error_message.clone().unwrap_or_default()
    );

    // Registry sees real results from smart, large and dupes; no selection yet.
    let shared = manager.shared_state();
    let view = global_candidates::global_candidates_view(shared, &manager, None).unwrap();
    assert!(view.source_counts.get("smart").copied().unwrap_or(0) > 0);
    assert!(view.source_counts.get("large").copied().unwrap_or(0) > 0);
    assert!(view.source_counts.get("dupes").copied().unwrap_or(0) > 0);
    assert_eq!(view.accounting.selected_bytes, 0);
    assert_eq!(view.accounting.estimated_reclaimable_bytes, 0);

    // Choose one eligible large file, one eligible duplicate copy and one
    // eligible smart cache item.
    let pick = |module: &str| {
        view.candidates
            .iter()
            .find(|c| {
                c.eligible
                    && c.protection == muxlayer_cleanup::candidates::ProtectionState::Allowed
                    && c.keep_path
                        .as_deref()
                        .map(|k| k != c.path.as_str())
                        .unwrap_or(true)
                    && c.source_modules
                        .iter()
                        .any(|m| format!("{m:?}").eq_ignore_ascii_case(module))
            })
            .unwrap_or_else(|| panic!("no eligible candidate for module {module}"))
            .candidate_id
            .clone()
    };
    let large_id = pick("Large");
    let dupes_id = pick("Dupes");
    let smart_id = pick("Smart");
    let selected = vec![large_id.clone(), dupes_id.clone(), smart_id.clone()];

    let selected_view =
        global_candidates::global_candidates_view(shared, &manager, Some(selected.clone())).unwrap();
    assert!(selected_view.accounting.selected_bytes > 0);
    assert!(selected_view.accounting.estimated_reclaimable_bytes > 0);
    assert!(
        selected_view.accounting.estimated_reclaimable_bytes
            <= selected_view.accounting.selected_bytes,
        "reclaimable must never exceed selected allocation"
    );

    // Selecting a keep copy / ineligible duplicate cannot create a plan.
    if let Some(keep_or_ineligible) = view.candidates.iter().find(|c| {
        !c.eligible
            && c.source_modules
                .iter()
                .any(|m| matches!(m, muxlayer_cleanup::candidates::CandidateModule::Dupes))
    }) {
        let err = global_candidates::create_global_plan(
            &manager,
            vec![keep_or_ineligible.candidate_id.clone()],
        )
        .unwrap_err();
        assert_eq!(err.code, "PROTECTED");
    }

    let plan = global_candidates::create_global_plan(&manager, selected.clone()).unwrap();
    assert_eq!(plan.source, "global");
    // Parent/child overlap / merge may reduce the item count, but at least the
    // selected paths must be represented and no protected item may appear.
    assert!(!plan.items.is_empty());
    assert!(plan.items.iter().all(|i| i.mode == "quarantine"));
    assert!(plan
        .items
        .iter()
        .all(|i| !i.path.contains("excluded-project")));

    // Execute through the single authoritative quarantine pipeline.
    assert!(fileplans::begin_file_plan_execute(&manager, &plan.id, &plan.token).unwrap());
    let result = wait_plan_result(shared, &plan.id, Duration::from_secs(30));
    assert_eq!(result.totals.failed, 0, "{result:?}");
    assert_eq!(result.totals.completed as usize, plan.items.len(), "{result:?}");
    assert!(result.totals.quarantined_bytes > 0);
    assert!(result.totals.freed_bytes == 0, "quarantine must not claim freed bytes");
    for item in &plan.items {
        assert!(!Path::new(&item.path).exists(), "source should be moved: {}", item.path);
    }

    // Quarantine contains entries and restore recovers the original file.
    let q = fileplans::list_quarantine(shared, 0, 50).unwrap();
    assert!(q.total_count >= plan.items.len() as u32);
    let first_entry = q.entries.first().unwrap().clone();
    let restored = fileplans::restore_entry(&manager, &first_entry.entry_id).unwrap();
    assert_eq!(restored.state, "restored");
    assert!(Path::new(&restored.original_path).exists());

    // History records the unified plan from its quarantine-mode lifecycle.
    let history = manager.history_list(Some(20)).unwrap();
    assert!(
        history.iter().any(|h| h.id == plan.id),
        "history should include global plan: {history:?}"
    );
    let _ = &env.root;
}

#[test]
fn cross_module_merge_keep_protection_change_and_partial_failure_are_enforced() {
    use agentgate_lib::cleanup::global_candidates::create_global_plan;
    use muxlayer_cleanup::candidates::CandidateModule;

    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let env = setup_fixture();
    // Duplicate group inside a smart cache directory (the keep copy lives
    // inside the directory candidate), plus two unique large files.
    let cache_dir = env.home.join("Library/Caches/Homebrew");
    let dup_a = cache_dir.join("dup-a.bin");
    let dup_b = cache_dir.join("dup-b.bin");
    fs::write(&dup_a, vec![11u8; 2 * 1024 * 1024]).unwrap();
    fs::write(&dup_b, vec![11u8; 2 * 1024 * 1024]).unwrap();
    let work = env.home.join("work");
    let safe = work.join("safe.bin");
    let mutable = work.join("mutable.bin");
    let other = work.join("other.bin");
    fs::write(&safe, vec![21u8; 2 * 1024 * 1024]).unwrap();
    fs::write(&mutable, vec![22u8; 2 * 1024 * 1024]).unwrap();
    fs::write(&other, vec![23u8; 2 * 1024 * 1024]).unwrap();

    std::env::set_var("HOME", &env.home);
    let pool = agentgate_lib::storage::db::init_database(&env.data).unwrap();
    let manager = CleanupManager::new_headless(pool, env.data.clone()).unwrap();
    let mut settings = manager.shared_state().load_settings().unwrap();
    settings.large_file_threshold_mb = 1;
    settings.duplicate_min_size_mb = 1;
    settings.scan_scope_json = serde_json::to_string(&ScanScope {
        kind: muxlayer_cleanup::scope::ScanScopeKind::Directories,
        volumes: Vec::new(),
        directories: vec![env.home.to_string_lossy().into_owned()],
        exclusions: Vec::new(),
    })
    .unwrap();
    manager
        .shared_state()
        .with_conn(|conn| store::save_settings(conn, &settings))
        .unwrap();
    let _ = start_unified(&manager, &env, true);
    let status = wait_done(&manager, Duration::from_secs(90));
    assert_eq!(status.state, "completed", "{:?} {:?}", status.error_code, status.error_message);

    let shared = manager.shared_state();
    let view = global_candidates::global_candidates_view(shared, &manager, None).unwrap();

    // P17/P23: the same physical file discovered by Large and Dupes is merged
    // into one candidate and produces exactly one plan item when selected.
    let merged = view
        .candidates
        .iter()
        .find(|c| {
            c.source_modules.contains(&CandidateModule::Large)
                && c.source_modules.contains(&CandidateModule::Dupes)
                && c.keep_path.as_deref() != Some(c.path.as_str())
        })
        .expect("a non-keep file must be merged across Large and Dupes");
    assert_eq!(merged.source_modules.len(), 2);
    let plan = create_global_plan(&manager, vec![merged.candidate_id.clone()]).unwrap();
    assert_eq!(plan.items.len(), 1, "merged path becomes a single plan item");
    assert_eq!(plan.items[0].path, merged.path);

    // Build both plans while module caches are still fresh; later execution
    // bumps the generation and would make global candidates stale.
    let cand_for = |path: &Path| {
        view.candidates
            .iter()
            .find(|c| Path::new(&c.path) == path)
            .unwrap_or_else(|| panic!("missing candidate for {}", path.display()))
            .candidate_id
            .clone()
    };
    let partial_plan = create_global_plan(
        &manager,
        vec![cand_for(&mutable), cand_for(&other)],
    )
    .unwrap();
    assert_eq!(partial_plan.items.len(), 2);
    let safe_cand = view
        .candidates
        .iter()
        .find(|c| Path::new(&c.path) == safe.as_path())
        .unwrap();
    let safe_plan = create_global_plan(&manager, vec![safe_cand.candidate_id.clone()]).unwrap();

    // P29/P30: one selected file changes after plan creation; execution
    // reports a non-completed outcome for it while the other completes into
    // quarantine, and restore returns that file to its original path.
    fs::write(&mutable, vec![99u8; 2 * 1024 * 1024]).unwrap();
    assert!(fileplans::begin_file_plan_execute(&manager, &partial_plan.id, &partial_plan.token).unwrap());
    let partial_result = wait_plan_result(shared, &partial_plan.id, Duration::from_secs(30));
    let mutable_outcome = partial_result
        .outcomes
        .iter()
        .find(|o| o.path == mutable.to_string_lossy())
        .unwrap();
    assert_ne!(
        mutable_outcome.status, "completed",
        "changed file must not be quarantined: {partial_result:?}"
    );
    assert!(mutable.exists(), "changed file remains in place");
    let other_outcome = partial_result
        .outcomes
        .iter()
        .find(|o| o.path == other.to_string_lossy())
        .unwrap();
    assert_eq!(other_outcome.status, "completed", "{partial_result:?}");
    assert!(!other.exists());
    assert!(partial_result.totals.quarantined_bytes > 0);
    let q = fileplans::list_quarantine(shared, 0, 50).unwrap();
    let restored_entry = q
        .entries
        .iter()
        .find(|e| e.original_path == other.to_string_lossy())
        .expect("quarantined entry for other.bin");
    let restored = fileplans::restore_entry(&manager, &restored_entry.entry_id).unwrap();
    assert_eq!(restored.state, "restored");
    assert!(other.exists());

    // P28: protection added after plan creation blocks execution of that item.
    shared
        .with_conn(|conn| store::add_protection(conn, "path", &safe.to_string_lossy(), Some("test")))
        .unwrap();
    assert!(fileplans::begin_file_plan_execute(&manager, &safe_plan.id, &safe_plan.token).unwrap());
    let result = wait_plan_result(shared, &safe_plan.id, Duration::from_secs(30));
    assert!(
        result.outcomes.iter().any(|o| o.reason_code.as_deref() == Some("PROTECTED") || o.status == "skipped"),
        "post-plan protection must skip the item: {result:?}"
    );
    assert!(safe.exists(), "protected file must remain untouched");
}
