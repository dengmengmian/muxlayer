use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use muxlayer_cleanup::execute::{execute_plan, ExecuteOptions};
use muxlayer_cleanup::plan::{create_plan, CreatePlanInput};
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::scan::{scan, ScanOptions};
use muxlayer_cleanup::types::{PlanState, ScanSnapshot};
use muxlayer_cleanup::worktree_remove::MANAGED_QUERY_SENTINEL;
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

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("/usr/bin/git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed in {}: {}",
        args,
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
}

fn git_status(dir: &Path, args: &[&str]) -> bool {
    Command::new("/usr/bin/git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap()
        .status
        .success()
}

fn init_repo(root: &Path) -> PathBuf {
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "r2@example.invalid"]);
    git(&repo, &["config", "user.name", "R2 Test"]);
    fs::write(
        repo.join(".gitignore"),
        ".env\ntarget/\nsecret.txt\nnode_modules/\n",
    )
    .unwrap();
    fs::write(repo.join("readme.txt"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    repo
}

fn add_merged_worktree(repo: &Path, root: &Path, name: &str) -> PathBuf {
    let wt = root.join(name);
    git(
        repo,
        &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", name],
    );
    fs::write(wt.join("feature.txt"), format!("{name}\n")).unwrap();
    git(&wt, &["add", "feature.txt"]);
    let msg = format!("{name} work");
    git(&wt, &["commit", "-q", "-m", &msg]);
    let merge_msg = format!("merge {name}");
    git(repo, &["merge", "--no-ff", "-q", name, "-m", &merge_msg]);
    wt
}

fn scan_root(root: &Path, active: &Path) -> ScanSnapshot {
    let active_tasks = vec![(active.to_path_buf(), MANAGED_QUERY_SENTINEL.to_string())];
    let options = ScanOptions {
        scan_id: "wt-scan".into(),
        generation: 1,
        roots: vec![root.to_path_buf()],
        authorized_roots: None,
        user_rules: Vec::new(),
        extra_protected: Vec::new(),
        keep_days: 0,
        now_ms: now_ms(),
        scan_concurrency: 2,
        active_tasks,
        global_cache_env: None,
        discover_authorized_roots: false,
        home_dir: None,
    };
    let snap = scan(&options, &|| false, &mut |_| {});
    assert_eq!(snap.state, muxlayer_cleanup::types::ScanState::Completed);
    snap
}

fn cargo_build(dir: &Path) {
    let out = Command::new("cargo")
        .arg("build")
        .current_dir(dir)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_BUILD_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "cargo build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write_rust_project(dir: &Path) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"wt-clean\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(dir.join("src/main.rs"), "fn main() { println!(\"ok\"); }\n").unwrap();
}

fn commit_and_merge(repo: &Path, wt: &Path, branch: &str, message: &str) -> String {
    git(wt, &["add", "."]);
    git(wt, &["commit", "-q", "-m", message]);
    let head = git(wt, &["rev-parse", "HEAD"]);
    git(
        repo,
        &[
            "merge",
            "--no-ff",
            "-q",
            branch,
            "-m",
            &format!("merge {branch}"),
        ],
    );
    head
}

fn make_plan(
    snap: &ScanSnapshot,
    selected: &[String],
    root: &Path,
) -> muxlayer_cleanup::types::Plan {
    let policy = ProtectionPolicy::default();
    create_plan(&CreatePlanInput {
        plan_id: "wt-plan",
        scan_id: &snap.scan_id,
        generation: snap.generation,
        confirm_token: "tok",
        selected_ids: selected,
        candidates: &snap.candidates,
        asset_candidates: &snap.asset_candidates,
        worktrees: &snap.worktrees,
        policy: &policy,
        authorized_roots: &[root.to_path_buf()],
        now_ms: now_ms(),
        ttl_ms: 60_000,
        cargo_verified: true,
        live_cargo_version: &muxlayer_cleanup::rustmod::cargo_version().unwrap_or_default(),
        allowed_global_trees: &[],
        live_global_env: None,
    })
    .unwrap()
}

fn execute(
    snap: &ScanSnapshot,
    plan: &muxlayer_cleanup::types::Plan,
    root: &Path,
    active: &Path,
) -> muxlayer_cleanup::types::ExecReport {
    let policy = ProtectionPolicy::default();
    let cancel = || false;
    let active_tasks = vec![(active.to_path_buf(), MANAGED_QUERY_SENTINEL.to_string())];
    let live = muxlayer_cleanup::rustmod::cargo_version().unwrap_or_default();
    let mut progress = |_| {};
    let mut opts = ExecuteOptions {
        policy: &policy,
        authorized_roots: &[root.to_path_buf()],
        cancel: &cancel,
        now_ms: now_ms(),
        cargo_verified: true,
        live_cargo_version: &live,
        allowed_global_trees: &[],
        live_global_env: None,
        active_tasks: &active_tasks,
        events: None,
        progress: &mut progress,
    };
    let _ = snap;
    execute_plan(plan, &mut opts).unwrap()
}

#[test]
fn merged_worktree_removal_preserves_branch_and_other_worktrees() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let repo = init_repo(&root);
    let wt = add_merged_worktree(&repo, &root, "feature");
    let other = add_merged_worktree(&repo, &root, "other");
    let head = git(&wt, &["rev-parse", "HEAD"]);
    let other_head = git(&other, &["rev-parse", "HEAD"]);
    let main_head = git(&repo, &["rev-parse", "HEAD"]);

    let snap = scan_root(&root, &repo);
    let info = snap
        .worktrees
        .iter()
        .find(|w| w.path == wt.to_string_lossy())
        .expect("feature worktree discovered");
    assert_eq!(info.branch.as_deref(), Some("feature"));
    assert_eq!(
        info.integration,
        muxlayer_cleanup::types::IntegrationLevel::Integrated
    );

    let plan = make_plan(&snap, &[format!("wt:{}", info.id)], &root);
    assert_eq!(plan.worktree_items.len(), 1);
    assert_eq!(plan.worktree_items[0].action, "remove");
    assert!(plan.worktree_items[0].branch_preserved);

    let report = execute(&snap, &plan, &root, &repo);
    assert_eq!(report.status, PlanState::Completed, "{report:?}");
    assert_eq!(
        report.outcomes[0].reason_code.as_deref(),
        Some("WORKTREE_REMOVED")
    );
    assert!(!wt.exists(), "worktree directory removed");
    assert!(!snap.worktrees.is_empty());

    // Git registration gone, branch preserved at exact commit, other refs intact.
    let list = git(&repo, &["worktree", "list", "--porcelain"]);
    assert!(!list.contains(&format!("worktree {}", wt.display())));
    assert!(list.contains(&format!("worktree {}", other.display())));
    assert_eq!(git(&repo, &["rev-parse", "feature"]), head);
    assert_eq!(git(&repo, &["rev-parse", "other"]), other_head);
    assert_eq!(git(&repo, &["rev-parse", "main"]), main_head);
    assert!(other.join("feature.txt").exists());
    assert!(repo.join("readme.txt").exists());
    let st = git(&repo, &["status", "--porcelain"]);
    assert!(st.is_empty(), "main worktree stays clean: {st}");
}

