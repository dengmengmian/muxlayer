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
