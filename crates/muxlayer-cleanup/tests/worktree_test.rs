use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use muxlayer_cleanup::scan::{scan, ScanOptions};
use muxlayer_cleanup::types::{IntegrationLevel, ScanState, WorktreeInfo};
use tempfile::TempDir;

fn base(tmp: &TempDir) -> PathBuf {
    fs::canonicalize(tmp.path()).unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("/usr/bin/git")
        .args([
            "-c",
            "user.name=Tester",
            "-c",
            "user.email=tester@example.com",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_TERMINAL_PROMPT", "0")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {:?} failed in {}: {}\n{}",
        args,
        dir.display(),
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_string()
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
        "cargo build failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn write_project(dir: &Path, content: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"wt-demo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(dir.join("build.rs"), "fn main() {}\n").unwrap();
    fs::write(dir.join("src/main.rs"), content).unwrap();
}

fn find<'a>(wts: &'a [WorktreeInfo], name: &str) -> &'a WorktreeInfo {
    wts.iter().find(|w| w.name == name).unwrap_or_else(|| {
        panic!(
            "worktree {name} not found in {:?}",
            wts.iter().map(|w| &w.name).collect::<Vec<_>>()
        )
    })
}

fn index_stat(repo: &Path) -> (u64, i64, i64) {
    let meta = fs::symlink_metadata(repo.join(".git/index")).unwrap();
    (meta.ino(), meta.mtime(), meta.mtime_nsec())
}