#[test]
fn ignored_env_and_unknown_ignored_block_worktree_removal() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let repo = init_repo(&root);
    let wt = add_merged_worktree(&repo, &root, "feature");
    fs::write(wt.join(".env"), "SECRET=do-not-delete\n").unwrap();
    fs::write(wt.join("secret.txt"), "keep\n").unwrap();

    let snap = scan_root(&root, &repo);
    let info = snap
        .worktrees
        .iter()
        .find(|w| w.path == wt.to_string_lossy())
        .unwrap();
    assert!(info.ignored_total >= 2);
    assert!(info
        .ignored_protected
        .iter()
        .any(|e| e.path == ".env" && e.class == "protected"));
    let err = make_plan_result(&snap, &[format!("wt:{}", info.id)], &root).unwrap_err();
    assert_eq!(err.code, "IGNORED_PROTECTED", "{err:?}");
    assert!(wt.join(".env").exists());
    assert!(wt.join("secret.txt").exists());

    // Unknown ignored content (not a verified regenerable artifact) blocks with
    // its own reason code and is never reclassified as regenerable.
    fs::remove_file(wt.join(".env")).unwrap();
    let snap = scan_root(&root, &repo);
    let info = snap
        .worktrees
        .iter()
        .find(|w| w.path == wt.to_string_lossy())
        .unwrap();
    assert_eq!(info.ignored_regen_count, 0);
    assert!(info.ignored_unknown_count >= 1);
    assert!(info
        .ignored_protected
        .iter()
        .any(|e| e.path == "secret.txt" && e.class == "unknown"));
    let err = make_plan_result(&snap, &[format!("wt:{}", info.id)], &root).unwrap_err();
    assert_eq!(err.code, "IGNORED_UNKNOWN", "{err:?}");
    assert!(wt.join("secret.txt").exists());
}

