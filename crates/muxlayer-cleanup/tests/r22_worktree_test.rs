//! R2.2-C worktree identity / statistics reconciliation tests.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use muxlayer_cleanup::scan::{scan, ScanOptions};
use muxlayer_cleanup::types::{ScanSnapshot, ScanState, WorktreeInfo};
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

fn init_repo(root: &Path) -> PathBuf {
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "r2@example.invalid"]);
    git(&repo, &["config", "user.name", "R2 Test"]);
    fs::write(repo.join("readme.txt"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    repo
}

fn copy_dir(src: &Path, dst: &Path) {
    fs::create_dir_all(dst).unwrap();
    for entry in fs::read_dir(src).unwrap().flatten() {
        let ty = entry.file_type().unwrap();
        let target = dst.join(entry.file_name());
        if ty.is_dir() {
            copy_dir(&entry.path(), &target);
        } else if ty.is_file() {
            fs::copy(entry.path(), &target).unwrap();
        }
    }
}

fn scan_root(root: &Path, active: &Path) -> ScanSnapshot {
    let active_tasks = vec![(active.to_path_buf(), MANAGED_QUERY_SENTINEL.to_string())];
    let options = ScanOptions {
        scan_id: "r22-wt".into(),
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
    assert_eq!(snap.state, ScanState::Completed);
    snap
}

fn linked(snap: &ScanSnapshot) -> Vec<&WorktreeInfo> {
    snap.worktrees.iter().filter(|w| !w.is_main).collect()
}

#[test]
fn copied_repo_registrations_with_same_path_get_unique_worktree_ids() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp).join("root");
    fs::create_dir_all(&root).unwrap();
    let repo = init_repo(&root);
    let wt = root.join("wt-shared");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            wt.to_str().unwrap(),
            "-b",
            "wt-shared",
        ],
    );
    // A copied repository (like the env-archive fixture copied into the user
    // tree) still registers the same absolute linked-worktree path.
    copy_dir(&repo, &root.join("repo-copy"));

    let snap = scan_root(&root, &root);
    let linked_wts = linked(&snap);
    let shared: Vec<&WorktreeInfo> = linked_wts
        .iter()
        .copied()
        .filter(|w| w.path.ends_with("/wt-shared"))
        .collect();
    assert_eq!(
        shared.len(),
        2,
        "both the original repo and the copied repo register the same linked path: {:?}",
        linked_wts
            .iter()
            .map(|w| (&w.repository_id, &w.path, &w.id))
            .collect::<Vec<_>>()
    );
    assert_ne!(
        shared[0].repository_id, shared[1].repository_id,
        "distinct repositories must have distinct repository ids"
    );
    let mut ids: Vec<&str> = snap.worktrees.iter().map(|w| w.id.as_str()).collect();
    ids.sort();
    let total = ids.len();
    ids.dedup();
    assert_eq!(
        ids.len(),
        total,
        "worktree IDs must be unique across repositories even when a registered path is shared"
    );

    // Every snapshot total derived from worktrees must reconcile with the
    // individual records: main + exclusive linked states == linked total.
    let mains = snap.worktrees.iter().filter(|w| w.is_main).count();
    assert_eq!(snap.totals.main_worktrees, mains);
    assert_eq!(snap.totals.linked_worktrees, linked_wts.len());
}

fn state_of(snap: &ScanSnapshot, suffix: &str) -> String {
    linked(snap)
        .into_iter()
        .find(|w| w.path.ends_with(suffix))
        .unwrap_or_else(|| panic!("no linked worktree ending with {suffix}"))
        .removable_state
        .clone()
}

