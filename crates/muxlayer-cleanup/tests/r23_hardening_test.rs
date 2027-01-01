//! R2.3-A hardening negative controls: global cache whitelist, command asset
//! policy revalidation, worktree regenerable scope (no live expansion),
//! submodule protection, build-lock state, and prune policy recheck.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use muxlayer_cleanup::ecosystem::{
    cache_path_allowed, scan_global_caches_cancellable, GlobalCacheEnv,
};
use muxlayer_cleanup::plan::{revalidate_asset, RevalidateOptions};
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::scan::{scan, ScanOptions};
use muxlayer_cleanup::types::{
    AssetCandidate, IntegrationLevel, ProtectionRule, ScanSnapshot, ScanState, WorktreeInfo,
};
use muxlayer_cleanup::worktree_remove::{
    prune_item_from_info, prune_repo_registrations, removal_item_from_info, revalidate_removal,
    worktree_build_state, RemovalCheck, WorktreeBuildState, MANAGED_QUERY_SENTINEL,
};
use tempfile::TempDir;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn base(tmp: &TempDir) -> PathBuf {
    fs::canonicalize(tmp.path()).unwrap()
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("/usr/bin/git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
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

fn init_repo(root: &Path, name: &str) -> PathBuf {
    let repo = root.join(name);
    fs::create_dir_all(&repo).unwrap();
    git(&repo, &["init", "-q", "-b", "main"]);
    git(&repo, &["config", "user.email", "r23@example.invalid"]);
    git(&repo, &["config", "user.name", "R2.3 Test"]);
    git(&repo, &["config", "commit.gpgsign", "false"]);
    fs::write(repo.join("readme.txt"), "base\n").unwrap();
    git(&repo, &["add", "."]);
    git(&repo, &["commit", "-q", "-m", "base"]);
    repo
}

fn scan_root(root: &Path) -> ScanSnapshot {
    let options = ScanOptions {
        scan_id: "r23-hard".into(),
        generation: 1,
        roots: vec![root.to_path_buf()],
        authorized_roots: None,
        user_rules: Vec::new(),
        extra_protected: Vec::new(),
        keep_days: 0,
        now_ms: now_ms(),
        scan_concurrency: 2,
        active_tasks: vec![(root.join("__none__"), MANAGED_QUERY_SENTINEL.to_string())],
        global_cache_env: None,
        discover_authorized_roots: false,
        home_dir: None,
    };
    let snap = scan(&options, &|| false, &mut |_| {});
    assert_eq!(snap.state, ScanState::Completed);
    snap
}

fn candidate_for_go(cache: &Path) -> AssetCandidate {
    AssetCandidate {
        id: "gc-test-go".to_string(),
        project_id: None,
        project_name: "global".to_string(),
        root: String::new(),
        ecosystem: "go".to_string(),
        kind: "global_go_build".to_string(),
        scope: "global".to_string(),
        display_name: "Go Build Cache".to_string(),
        path: cache.to_string_lossy().to_string(),
        targets: Vec::new(),
        allocated_bytes: 0,
        reclaimable_bytes: 0,
        shared_hardlink_bytes: 0,
        logical_bytes: 0,
        files: 0,
        newest_mtime_ms: None,
        cleanable: true,
        reasons: Vec::new(),
        default_selected: false,
        requires_rebuild: false,
        requires_reinstall: false,
        requires_network: false,
        risk: "low".to_string(),
        recovery: String::new(),
        evidence: Vec::new(),
        lock: None,
        target_lock: None,
        locks: Vec::new(),
        cargo_version: None,
        manifest_path: None,
        workspace_root: None,
        target_dir: None,
        build_dir: None,
        command_action: Some("go_clean_cache".to_string()),
        command_cache_path: Some(cache.to_string_lossy().to_string()),
        toolchain_pin: None,
        unit_roots: Vec::new(),
        units: Vec::new(),
        residual_unknown_bytes: 0,
        residual_unknown_files: 0,
        residual_protected_bytes: 0,
        residual_protected_files: 0,
    }
}

#[test]
fn cache_whitelist_rejects_arbitrary_paths_and_accepts_tool_markers() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();

    // Go cache needs the real Go cache README marker.
    let go = root.join("caches/go-build");
    fs::create_dir_all(&go).unwrap();
    assert!(!cache_path_allowed("go_clean_cache", &go, &home));
    fs::write(
        go.join("README"),
        b"This directory holds cached build artifacts from the Go build system.\n",
    )
    .unwrap();
    assert!(cache_path_allowed("go_clean_cache", &go, &home));
    let go_link = root.join("go-link");
    std::os::unix::fs::symlink(&go, &go_link).unwrap();
    assert!(!cache_path_allowed("go_clean_cache", &go_link, &home));
    assert!(!cache_path_allowed("go_clean_cache", Path::new("/"), &home));
    assert!(!cache_path_allowed("go_clean_cache", &home, &home));
    assert!(!cache_path_allowed(
        "go_clean_cache",
        Path::new("/private/tmp"),
        &home
    ));

    // pip cache: name/marker combination.
    let pip = root.join("caches/pip");
    fs::create_dir_all(&pip).unwrap();
    assert!(!cache_path_allowed("pip_cache_purge", &pip, &home));
    fs::create_dir_all(pip.join("http-v2")).unwrap();
    assert!(cache_path_allowed("pip_cache_purge", &pip, &home));
    let important = root.join("caches/important");
    fs::create_dir_all(important.join("http-v2")).unwrap();
    assert!(!cache_path_allowed("pip_cache_purge", &important, &home));

    // pnpm store: path must carry pnpm + store components.
    let store = home.join("Library/pnpm/store/v10");
    fs::create_dir_all(&store).unwrap();
    assert!(cache_path_allowed("pnpm_store_prune", &store, &home));
    assert!(!cache_path_allowed("pnpm_store_prune", &important, &home));
    assert!(!cache_path_allowed("pnpm_store_prune", &root, &home));
}

#[test]
fn command_asset_policy_and_whitelist_are_rechecked_before_planning() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let home = root.join("home");
    let go = home.join("Library/Caches/go-build");
    fs::create_dir_all(&go).unwrap();
    fs::write(
        go.join("README"),
        b"This directory holds cached build artifacts from the Go build system.\n",
    )
    .unwrap();
    let env = GlobalCacheEnv {
        home: home.clone(),
        go_cache: Some(go.clone()),
        ..Default::default()
    };
    let candidate = candidate_for_go(&fs::canonicalize(&go).unwrap());
    let mut cache = HashMap::new();
    let default_policy = ProtectionPolicy::default();
    let opts = RevalidateOptions {
        policy: &default_policy,
        authorized_roots: &[],
        cargo_verified: false,
        live_cargo_version: "",
        allowed_global_trees: &[],
        live_global_env: Some(&env),
        cancel: None,
    };
    assert!(revalidate_asset(&candidate, &opts, &mut cache).is_ok());

    let protect = ProtectionPolicy::new(
        &[ProtectionRule {
            id: "p1".to_string(),
            kind: "path".to_string(),
            value: go.to_string_lossy().to_string(),
            note: None,
        }],
        &[],
    );
    let opts_protect = RevalidateOptions {
        policy: &protect,
        ..opts
    };
    let err = revalidate_asset(&candidate, &opts_protect, &mut cache)
        .expect_err("protected cache must be rejected");
    assert_eq!(err.code, "PROTECTED");

    let exclude = ProtectionPolicy::new(
        &[ProtectionRule {
            id: "e1".to_string(),
            kind: "exclude".to_string(),
            value: go.to_string_lossy().to_string(),
            note: None,
        }],
        &[],
    );
    let opts_exclude = RevalidateOptions {
        policy: &exclude,
        ..opts
    };
    let err = revalidate_asset(&candidate, &opts_exclude, &mut cache)
        .expect_err("excluded cache must be rejected");
    assert_eq!(err.code, "PROTECTED");

    // An env path that fails whitelist validation is never cleanable and a
    // cancelled global cache scan returns empty (no partial completion).
    let bad_env = GlobalCacheEnv {
        home: home.clone(),
        go_cache: Some(root.join("not-a-go-cache")),
        ..Default::default()
    };
    fs::create_dir_all(root.join("not-a-go-cache")).unwrap();
    let (_, assets) = scan_global_caches_cancellable(
        &bad_env,
        &ProtectionPolicy::default(),
        7,
        now_ms(),
        &|| false,
    );
    assert!(
        !assets
            .iter()
            .any(|a| a.command_action.as_deref() == Some("go_clean_cache") && a.cleanable),
        "arbitrary GOCACHE must not become cleanable: {assets:?}"
    );
    let (infos, assets) =
        scan_global_caches_cancellable(&env, &ProtectionPolicy::default(), 7, now_ms(), &|| true);
    assert!(infos.is_empty() && assets.is_empty());
}