fn make_plan_result(
    snap: &ScanSnapshot,
    selected: &[String],
    root: &Path,
) -> Result<muxlayer_cleanup::types::Plan, muxlayer_cleanup::types::PlanError> {
    let policy = ProtectionPolicy::default();
    create_plan(&CreatePlanInput {
        plan_id: "wt-plan",
        scan_id: &snap.scan_id,
        generation: snap.generation,
        confirm_token: "tok",
        selected_ids: selected,
        candidates: &snap.candidates,
        asset_candidates: &snap.asset_candidates,
        worktrees: &snap.worktrees,
        policy: &policy,
        authorized_roots: &[root.to_path_buf()],
        now_ms: now_ms(),
        ttl_ms: 60_000,
        cargo_verified: true,
        live_cargo_version: &muxlayer_cleanup::rustmod::cargo_version().unwrap_or_default(),
        allowed_global_trees: &[],
        live_global_env: None,
    })
}

#[test]
fn dirty_unmerged_detached_locked_and_main_are_blocked() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let repo = init_repo(&root);

    // Main is never removable.
    let main_wt = repo.clone();
    // Unmerged branch.
    let unmerged = root.join("unmerged");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            unmerged.to_str().unwrap(),
            "-b",
            "unmerged",
        ],
    );
    fs::write(unmerged.join("wip.txt"), "wip").unwrap();
    git(&unmerged, &["add", "wip.txt"]);
    git(&unmerged, &["commit", "-q", "-m", "wip"]);
    // Dirty merged worktree.
    let dirty = add_merged_worktree(&repo, &root, "dirty");
    fs::write(dirty.join("readme.txt"), "modified\n").unwrap();
    // Detached worktree.
    let detached = root.join("detached");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            detached.to_str().unwrap(),
        ],
    );
    // Locked worktree.
    let locked = add_merged_worktree(&repo, &root, "locked");
    git(&repo, &["worktree", "lock", locked.to_str().unwrap()]);

    let snap = scan_root(&root, &repo);
    for (path, expected_code) in [
        (main_wt.as_path(), "PROTECTED"),
        (unmerged.as_path(), "UNMERGED"),
        (dirty.as_path(), "DIRTY"),
        (detached.as_path(), "PROTECTED"),
        (locked.as_path(), "PROTECTED"),
    ] {
        let Some(info) = snap
            .worktrees
            .iter()
            .find(|w| w.path == path.to_string_lossy())
        else {
            panic!("worktree not found: {}", path.display());
        };
        let err = make_plan_result(&snap, &[format!("wt:{}", info.id)], &root).unwrap_err();
        assert_eq!(err.code, expected_code, "{} -> {err:?}", path.display());
    }
    assert!(dirty.join("readme.txt").exists());
    assert!(unmerged.join("wip.txt").exists());
    assert!(locked.exists());
}