#[test]
fn removable_state_is_exclusive_and_totals_partition_linked_worktrees() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp).join("root");
    fs::create_dir_all(&root).unwrap();
    let repo = init_repo(&root);

    // 1) integrated & clean -> removable
    let clean = root.join("wt-clean");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            clean.to_str().unwrap(),
            "-b",
            "wt-clean",
        ],
    );
    // 2) integrated but dirty -> blocked
    let dirty = root.join("wt-dirty");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            dirty.to_str().unwrap(),
            "-b",
            "wt-dirty",
        ],
    );
    fs::write(dirty.join("readme.txt"), "changed\n").unwrap();
    // 3) unmerged commit -> blocked
    let unmerged = root.join("wt-unmerged");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            unmerged.to_str().unwrap(),
            "-b",
            "wt-unmerged",
        ],
    );
    fs::write(unmerged.join("new.txt"), "new\n").unwrap();
    git(&unmerged, &["add", "new.txt"]);
    git(&unmerged, &["commit", "-q", "-m", "unmerged work"]);
    // 4) detached -> needs_review
    let detached = root.join("wt-detached");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            detached.to_str().unwrap(),
            "HEAD",
        ],
    );
    // 5) stale registration (missing directory) -> prunable
    let stale = root.join("wt-stale");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            stale.to_str().unwrap(),
            "-b",
            "wt-stale",
        ],
    );
    fs::remove_dir_all(&stale).unwrap();
    // 6) linked worktree outside the authorized root -> inaccessible
    let outside = base(&tmp).join("outside-wt");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            outside.to_str().unwrap(),
            "-b",
            "wt-outside",
        ],
    );

    let snap = scan_root(&root, &root.join("__no_active_worktree__"));
    assert_eq!(state_of(&snap, "/wt-clean"), "removable");
    assert_eq!(state_of(&snap, "/wt-dirty"), "blocked");
    assert_eq!(state_of(&snap, "/wt-unmerged"), "blocked");
    assert_eq!(state_of(&snap, "/wt-detached"), "needs_review");
    assert_eq!(state_of(&snap, "/wt-stale"), "prunable");
    assert_eq!(state_of(&snap, "/outside-wt"), "inaccessible");
    for w in &snap.worktrees {
        if w.is_main {
            assert_eq!(w.removable_state, "not_applicable");
        }
    }

    let t = &snap.totals;
    assert_eq!(t.linked_worktrees, 6);
    assert_eq!(
        t.linked_removable
            + t.linked_pre_clean
            + t.linked_needs_review
            + t.linked_blocked
            + t.linked_inaccessible
            + t.linked_prunable,
        t.linked_worktrees,
        "exclusive linked states must partition linked worktrees: {t:?}"
    );
    assert_eq!(t.linked_removable, 1);
    assert_eq!(t.linked_blocked, 2);
    assert_eq!(t.linked_needs_review, 1);
    assert_eq!(t.linked_prunable, 1);
    assert_eq!(t.linked_inaccessible, 1);
    assert_eq!(t.linked_pre_clean, 0);
}
fn merged_worktree(repo: &Path, root: &Path, name: &str) -> PathBuf {
    let wt = root.join(name);
    git(
        repo,
        &["worktree", "add", "-q", wt.to_str().unwrap(), "-b", name],
    );
    fs::write(wt.join("feature.txt"), format!("{name}\n")).unwrap();
    git(&wt, &["add", "feature.txt"]);
    git(&wt, &["commit", "-q", "-m", "feature"]);
    git(repo, &["merge", "--no-ff", "-q", name, "-m", "merge"]);
    wt
}

use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::types::OutcomeStatus;
use muxlayer_cleanup::worktree::discover_worktrees;
use muxlayer_cleanup::worktree_remove::{
    prune_item_from_info, prune_repo_registrations, removal_item_from_info, remove_worktree,
    LiveInspection,
};

fn live_from_scan(
    repo: &Path,
    root: &Path,
    wt: &Path,
) -> (muxlayer_cleanup::types::WorktreeRemovalItem, LiveInspection) {
    let policy = ProtectionPolicy::default();
    let active = vec![(root.join("__none__"), MANAGED_QUERY_SENTINEL.to_string())];
    let snap = scan_root(root, &active[0].0.clone());
    let info = linked(&snap)
        .into_iter()
        .find(|w| w.path == wt.to_string_lossy())
        .expect("linked worktree record")
        .clone();
    let item = removal_item_from_info(&info, &[root.to_path_buf()], &policy).expect("removal item");
    let mut errors = Vec::new();
    let repos = discover_worktrees(
        &[repo.to_path_buf()],
        &[root.to_path_buf()],
        &policy,
        &active,
        &|| false,
        &mut errors,
    );
    let raw = repos[0]
        .worktrees
        .iter()
        .find(|w| w.path == wt)
        .cloned()
        .expect("live raw worktree");
    let others = repos[0]
        .worktrees
        .iter()
        .filter(|w| w.path != wt)
        .map(|w| muxlayer_cleanup::rustmod::display_path(&w.path))
        .collect();
    (
        item,
        LiveInspection {
            raw,
            other_worktrees: others,
        },
    )
}