fn cargo(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new("cargo")
        .args(args)
        .current_dir(dir)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_BUILD_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .output()
        .unwrap()
}

#[test]
fn worktree_regen_scope_cannot_expand_live_and_lock_state_is_conservative() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let repo = init_repo(&root, "repo");
    fs::write(repo.join(".gitignore"), "target/\n").unwrap();
    git(&repo, &["add", ".gitignore"]);
    git(&repo, &["commit", "-q", "-m", "gitignore"]);
    let wt = root.join("wt-rust");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "feature-rust",
            wt.to_str().unwrap(),
            "main",
        ],
    );
    fs::create_dir_all(wt.join("src")).unwrap();
    fs::write(
        wt.join("Cargo.toml"),
        "[package]\nname = \"wtrust\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(wt.join("src/main.rs"), "fn main() {}\n").unwrap();
    let lockout = cargo(&wt, &["generate-lockfile"]);
    assert!(
        lockout.status.success(),
        "generate-lockfile failed: {}",
        String::from_utf8_lossy(&lockout.stderr)
    );
    git(&wt, &["add", "Cargo.toml", "Cargo.lock", "src/main.rs"]);
    git(&wt, &["commit", "-q", "-m", "rust"]);
    git(
        &repo,
        &["merge", "--no-ff", "-q", "-m", "merge", "feature-rust"],
    );
    let out = cargo(&wt, &["build"]);
    assert!(
        out.status.success(),
        "cargo build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let snap = scan_root(&root);
    let info = snap
        .worktrees
        .iter()
        .find(|w| w.path == wt.to_string_lossy())
        .expect("linked worktree");
    assert_eq!(info.integration, IntegrationLevel::Integrated);
    assert!(
        info.ignored_regen_count >= 1 && info.ignored_unknown_count == 0,
        "clean Rust target should be regenerable: {info:?}"
    );
    assert!(
        !info.verified_regen_roots.is_empty(),
        "scan must record verified regenerable roots"
    );
    let policy = ProtectionPolicy::default();
    let roots = vec![root.clone()];
    let active = vec![(root.join("__none__"), MANAGED_QUERY_SENTINEL.to_string())];
    let item = removal_item_from_info(info, &roots, &policy).expect("removable item");
    assert!(revalidate_removal(&item, &roots, &policy, &active, &|| false).is_ok());

    // Live revalidation can never expand the scan-time regenerable scope.
    let mut narrowed = item.clone();
    narrowed.verified_regen_roots.clear();
    let err = revalidate_removal(&narrowed, &roots, &policy, &active, &|| false)
        .err()
        .expect("scope expansion must be rejected");
    assert_eq!(err.reason_code, "IGNORED_UNKNOWN", "{err:?}");

    // Non-empty doc dir with a protected .env invalidates the regenerable
    // verdict (W-1): target becomes unknown and removal is refused.
    let doc = wt.join("target/debug/doc");
    fs::create_dir_all(&doc).unwrap();
    fs::write(doc.join(".env"), "SECRET=stay\n").unwrap();
    let snap2 = scan_root(&root);
    let info2 = snap2
        .worktrees
        .iter()
        .find(|w| w.path == wt.to_string_lossy())
        .unwrap();
    assert!(
        info2.ignored_unknown_count > 0 && info2.ignored_regen_count == 0,
        "doc/.env must block regenerable verdict: {info2:?}"
    );
    let err: RemovalCheck = removal_item_from_info(info2, &roots, &policy).unwrap_err();
    assert_eq!(err.reason_code, "IGNORED_UNKNOWN", "{err:?}");
    assert!(doc.join(".env").exists());
    fs::remove_file(doc.join(".env")).unwrap();

    // Missing Cargo lock files in a live profile dir are Unknown, not idle.
    let lock = wt.join("target/debug/.cargo-lock");
    assert!(lock.is_file());
    let mut lock_backups = Vec::new();
    for name in muxlayer_cleanup::fs_safety::CARGO_LOCK_NAMES {
        let p = wt.join("target/debug").join(name);
        if p.is_file() {
            lock_backups.push((p.clone(), fs::read(&p).unwrap()));
            fs::remove_file(&p).unwrap();
        }
    }
    assert!(
        matches!(
            worktree_build_state(&wt, &|| false),
            WorktreeBuildState::Unknown(_)
        ),
        "missing lock must report Unknown"
    );
    let err = revalidate_removal(&item, &roots, &policy, &active, &|| false)
        .err()
        .expect("missing lock must block");
    assert_eq!(err.reason_code, "BUILD_STATE_UNKNOWN", "{err:?}");

    // A held lock reports Building and blocks removal.
    for (p, data) in &lock_backups {
        fs::write(p, data).unwrap();
    }
    let f = fs::File::open(&lock).unwrap();
    {
        use std::os::fd::AsFd;
        rustix::fs::flock(
            f.as_fd(),
            rustix::fs::FlockOperation::NonBlockingLockExclusive,
        )
        .expect("flock test lock");
        let err = revalidate_removal(&item, &roots, &policy, &active, &|| false)
            .err()
            .expect("busy lock must block");
        assert_eq!(err.reason_code, "BUILD_IN_PROGRESS", "{err:?}");
    }
    let _ = fs::remove_file(&lock);
}

#[test]
fn worktree_with_submodule_is_never_auto_removed() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let subrepo = init_repo(&root, "subsrc");
    fs::write(subrepo.join(".gitignore"), ".env\n").unwrap();
    fs::write(subrepo.join("sub.txt"), "sub\n").unwrap();
    git(&subrepo, &["add", ".gitignore", "sub.txt"]);
    git(&subrepo, &["commit", "-q", "-m", "sub files"]);
    let repo = init_repo(&root, "mainrepo");
    let sub_url = subrepo.to_string_lossy().to_string();
    let out = Command::new("/usr/bin/git")
        .args([
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "add",
            &sub_url,
            "sub",
        ])
        .current_dir(&repo)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "submodule add failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    git(&repo, &["commit", "-q", "-m", "add submodule"]);
    let wt = root.join("wt-sub");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "sub-feature",
            wt.to_str().unwrap(),
            "main",
        ],
    );
    git(
        &repo,
        &["merge", "--no-ff", "-q", "-m", "merge sub", "sub-feature"],
    );
    let out = Command::new("/usr/bin/git")
        .args([
            "-c",
            "protocol.file.allow=always",
            "submodule",
            "update",
            "--init",
        ])
        .current_dir(&wt)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "submodule update failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // Ignored local data inside the submodule worktree, invisible to the
    // top-level worktree's git status --ignored.
    let env_file = wt.join("sub/.env");
    fs::write(&env_file, "SUBMODULE_SECRET=keep\n").unwrap();

    let snap = scan_root(&root);
    let info: &WorktreeInfo = snap
        .worktrees
        .iter()
        .find(|w| w.path == wt.to_string_lossy())
        .expect("submodule worktree");
    assert!(info.has_submodule, "submodule must be detected");
    assert!(
        !matches!(info.removable_state.as_str(), "removable" | "pre_clean"),
        "submodule worktree must not be removable: {}",
        info.removable_state
    );
    let policy = ProtectionPolicy::default();
    let roots = vec![root.clone()];
    let err = removal_item_from_info(info, &roots, &policy)
        .expect_err("submodule worktree removal must be refused");
    assert_eq!(err.reason_code, "PROTECTED", "{err:?}");
    assert!(env_file.exists());
    assert!(wt.join("sub/.git").exists());
}