#[test]
fn change_after_plan_skips_removal_and_is_not_forced() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let repo = init_repo(&root);
    let wt = add_merged_worktree(&repo, &root, "feature");
    let snap = scan_root(&root, &repo);
    let info = snap
        .worktrees
        .iter()
        .find(|w| w.path == wt.to_string_lossy())
        .unwrap();
    let plan = make_plan(&snap, &[format!("wt:{}", info.id)], &root);

    // New untracked file appears after the plan was made.
    fs::write(wt.join("late-note.txt"), "important").unwrap();
    let report = execute(&snap, &plan, &root, &repo);
    assert_ne!(report.status, PlanState::Completed, "{report:?}");
    assert!(wt.exists(), "must not force-remove changed worktree");
    assert!(wt.join("late-note.txt").exists());
    assert!(git_status(&repo, &["rev-parse", "feature"]));
    assert_eq!(report.outcomes[0].reason_code.as_deref(), Some("UNTRACKED"));
}

#[test]
fn stale_registration_prune_requires_repo_selection_and_preserves_branches() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let repo = init_repo(&root);

    // Create two merged stale worktrees and one healthy worktree.
    let stale1 = add_merged_worktree(&repo, &root, "stale-one");
    let stale2 = add_merged_worktree(&repo, &root, "stale-two");
    let healthy = add_merged_worktree(&repo, &root, "healthy");
    let healthy_head = git(&healthy, &["rev-parse", "HEAD"]);
    let b1 = git(&repo, &["rev-parse", "stale-one"]);
    let b2 = git(&repo, &["rev-parse", "stale-two"]);
    fs::remove_dir_all(&stale1).unwrap();
    fs::remove_dir_all(&stale2).unwrap();

    let snap = scan_root(&root, &repo);
    let s1 = snap
        .worktrees
        .iter()
        .find(|w| w.path == stale1.to_string_lossy())
        .unwrap();
    let s2 = snap
        .worktrees
        .iter()
        .find(|w| w.path == stale2.to_string_lossy())
        .unwrap();
    assert!(s1.prunable && s2.prunable);

    // Selecting only one prunable record is rejected (repo-level prune).
    let err = make_plan_result(&snap, &[format!("wtp:{}", s1.id)], &root).unwrap_err();
    assert_eq!(err.code, "PRUNE_REQUIRES_REPO_SELECTION", "{err:?}");

    let plan = make_plan(
        &snap,
        &[format!("wtp:{}", s1.id), format!("wtp:{}", s2.id)],
        &root,
    );
    assert_eq!(plan.worktree_items.len(), 2);
    assert!(plan.worktree_items.iter().all(|w| w.action == "prune"));
    let report = execute(&snap, &plan, &root, &repo);
    assert_eq!(report.status, PlanState::Completed, "{report:?}");
    let list = git(&repo, &["worktree", "list", "--porcelain"]);
    assert!(!list.contains("stale-one"));
    assert!(!list.contains("stale-two"));
    assert!(list.contains("healthy"));
    assert_eq!(git(&repo, &["rev-parse", "stale-one"]), b1);
    assert_eq!(git(&repo, &["rev-parse", "stale-two"]), b2);
    assert_eq!(git(&repo, &["rev-parse", "healthy"]), healthy_head);
    assert!(healthy.exists());
}

#[test]
fn worktree_removal_cannot_mix_with_file_cleanup() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let repo = init_repo(&root);
    let wt = add_merged_worktree(&repo, &root, "feature");
    let snap = scan_root(&root, &repo);
    let info = snap
        .worktrees
        .iter()
        .find(|w| w.path == wt.to_string_lossy())
        .unwrap();
    // Add an unrelated file candidate id to the mix.
    let any_asset = snap.asset_candidates.keys().next().cloned();
    let mut selected = vec![format!("wt:{}", info.id)];
    if let Some(id) = any_asset {
        selected.push(id);
    } else {
        // Manufacture via a Node project in root.
        let node = root.join("nodeapp");
        fs::create_dir_all(node.join("node_modules/pkg")).unwrap();
        fs::write(node.join("package.json"), "{}").unwrap();
        fs::write(node.join("node_modules/pkg/index.js"), "x").unwrap();
        let snap2 = scan_root(&root, &repo);
        let info2 = snap2
            .worktrees
            .iter()
            .find(|w| w.path == wt.to_string_lossy())
            .unwrap();
        let asset_id = snap2
            .asset_candidates
            .values()
            .find(|a| a.kind == "node_modules")
            .unwrap()
            .id
            .clone();
        let err =
            make_plan_result(&snap2, &[format!("wt:{}", info2.id), asset_id], &root).unwrap_err();
        assert_eq!(err.code, "MIXED_HIGH_RISK_PLAN");
        assert!(wt.exists());
        return;
    }
    let err = make_plan_result(&snap, &selected, &root).unwrap_err();
    assert_eq!(err.code, "MIXED_HIGH_RISK_PLAN");
}