fn chflags(path: &Path, flag: &str) {
    let out = Command::new("/usr/bin/chflags")
        .arg(flag)
        .arg(path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "chflags {flag} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn git_remove_after_external_partial_state_reports_actual_result() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp).join("root");
    fs::create_dir_all(&root).unwrap();
    let repo = init_repo(&root);
    let wt = merged_worktree(&repo, &root, "wt-ext");

    // Case 1: directory removed externally + registration pruned externally;
    // git worktree remove reports an error-ish state but post-verification
    // proves the removal actually succeeded and the branch is preserved.
    let (item, live) = live_from_scan(&repo, &root, &wt);
    fs::remove_dir_all(&wt).unwrap();
    git(&repo, &["worktree", "prune", "--expire", "now"]);
    let out = remove_worktree(&item, &live, &|| false);
    assert_eq!(out.status, OutcomeStatus::Completed, "{out:?}");
    assert_eq!(out.reason_code, "WORKTREE_REMOVED");
    assert_eq!(out.freed_bytes, item.reclaimable_bytes);
    assert!(git_status(
        &repo,
        &["rev-parse", "--verify", "refs/heads/wt-ext"]
    ));

    // Case 2: directory gone but the registration cannot be cleaned
    // (read-only .git/worktrees) -> command fails and verification fails;
    // the outcome must be PartiallyCompleted (not "nothing happened") and a
    // rescan must surface the stale registration for the prune flow.
    let wt2 = merged_worktree(&repo, &root, "wt-partial");
    let (item2, live2) = live_from_scan(&repo, &root, &wt2);
    fs::remove_dir_all(&wt2).unwrap();
    let reg_dir = repo.join(".git/worktrees/wt-partial");
    chflags(&reg_dir, "uchg");
    let out2 = remove_worktree(&item2, &live2, &|| false);
    chflags(&reg_dir, "nouchg");
    assert_eq!(out2.status, OutcomeStatus::PartiallyCompleted, "{out2:?}");
    assert_eq!(out2.reason_code, "VERIFY_FAILED", "{out2:?}");
    assert_eq!(out2.freed_bytes, item2.reclaimable_bytes);
    assert!(out2.reason.contains("重新扫描"), "{}", out2.reason);
    assert!(git_status(
        &repo,
        &["rev-parse", "--verify", "refs/heads/wt-partial"]
    ));
    let snap = scan_root(&root, &root.join("__none__"));
    assert_eq!(state_of(&snap, "/wt-partial"), "prunable");

    // Follow-up prune flow succeeds after the state is inspectable again.
    let info = linked(&snap)
        .into_iter()
        .find(|w| w.path == wt2.to_string_lossy())
        .unwrap();
    let policy = ProtectionPolicy::default();
    let prune_item =
        prune_item_from_info(info, &[root.to_path_buf()], &policy).expect("prune item");
    let res = prune_repo_registrations(
        &[(0, prune_item)],
        &[root.to_path_buf()],
        &ProtectionPolicy::default(),
        &|| false,
    );
    assert_eq!(res[0].status, OutcomeStatus::Completed, "{res:?}");
    assert_eq!(res[0].reason_code, "WORKTREE_PRUNED");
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

#[test]
fn git_prune_failure_is_not_reported_as_success() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp).join("root");
    fs::create_dir_all(&root).unwrap();
    let repo = init_repo(&root);
    let policy = ProtectionPolicy::default();
    let stale = root.join("wt-stale2");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            stale.to_str().unwrap(),
            "-b",
            "wt-stale2",
        ],
    );
    fs::remove_dir_all(&stale).unwrap();
    let snap = scan_root(&root, &root.join("__none__"));
    let info = linked(&snap)
        .into_iter()
        .find(|w| w.path.ends_with("/wt-stale2"))
        .unwrap();
    assert_eq!(info.removable_state, "prunable");
    let item = prune_item_from_info(info, &[root.to_path_buf()], &policy).expect("prune item");

    // Make the registration directory immutable: git prune cannot delete the
    // stale registration (real git may even exit 0 while logging an error, so
    // post-verification must catch it) and the outcome must not claim success.
    let reg_dir = repo.join(".git/worktrees/wt-stale2");
    chflags(&reg_dir, "uchg");
    let failed = prune_repo_registrations(
        &[(0, item.clone())],
        &[root.to_path_buf()],
        &ProtectionPolicy::default(),
        &|| false,
    );
    chflags(&reg_dir, "nouchg");
    assert_ne!(failed[0].status, OutcomeStatus::Completed, "{failed:?}");
    assert!(
        matches!(
            failed[0].reason_code.as_str(),
            "VERIFY_FAILED" | "GIT_PRUNE_FAILED"
        ),
        "{failed:?}"
    );
    assert!(
        failed[0].reason.contains("重新") || failed[0].reason.contains("失败"),
        "{}",
        failed[0].reason
    );
    assert!(
        git_status(&repo, &["worktree", "list", "--porcelain"]),
        "git list remains available"
    );

    // Cancel before starting: reported cancelled, nothing executed.
    let cancelled = prune_repo_registrations(
        &[(0, item.clone())],
        &[root.to_path_buf()],
        &ProtectionPolicy::default(),
        &|| true,
    );
    assert_eq!(
        cancelled[0].status,
        OutcomeStatus::Cancelled,
        "{cancelled:?}"
    );

    // After restoring permission the same prune succeeds and branches remain.
    let ok = prune_repo_registrations(
        &[(0, item)],
        &[root.to_path_buf()],
        &ProtectionPolicy::default(),
        &|| false,
    );
    assert_eq!(ok[0].status, OutcomeStatus::Completed, "{ok:?}");
    assert_eq!(ok[0].reason_code, "WORKTREE_PRUNED");
    assert!(git_status(
        &repo,
        &["rev-parse", "--verify", "refs/heads/wt-stale2"]
    ));
}