#[test]
fn prune_execution_rechecks_protection_policy() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let repo = init_repo(&root, "repo");
    let wt = root.join("wt-stale");
    git(
        &repo,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "stale-branch",
            wt.to_str().unwrap(),
            "main",
        ],
    );
    git(
        &repo,
        &[
            "merge",
            "--no-ff",
            "-q",
            "-m",
            "merge stale",
            "stale-branch",
        ],
    );
    fs::remove_dir_all(&wt).unwrap();
    let snap = scan_root(&root);
    let info = snap
        .worktrees
        .iter()
        .find(|w| w.prunable && w.path == wt.to_string_lossy())
        .expect("prunable registration");
    let policy = ProtectionPolicy::default();
    let roots = vec![root.clone()];
    let item = prune_item_from_info(info, &roots, &policy).expect("prune item");
    let protect = ProtectionPolicy::new(
        &[ProtectionRule {
            id: "p-repo".to_string(),
            kind: "path".to_string(),
            value: repo.to_string_lossy().to_string(),
            note: None,
        }],
        &[],
    );
    let res = prune_repo_registrations(&[(0, item)], &roots, &protect, &|| false);
    assert_eq!(res.len(), 1);
    assert_eq!(
        res[0].status,
        muxlayer_cleanup::types::OutcomeStatus::Skipped
    );
    assert_eq!(res[0].reason_code, "PROTECTED");
    let list = git(&repo, &["worktree", "list", "--porcelain"]);
    assert!(
        list.contains("wt-stale") && list.contains("prunable"),
        "prune must not run under new protection: {list}"
    );
}