#[test]
fn regenerable_rust_target_is_removable_and_branch_is_preserved() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let repo = init_repo(&root);
    let wt = root.join("rust-wt");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            wt.to_str().unwrap(),
            "-b",
            "rustwt",
        ],
    );
    write_rust_project(&wt);
    // Build first so Cargo.lock exists and is committed with the branch; a
    // tracked clean worktree is required for removal.
    cargo_build(&wt);
    let head = commit_and_merge(&repo, &wt, "rustwt", "rust project");
    cargo_build(&wt);

    let snap = scan_root(&root, &repo);
    let info = snap
        .worktrees
        .iter()
        .find(|w| w.path == wt.to_string_lossy())
        .expect("worktree discovered");
    assert_eq!(
        info.integration,
        muxlayer_cleanup::types::IntegrationLevel::Integrated
    );
    assert_eq!(info.ignored_total, 1, "{:?}", info.ignored_protected);
    assert_eq!(info.ignored_regen_count, 1, "{:?}", info.ignored_protected);
    assert_eq!(info.ignored_unknown_count, 0);
    assert!(info.ignored_protected.is_empty());

    // Explicit pre-clean of the verified Cargo target artifact.
    let project = snap
        .projects
        .iter()
        .find(|p| p.path == wt.to_string_lossy())
        .unwrap();
    let asset = snap
        .asset_candidates
        .values()
        .find(|a| {
            a.kind == "rust_profile_artifacts"
                && a.cleanable
                && a.project_id.as_deref() == Some(project.id.as_str())
        })
        .expect("rust profile asset");
    // "Clean regenerable artifacts" covers the profile bundle and every
    // cleanable incremental unit of this worktree's project, as one plan.
    let mut clean_ids = vec![asset.id.clone()];
    for c in snap.candidates.values() {
        if c.project_id == project.id {
            clean_ids.push(c.id.clone());
        }
    }
    let clean_plan = make_plan(&snap, &clean_ids, &root);
    assert_eq!(clean_plan.worktree_items.len(), 0);
    let clean_report = execute(&snap, &clean_plan, &root, &repo);
    assert_eq!(
        clean_report.status,
        PlanState::Completed,
        "{clean_report:?}"
    );

    // Re-scan: ignored content gone, removal now allowed and branch preserved.
    let snap2 = scan_root(&root, &repo);
    let info2 = snap2
        .worktrees
        .iter()
        .find(|w| w.path == wt.to_string_lossy())
        .unwrap();
    // After cleaning the profile bundle only recognized Cargo root outputs
    // (final binary / metadata) remain; they are still verified regenerable
    // build outputs and do not become unknown.
    assert_eq!(
        info2.ignored_regen_count, 1,
        "{:?}",
        info2.ignored_protected
    );
    assert_eq!(
        info2.ignored_unknown_count, 0,
        "{:?}",
        info2.ignored_protected
    );
    let plan = make_plan(&snap2, &[format!("wt:{}", info2.id)], &root);
    assert_eq!(plan.worktree_items.len(), 1);
    let report = execute(&snap2, &plan, &root, &repo);
    assert_eq!(report.status, PlanState::Completed, "{report:?}");
    assert_eq!(
        report.outcomes[0].reason_code.as_deref(),
        Some("WORKTREE_REMOVED")
    );
    assert!(!wt.exists());
    assert_eq!(
        git(&repo, &["rev-parse", "rustwt"]),
        head,
        "branch preserved"
    );
}