#[test]
fn real_git_worktree_discovery_status_integration_and_read_only() {
    let tmp = TempDir::new().unwrap();
    let base_dir = base(&tmp);
    let root = base_dir.join("scanroot");
    let repo = root.join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    write_project(&repo, "fn main() { println!(\"v1\"); }\n");
    fs::write(repo.join(".gitignore"), "target/\n.env\n*.pem\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);

    let wt = |name: &str| root.join(name);
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/merged",
            wt("wt-merged").to_str().unwrap(),
            "main",
        ],
    );
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/unmerged",
            wt("wt-unmerged").to_str().unwrap(),
            "main",
        ],
    );
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/suspect",
            wt("wt-suspect").to_str().unwrap(),
            "main",
        ],
    );

    // Unmerged: commit different content.
    fs::write(
        wt("wt-unmerged").join("src/main.rs"),
        "fn main() { println!(\"unmerged\"); }\n",
    )
    .unwrap();
    git(&wt("wt-unmerged"), &["commit", "-qam", "unmerged work"]);

    // Suspect: branch content equals main's new tip tree (same content, separate commit).
    let suspect_content = "fn main() { println!(\"same-content\"); }\n";
    fs::write(wt("wt-suspect").join("src/main.rs"), suspect_content).unwrap();
    git(&wt("wt-suspect"), &["commit", "-qam", "suspect work"]);
    fs::write(repo.join("src/main.rs"), suspect_content).unwrap();
    git(&repo, &["commit", "-qam", "main same content"]);

    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "--detach",
            wt("wt-detached").to_str().unwrap(),
            "main",
        ],
    );
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/locked",
            wt("wt-locked").to_str().unwrap(),
            "main",
        ],
    );
    git(
        &repo,
        &[
            "worktree",
            "lock",
            "--reason",
            "testing",
            wt("wt-locked").to_str().unwrap(),
        ],
    );
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/dirty",
            wt("wt-dirty").to_str().unwrap(),
            "main",
        ],
    );

    // Worktree outside the authorized scan root.
    let outside = base_dir.join("outside-wt");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feat/outside",
            outside.to_str().unwrap(),
            "main",
        ],
    );

    // Dirty worktree contents: ignored secrets + regen dir, tracked change, staged, untracked.
    let dirty = wt("wt-dirty");
    fs::write(dirty.join(".env"), "SECRET_TOKEN=abc\n").unwrap();
    fs::write(dirty.join("secret.pem"), "PRIVATE KEY\n").unwrap();
    fs::write(dirty.join("staged.txt"), "staged\n").unwrap();
    git(&dirty, &["add", "staged.txt"]);
    fs::write(dirty.join("untracked.txt"), "untracked\n").unwrap();
    fs::write(
        dirty.join("src/main.rs"),
        "fn main() { println!(\"dirty edit\"); }\n",
    )
    .unwrap();
    fs::create_dir_all(dirty.join("target/manual")).unwrap();
    fs::write(dirty.join("target/manual/ignored.bin"), vec![1u8; 4096]).unwrap();

    // Build main + dirty so real incremental caches exist for build-cleanup candidates.
    cargo_build(&repo);
    cargo_build(&dirty);

    let before_worktrees = git(&repo, &["worktree", "list", "--porcelain"]);
    let before_branches = git(
        &repo,
        &[
            "branch",
            "--list",
            "--format=%(refname:short) %(objectname)",
        ],
    );
    let before_index = index_stat(&repo);
    let env_before = fs::read(dirty.join(".env")).unwrap();

    let now_ms = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64;
    let options = ScanOptions {
        scan_id: "wt-scan".into(),
        generation: 1,
        roots: vec![root.clone()],
        authorized_roots: None,
        user_rules: Vec::new(),
        extra_protected: Vec::new(),
        keep_days: 0,
        now_ms,
        scan_concurrency: 2,
        active_tasks: Vec::new(),
        global_cache_env: None,
        discover_authorized_roots: false,
        home_dir: None,
    };
    let snap = scan(&options, &|| false, &mut |_| {});
    assert_eq!(snap.state, ScanState::Completed);
    assert!(
        snap.worktrees.len() >= 8,
        "expected main + linked worktrees, got {}",
        snap.worktrees.len()
    );

    // All worktrees belong to one repo group.
    let repo_name = "repo";
    assert!(snap.worktrees.iter().any(|w| w.repo_name == repo_name));

    // Main worktree.
    let main = snap
        .worktrees
        .iter()
        .find(|w| w.is_main && w.name == "repo")
        .unwrap();
    assert!(main
        .protected_reasons
        .iter()
        .any(|r| r.contains("主工作树")));
    assert_eq!(main.branch.as_deref(), Some("main"));
    assert!(main.head.is_some());
    assert_eq!(main.integration, IntegrationLevel::NotApplicable);
    assert!(main.integration_evidence.contains("主工作树"));
    assert!(!main.outside_roots && main.accessible);
    assert_eq!(main.active_agent, "unknown");
    assert!(
        main.build_cleanable_bytes > 0,
        "main built with incremental caches"
    );
    assert!(main.build_candidates >= 1);

    // Shared identity with the project view.
    let main_project = snap
        .projects
        .iter()
        .find(|p| p.path == repo.to_str().unwrap())
        .expect("repo project");
    assert_eq!(main.project_id.as_deref(), Some(main_project.id.as_str()));
    assert!(
        !main.id.is_empty() && main.id != main_project.id,
        "R2.2: worktree ids are scoped to the repository identity so copied repositories registering the same path never collide"
    );
    assert_eq!(main_project.branch.as_deref(), Some("main"));
    assert!(main_project.is_worktree && main_project.main_worktree);

    // Integration levels.
    let merged = find(&snap.worktrees, "wt-merged");
    assert_eq!(
        merged.integration,
        IntegrationLevel::Integrated,
        "{}",
        merged.integration_evidence
    );
    assert!(merged.integration_evidence.contains("ancestry"));
    let unmerged = find(&snap.worktrees, "wt-unmerged");
    assert_eq!(
        unmerged.integration,
        IntegrationLevel::Unmerged,
        "{}",
        unmerged.integration_evidence
    );
    assert!(unmerged
        .protected_reasons
        .iter()
        .any(|r| r.contains("未合并")));
    let suspect = find(&snap.worktrees, "wt-suspect");
    assert_eq!(
        suspect.integration,
        IntegrationLevel::Suspect,
        "{}",
        suspect.integration_evidence
    );
    assert!(suspect.integration_evidence.contains("内容证据"));
    assert!(suspect
        .protected_reasons
        .iter()
        .any(|r| r.contains("疑似已集成")));
    let detached = find(&snap.worktrees, "wt-detached");
    assert!(detached.detached);
    assert_eq!(detached.integration, IntegrationLevel::Unknown);
    let locked = find(&snap.worktrees, "wt-locked");
    assert!(locked.locked);
    assert_eq!(locked.locked_reason.as_deref(), Some("testing"));
    assert!(locked
        .protected_reasons
        .iter()
        .any(|r| r.contains("已锁定")));

    // Dirty worktree: status counts, protected local files, build artifacts still cleanable.
    let dirty_w = find(&snap.worktrees, "wt-dirty");
    assert!(dirty_w.dirty_count >= 1);
    assert!(dirty_w.staged_count >= 1);
    assert!(dirty_w.untracked_count >= 1);
    assert!(dirty_w
        .ignored_protected
        .iter()
        .any(|e| e.path == ".env" && e.protected && e.name == ".env"));
    assert!(dirty_w
        .ignored_protected
        .iter()
        .any(|e| e.path == "secret.pem" && e.protected && e.class == "protected"));
    // target/ contains a manual user file (target/manual/ignored.bin), so the
    // whole ignored directory is NOT proven regenerable: it is classified
    // unknown and blocks removal (name-only heuristics are no longer trusted).
    assert_eq!(dirty_w.ignored_regen_count, 0);
    assert!(dirty_w.ignored_unknown_count >= 1);
    assert!(dirty_w
        .ignored_protected
        .iter()
        .any(|e| e.path == "target" && e.class == "unknown"));
    assert!(dirty_w.ignored_total >= 3);
    assert!(dirty_w.protected_reasons.iter().any(|r| r.contains(".env")));
    assert!(dirty_w.build_cleanable_bytes > 0);
    assert!(dirty_w.build_candidates >= 1);
    assert!(!dirty_w.git_status_unknown);
    let dirty_project = snap
        .projects
        .iter()
        .find(|p| p.path == dirty.to_str().unwrap())
        .unwrap();
    assert_eq!(
        dirty_w.project_id.as_deref(),
        Some(dirty_project.id.as_str())
    );
    assert_eq!(dirty_w.total_bytes, dirty_project.total_bytes);
    assert_eq!(
        dirty_w.total_bytes,
        dirty_w.build_bytes + dirty_w.source_bytes + dirty_w.other_bytes
    );

    // Outside-roots worktree is listed read-only without sizes or cleanup.
    let outside_w = find(&snap.worktrees, "outside-wt");
    assert!(outside_w.outside_roots);
    assert!(!outside_w.accessible);
    assert!(outside_w.project_id.is_none());
    assert_eq!(outside_w.build_cleanable_bytes, 0);
    assert!(outside_w
        .protected_reasons
        .iter()
        .any(|r| r.contains("不在授权扫描范围")));

    // Cleanup candidates must never include anything in the outside worktree or .env.
    for c in snap.candidates.values() {
        assert!(!c.unit_path.contains("outside-wt"));
        assert!(!c.unit_path.contains(".env"));
    }
    // Worktrees expose no removal actions in R1 (checked structurally: no such field
    // exists on WorktreeInfo); verify Git state was untouched by the read-only scan.
    let after_worktrees = git(&repo, &["worktree", "list", "--porcelain"]);
    let after_branches = git(
        &repo,
        &[
            "branch",
            "--list",
            "--format=%(refname:short) %(objectname)",
        ],
    );
    assert_eq!(
        before_worktrees, after_worktrees,
        "worktree registrations must be unchanged"
    );
    assert_eq!(
        before_branches, after_branches,
        "branches must be unchanged"
    );
    assert_eq!(
        index_stat(&repo),
        before_index,
        "read-only scan must not touch the git index"
    );
    assert_eq!(fs::read(dirty.join(".env")).unwrap(), env_before);
    assert!(dirty.join("untracked.txt").exists());
}