#[test]
fn revalidation_rejects_replaced_repository_identity() {
    use muxlayer_cleanup::protection::ProtectionPolicy;
    use muxlayer_cleanup::worktree_remove::{
        removal_item_from_info, revalidate_removal, RemovalCheck,
    };
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp).join("root");
    fs::create_dir_all(&root).unwrap();
    let repo = init_repo(&root);
    let wt = root.join("wt-id");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat-id",
            wt.to_str().unwrap(),
            "main",
        ],
    );
    fs::write(wt.join("f.txt"), "x\n").unwrap();
    git(&wt, &["add", "."]);
    git(&wt, &["commit", "-q", "-m", "feat"]);
    git(&repo, &["merge", "--no-ff", "-q", "-m", "merge", "feat-id"]);

    let snap = scan_root(&root, &root.join("__none__"));
    let info = linked(&snap)
        .into_iter()
        .find(|w| w.path.ends_with("/wt-id"))
        .expect("linked worktree");
    let policy = ProtectionPolicy::builtins();
    let roots = vec![root.clone()];
    let mut item = removal_item_from_info(info, &roots, &policy)
        .unwrap_or_else(|e: RemovalCheck| panic!("expected removable: {e:?}"));
    let active = vec![(root.join("__none__"), MANAGED_QUERY_SENTINEL.to_string())];
    assert!(revalidate_removal(&item, &roots, &policy, &active, &|| false).is_ok());
    item.git_dir = "/tmp/not-the-real-git-dir".to_string();
    let err = revalidate_removal(&item, &roots, &policy, &active, &|| false)
        .err()
        .expect("mismatched git dir must be rejected");
    assert_eq!(err.reason_code, "DIR_CHANGED");
    assert_eq!(err.status, muxlayer_cleanup::types::OutcomeStatus::Skipped);
}