#[test]
fn proven_regenerable_ignored_artifacts_allow_clean_then_remove_flow() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let repo = init_repo(&root);
    let wt = root.join("node-wt");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            wt.to_str().unwrap(),
            "-b",
            "nodewt",
        ],
    );
    fs::write(
        wt.join("package.json"),
        "{\"name\":\"n\",\"version\":\"1.0.0\"}\n",
    )
    .unwrap();
    fs::write(wt.join("package-lock.json"), "{}\n").unwrap();
    let head = commit_and_merge(&repo, &wt, "nodewt", "node project");
    fs::create_dir_all(wt.join("node_modules/pkg")).unwrap();
    fs::write(wt.join("node_modules/pkg/index.js"), "module.exports=1\n").unwrap();

    let snap = scan_root(&root, &repo);
    let info = snap
        .worktrees
        .iter()
        .find(|w| w.path == wt.to_string_lossy())
        .unwrap();
    assert_eq!(info.ignored_total, 1);
    // node_modules requires reinstall/network, so it is never treated as a
    // strictly regenerable artifact of the worktree itself; it blocks removal
    // until explicitly cleaned through its own cleanup plan.
    assert_eq!(info.ignored_regen_count, 0, "{:?}", info.ignored_protected);
    assert_eq!(info.ignored_unknown_count, 1);
    assert!(info
        .ignored_protected
        .iter()
        .all(|e| e.class != "protected"));

    // Step 1: clean the verified regenerable build artifact via its own plan.
    let project = snap
        .projects
        .iter()
        .find(|p| p.path == wt.to_string_lossy())
        .unwrap();
    let asset = snap
        .asset_candidates
        .values()
        .find(|a| {
            a.kind == "node_modules"
                && a.cleanable
                && a.project_id.as_deref() == Some(project.id.as_str())
        })
        .expect("node_modules asset");
    let clean_plan = make_plan(&snap, std::slice::from_ref(&asset.id), &root);
    let clean_report = execute(&snap, &clean_plan, &root, &repo);
    assert_eq!(
        clean_report.status,
        PlanState::Completed,
        "{clean_report:?}"
    );
    assert!(!wt.join("node_modules").exists());
    assert!(wt.join("package.json").exists());
    assert!(wt.join("package-lock.json").exists());

    // Step 2: re-read Git state; ignored content is gone, removal is allowed.
    let snap2 = scan_root(&root, &repo);
    let info2 = snap2
        .worktrees
        .iter()
        .find(|w| w.path == wt.to_string_lossy())
        .unwrap();
    assert_eq!(info2.ignored_total, 0);
    assert!(info2
        .protected_reasons
        .iter()
        .all(|r| !r.contains("ignored")));
    let remove_plan = make_plan(&snap2, &[format!("wt:{}", info2.id)], &root);
    assert_eq!(remove_plan.worktree_items.len(), 1);
    let remove_report = execute(&snap2, &remove_plan, &root, &repo);
    assert_eq!(
        remove_report.status,
        PlanState::Completed,
        "{remove_report:?}"
    );
    assert!(!wt.exists());
    assert_eq!(git(&repo, &["rev-parse", "nodewt"]), head);
}