#[test]
fn main_only_repository_worktree_discovery_uses_no_git_subprocess() {
    let tmp = TempDir::new().unwrap();
    let base_dir = base(&tmp);
    let repo = base_dir.join("repo");
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    write_project(&repo, "fn main() {}\n");
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-qm", "init"]);
    let expected_head = git(&repo, &["rev-parse", "HEAD"]);

    let policy = muxlayer_cleanup::protection::ProtectionPolicy::new(&[], &[]);
    let cancel = || false;
    // Warm the process-wide git version cache with a first call.
    let mut errs = Vec::new();
    let first = muxlayer_cleanup::worktree::discover_worktrees(
        std::slice::from_ref(&repo),
        std::slice::from_ref(&repo),
        &policy,
        &[],
        &cancel,
        &mut errs,
    );
    assert_eq!(first.len(), 1);
    assert!(errs.is_empty(), "errors: {errs:?}");

    let before = muxlayer_cleanup::proc::commands_executed();
    let mut errs = Vec::new();
    let repos = muxlayer_cleanup::worktree::discover_worktrees(
        std::slice::from_ref(&repo),
        std::slice::from_ref(&repo),
        &policy,
        &[],
        &cancel,
        &mut errs,
    );
    let spawned = muxlayer_cleanup::proc::commands_executed() - before;
    assert_eq!(spawned, 0, "main-only repository must not spawn git");
    assert!(errs.is_empty(), "errors: {errs:?}");
    assert_eq!(repos.len(), 1);
    assert_eq!(repos[0].worktrees.len(), 1);
    let wt = &repos[0].worktrees[0];
    assert!(wt.is_main);
    assert_eq!(wt.branch.as_deref(), Some("main"));
    assert_eq!(wt.branch_full.as_deref(), Some("refs/heads/main"));
    assert_eq!(wt.head.as_deref(), Some(expected_head.as_str()));
    assert!(!wt.detached);
    assert_eq!(wt.integration, IntegrationLevel::NotApplicable);
}