#[test]
fn protected_env_survives_artifact_cleanup_and_still_blocks_removal() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let repo = init_repo(&root);
    let wt = root.join("env-wt");
    git(
        &repo,
        &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", "envwt"],
    );
    write_rust_project(&wt);
    cargo_build(&wt);
    commit_and_merge(&repo, &wt, "envwt", "rust with env");
    cargo_build(&wt);
    fs::write(wt.join(".env"), "SECRET=keep-me\n").unwrap();

    let snap = scan_root(&root, &repo);
    let info = snap
        .worktrees
        .iter()
        .find(|w| w.path == wt.to_string_lossy())
        .unwrap();
    assert_eq!(info.ignored_total, 2);
    assert_eq!(info.ignored_regen_count, 1);
    assert_eq!(info.ignored_unknown_count, 0);
    assert!(info
        .ignored_protected
        .iter()
        .any(|e| e.path == ".env" && e.class == "protected"));
    let err = make_plan_result(&snap, &[format!("wt:{}", info.id)], &root).unwrap_err();
    assert_eq!(err.code, "IGNORED_PROTECTED", "{err:?}");

    // Independent cleanup of the verified profile bundle is still allowed.
    let project = snap
        .projects
        .iter()
        .find(|p| p.path == wt.to_string_lossy())
        .unwrap();
    let asset = snap
        .asset_candidates
        .values()
        .find(|a| {
            a.kind == "rust_profile_artifacts"
                && a.cleanable
                && a.project_id.as_deref() == Some(project.id.as_str())
        })
        .expect("profile bundle asset");
    let clean_plan = make_plan(&snap, std::slice::from_ref(&asset.id), &root);
    let clean_report = execute(&snap, &clean_plan, &root, &repo);
    assert_eq!(
        clean_report.status,
        PlanState::Completed,
        "{clean_report:?}"
    );
    assert_eq!(
        fs::read_to_string(wt.join(".env")).unwrap(),
        "SECRET=keep-me\n"
    );
    assert!(!wt.join("target/debug/deps").exists());

    // Even after cleaning, the protected .env still blocks removal.
    let snap2 = scan_root(&root, &repo);
    let info2 = snap2
        .worktrees
        .iter()
        .find(|w| w.path == wt.to_string_lossy())
        .unwrap();
    let err2 = make_plan_result(&snap2, &[format!("wt:{}", info2.id)], &root).unwrap_err();
    assert_eq!(err2.code, "IGNORED_PROTECTED", "{err2:?}");
    assert!(wt.exists());
    assert_eq!(
        fs::read_to_string(wt.join(".env")).unwrap(),
        "SECRET=keep-me\n"
    );
}

#[cfg(unix)]
#[test]
fn git_permission_failure_is_not_misclassified_as_protected_skip() {
    use std::os::unix::fs::PermissionsExt;

    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let repo = init_repo(&root);
    // A directory name containing "locked" must not make a real Git
    // permission failure look like a locked-worktree protection skip.
    let parent = root.join("locked-parent");
    fs::create_dir_all(&parent).unwrap();
    let wt = add_merged_worktree(&repo, &parent, "fail-feature");
    let head = git(&wt, &["rev-parse", "HEAD"]);

    let snap = scan_root(&root, &repo);
    let info = snap
        .worktrees
        .iter()
        .find(|w| w.path == wt.to_string_lossy())
        .expect("worktree discovered");
    let plan = make_plan(&snap, &[format!("wt:{}", info.id)], &root);
    assert_eq!(plan.worktree_items.len(), 1);

    fs::set_permissions(&parent, fs::Permissions::from_mode(0o500)).unwrap();
    let report = execute(&snap, &plan, &root, &repo);
    // Restore write permission before any assertions/cleanup so a failure is
    // deterministic and TempDir can be removed.
    let _ = fs::set_permissions(&parent, fs::Permissions::from_mode(0o755));
    let outcome = &report.outcomes[0];
    let detail = format!("{report:?}");
    assert_eq!(
        outcome.status,
        muxlayer_cleanup::types::OutcomeStatus::Failed,
        "{detail}"
    );
    assert_eq!(
        outcome.reason_code.as_deref(),
        Some("GIT_REMOVE_FAILED"),
        "{detail}"
    );
    assert_eq!(outcome.freed_bytes, 0, "{detail}");
    assert_ne!(report.status, PlanState::Completed, "{detail}");
    assert!(
        !outcome.reason.as_deref().unwrap_or("").contains("已跳过"),
        "{detail}"
    );
    assert!(wt.exists(), "restricted parent keeps the directory entry");
    assert_eq!(git(&repo, &["rev-parse", "fail-feature"]), head);
    assert!(git_status(
        &repo,
        &["rev-parse", "--verify", "refs/heads/fail-feature"]
    ));
    let _ = fs::remove_dir_all(&wt);
}
