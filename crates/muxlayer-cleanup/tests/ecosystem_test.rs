use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

use muxlayer_cleanup::ecosystem::{resolve_global_cache_env, scan_global_caches, GlobalCacheEnv};
use muxlayer_cleanup::execute::{execute_plan, ExecuteOptions};
use muxlayer_cleanup::plan::{create_plan, CreatePlanInput};
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::scan::{scan, ScanOptions};
use muxlayer_cleanup::types::PlanState;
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

fn scan_root(root: &Path) -> muxlayer_cleanup::types::ScanSnapshot {
    let options = ScanOptions {
        scan_id: "eco-scan".into(),
        generation: 1,
        roots: vec![root.to_path_buf()],
        authorized_roots: None,
        user_rules: Vec::new(),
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

fn plan_and_execute(
    snap: &muxlayer_cleanup::types::ScanSnapshot,
    selected: &[String],
    root: &Path,
    live_env: Option<&GlobalCacheEnv>,
) -> muxlayer_cleanup::types::ExecReport {
    let policy = ProtectionPolicy::default();
    let roots = vec![root.to_path_buf()];
    let live_version = muxlayer_cleanup::rustmod::cargo_version().unwrap_or_default();
    let allowed_global = live_env
        .map(muxlayer_cleanup::ecosystem::allowlisted_global_tree_paths)
        .unwrap_or_default();
    let plan = create_plan(&CreatePlanInput {
        plan_id: "eco-plan",
        scan_id: &snap.scan_id,
        generation: snap.generation,
        confirm_token: "tok",
        selected_ids: selected,
        candidates: &snap.candidates,
        asset_candidates: &snap.asset_candidates,
        worktrees: &snap.worktrees,
        policy: &policy,
        authorized_roots: &roots,
        now_ms: now_ms(),
        ttl_ms: 60_000,
        cargo_verified: true,
        live_cargo_version: &live_version,
        allowed_global_trees: &allowed_global,
        live_global_env: live_env,
    })
    .unwrap();
    let cancel = || false;
    let mut progress = |_| {};
    let mut opts = ExecuteOptions {
        policy: &policy,
        authorized_roots: &roots,
        cancel: &cancel,
        now_ms: now_ms(),
        cargo_verified: true,
        live_cargo_version: &live_version,
        allowed_global_trees: &allowed_global,
        live_global_env: live_env,
        active_tasks: &[],
        events: None,
        progress: &mut progress,
    };
    execute_plan(&plan, &mut opts).unwrap()
}

#[test]
fn node_modules_cleanup_preserves_source_lockfile_and_external_symlink_target() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let proj = root.join("web");
    fs::create_dir_all(proj.join("node_modules/pkg")).unwrap();
    fs::write(proj.join("package.json"), "{\"name\":\"web\"}\n").unwrap();
    fs::write(proj.join("package-lock.json"), "{}\n").unwrap();
    fs::write(proj.join("index.js"), "console.log('ok')\n").unwrap();
    fs::write(proj.join("node_modules/pkg/index.js"), vec![b'x'; 8192]).unwrap();
    let outside = root.join("outside-dep");
    fs::create_dir_all(&outside).unwrap();
    fs::write(outside.join("keep.js"), "keep\n").unwrap();
    symlink(&outside, proj.join("node_modules/local-link")).unwrap();
    fs::create_dir_all(proj.join(".next/cache")).unwrap();
    fs::write(proj.join(".next/cache/blob"), vec![b'c'; 4096]).unwrap();

    let snap = scan_root(&root);
    let project = snap.projects.iter().find(|p| p.name == "web").unwrap();
    assert_eq!(project.cleanable_count, 2, "node_modules + .next/cache");
    let nm = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "node_modules")
        .unwrap();
    assert!(nm.cleanable);
    assert!(!nm.default_selected);
    assert!(nm.requires_reinstall);
    assert!(nm.requires_network);
    let cache = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "node_cache")
        .unwrap();
    assert!(cache.cleanable);

    let report = plan_and_execute(&snap, &[nm.id.clone(), cache.id.clone()], &root, None);
    assert_eq!(report.status, PlanState::Completed, "{report:?}");
    assert!(!proj.join("node_modules").exists());
    assert!(!proj.join(".next/cache").exists());
    assert_eq!(fs::read(outside.join("keep.js")).unwrap(), b"keep\n");
    assert!(proj.join("package.json").exists());
    assert!(proj.join("package-lock.json").exists());
    assert!(proj.join("index.js").exists());
}

#[test]
fn node_modules_without_package_json_or_with_protected_content_is_blocked() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    // project with node_modules but no package.json -> blocked.
    let proj = root.join("orphan");
    fs::create_dir_all(proj.join("node_modules/pkg")).unwrap();
    fs::write(proj.join("node_modules/pkg/index.js"), "x").unwrap();
    // project with .env inside node_modules -> blocked by builtin protection.
    let proj2 = root.join("with-env");
    fs::create_dir_all(proj2.join("node_modules/pkg")).unwrap();
    fs::write(proj2.join("package.json"), "{}").unwrap();
    fs::write(proj2.join("node_modules/pkg/index.js"), "x").unwrap();
    fs::write(proj2.join("node_modules/.env"), "SECRET=1\n").unwrap();

    let snap = scan_root(&root);
    assert!(
        snap.asset_candidates
            .values()
            .filter(|a| a.kind == "node_modules")
            .all(|a| !a.cleanable),
        "both node_modules assets must be blocked"
    );
    assert!(proj2.join("node_modules/.env").exists());
}

#[test]
fn python_venv_and_pycache_cleanup_conservatively_checks_source() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let proj = root.join("pyapp");
    fs::create_dir_all(proj.join("__pycache__")).unwrap();
    fs::create_dir_all(proj.join("pkg/__pycache__")).unwrap();
    fs::create_dir_all(proj.join("onlypyc/__pycache__")).unwrap();
    fs::create_dir_all(proj.join(".venv/bin")).unwrap();
    fs::write(proj.join("pyproject.toml"), "[project]\nname=\"pyapp\"\n").unwrap();
    fs::write(proj.join("app.py"), "print('pyapp-ok')\n").unwrap();
    fs::write(proj.join("pkg/mod.py"), "x = 1\n").unwrap();
    fs::write(proj.join("__pycache__/app.cpython-39.pyc"), b"pyc").unwrap();
    fs::write(proj.join("pkg/__pycache__/mod.cpython-39.pyc"), b"pyc").unwrap();
    fs::write(
        proj.join("onlypyc/__pycache__/ghost.cpython-39.pyc"),
        b"pyc",
    )
    .unwrap();
    fs::write(proj.join(".venv/pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    fs::write(proj.join(".venv/bin/python"), "#!/bin/sh\n").unwrap();

    let snap = scan_root(&root);
    let venv = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "python_venv")
        .unwrap();
    assert!(venv.cleanable);
    assert!(venv.requires_reinstall);
    assert!(!venv.default_selected);

    let root_pyc = snap
        .asset_candidates
        .values()
        .filter(|a| a.kind == "python_cache" && a.path.ends_with("pyapp/__pycache__"))
        .collect::<Vec<_>>();
    assert_eq!(root_pyc.len(), 1);
    assert!(root_pyc[0].cleanable);
    let ghost = snap
        .asset_candidates
        .values()
        .filter(|a| a.path.contains("onlypyc/__pycache__"))
        .collect::<Vec<_>>();
    assert_eq!(ghost.len(), 1);
    assert!(
        !ghost[0].cleanable,
        "bytecode-only program must be protected"
    );
    assert!(proj
        .join("onlypyc/__pycache__/ghost.cpython-39.pyc")
        .exists());

    let selected = vec![venv.id.clone(), root_pyc[0].id.clone()];
    let report = plan_and_execute(&snap, &selected, &root, None);
    assert_eq!(report.status, PlanState::Completed, "{report:?}");
    assert!(!proj.join(".venv").exists());
    assert!(!proj.join("__pycache__").exists());
    assert!(proj.join("pyproject.toml").exists());
    assert!(proj.join("app.py").exists());
    assert!(proj
        .join("onlypyc/__pycache__/ghost.cpython-39.pyc")
        .exists());
}

#[test]
fn go_build_cache_cleanup_uses_isolated_gocache_and_rebuilds() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let proj = root.join("goapp");
    fs::create_dir_all(&proj).unwrap();
    fs::write(
        proj.join("go.mod"),
        "module example.invalid/goapp\n\ngo 1.22\n",
    )
    .unwrap();
    fs::write(
        proj.join("main.go"),
        "package main\nimport \"fmt\"\nfunc main(){ fmt.Println(\"goapp-ok\") }\n",
    )
    .unwrap();
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let gocache = home.join("Library/Caches/go-build");
    let gomod = home.join("go/pkg/mod");
    let gopath = home.join("go");
    fs::create_dir_all(&gocache).unwrap();

    let path_env = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_string());
    let raw_env: Vec<(std::ffi::OsString, std::ffi::OsString)> = vec![
        ("PATH".into(), path_env.clone().into()),
        ("HOME".into(), home.clone().into_os_string()),
        ("GOCACHE".into(), gocache.clone().into_os_string()),
        ("GOMODCACHE".into(), gomod.clone().into_os_string()),
        ("GOPATH".into(), gopath.clone().into_os_string()),
    ];
    let run = |args: &[&str]| {
        Command::new("go")
            .args(args)
            .current_dir(&proj)
            .env_clear()
            .env("PATH", &path_env)
            .env("HOME", &home)
            .env("GOCACHE", &gocache)
            .env("GOMODCACHE", &gomod)
            .env("GOPATH", &gopath)
            .env("GOTOOLCHAIN", "local")
            .output()
            .unwrap()
    };
    assert!(run(&["build", "./..."]).status.success());
    assert!(run(&["test", "./..."]).status.success());
    let before_bytes = muxlayer_cleanup::accounting::summarize_dir(&gocache, &|_| false)
        .size
        .allocated_bytes;
    assert!(before_bytes > 0, "go build cache populated");

    let env = resolve_global_cache_env(&raw_env, &|| false);
    assert_eq!(
        std::fs::canonicalize(env.go_cache.as_ref().unwrap()).unwrap(),
        std::fs::canonicalize(&gocache).unwrap()
    );
    let (infos, assets) = scan_global_caches(&env, &ProtectionPolicy::default(), 7, now_ms());
    let go_info = infos.iter().find(|i| i.name == "Go Build Cache").unwrap();
    assert!(go_info.cleanable, "{go_info:?}");
    assert!(
        infos
            .iter()
            .find(|i| i.name == "Go Module Cache")
            .map(|i| !i.cleanable)
            .unwrap_or(false)
            || infos
                .iter()
                .all(|i| i.ecosystem != "go" || i.name != "Go Module Cache")
    );
    let candidate = assets
        .iter()
        .find(|a| a.command_action.as_deref() == Some("go_clean_cache"))
        .unwrap();

    // Build a scan snapshot carrying this global asset.
    let mut snap = scan_root(&root);
    snap.asset_candidates
        .insert(candidate.id.clone(), candidate.clone());
    let report = plan_and_execute(
        &snap,
        std::slice::from_ref(&candidate.id),
        &root,
        Some(&env),
    );
    assert_eq!(report.status, PlanState::Completed, "{report:?}");
    let after_bytes = muxlayer_cleanup::accounting::summarize_dir(&gocache, &|_| false)
        .size
        .allocated_bytes;
    assert!(
        after_bytes < before_bytes,
        "go cache must shrink: {before_bytes} -> {after_bytes}"
    );
    assert!(run(&["build", "./..."]).status.success());
    let out = run(&["run", "."]);
    assert!(String::from_utf8_lossy(&out.stdout).contains("goapp-ok"));

    // Forged command path mismatch is skipped.
    let mut forged = candidate.clone();
    forged.command_cache_path = Some(root.join("not-the-cache").to_string_lossy().to_string());
    let mut snap2 = snap.clone();
    snap2.asset_candidates.insert(forged.id.clone(), forged);
    let policy = ProtectionPolicy::default();
    let roots = vec![root.clone()];
    let live = muxlayer_cleanup::rustmod::cargo_version().unwrap_or_default();
    let allowed = muxlayer_cleanup::ecosystem::allowlisted_global_tree_paths(&env);
    let err = create_plan(&CreatePlanInput {
        plan_id: "forged",
        scan_id: &snap2.scan_id,
        generation: snap2.generation,
        confirm_token: "tok",
        selected_ids: &[snap2
            .asset_candidates
            .values()
            .find(|a| a.command_action.as_deref() == Some("go_clean_cache"))
            .unwrap()
            .id
            .clone()],
        candidates: &snap2.candidates,
        asset_candidates: &snap2.asset_candidates,
        worktrees: &snap2.worktrees,
        policy: &policy,
        authorized_roots: &roots,
        now_ms: now_ms(),
        ttl_ms: 60_000,
        cargo_verified: true,
        live_cargo_version: &live,
        allowed_global_trees: &allowed,
        live_global_env: Some(&env),
    })
    .unwrap_err();
    assert_eq!(err.code, "DIR_CHANGED", "{err:?}");
}

#[test]
fn pnpm_store_prune_isolated_and_readonly_caches_never_cleanable() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let path_env = std::env::var("PATH").unwrap_or_else(|_| "/usr/bin:/bin".to_string());
    let raw_env: Vec<(std::ffi::OsString, std::ffi::OsString)> = vec![
        ("PATH".into(), path_env.clone().into()),
        ("HOME".into(), home.clone().into_os_string()),
        ("XDG_DATA_HOME".into(), root.join("data").into_os_string()),
        ("XDG_CACHE_HOME".into(), root.join("cache").into_os_string()),
        ("XDG_STATE_HOME".into(), root.join("state").into_os_string()),
    ];
    let env = resolve_global_cache_env(&raw_env, &|| false);
    if env.pnpm_version.is_none() {
        // Isolated HOME has no corepack cache and the test sandbox has no
        // network. Keep the gate visible as an explicit environment skip
        // instead of pretending pnpm was validated.
        eprintln!(
            "skip: pnpm cannot resolve in isolated offline HOME (corepack cache missing); \
             official-command pnpm validation requires a pre-seeded corepack cache"
        );
        return;
    }
    let store = env.pnpm_store.clone().expect("store path");
    assert!(
        store.starts_with(&root),
        "isolated store must stay inside temp root"
    );
    fs::create_dir_all(&store).unwrap();

    let (infos, assets) = scan_global_caches(&env, &ProtectionPolicy::default(), 7, now_ms());
    // Cargo/npm/yarn are never cleanable read-only entries.
    for info in &infos {
        if matches!(info.ecosystem.as_str(), "rust" | "npm" | "yarn") {
            assert!(!info.cleanable, "read-only cache was cleanable: {info:?}");
            assert!(info.candidate_id.is_none());
        }
    }
    let pnpm_asset = assets
        .iter()
        .find(|a| a.command_action.as_deref() == Some("pnpm_store_prune"))
        .expect("pnpm prune candidate");
    let mut snap = scan_root(&root);
    snap.asset_candidates
        .insert(pnpm_asset.id.clone(), pnpm_asset.clone());
    let report = plan_and_execute(
        &snap,
        std::slice::from_ref(&pnpm_asset.id),
        &root,
        Some(&env),
    );
    assert_eq!(report.status, PlanState::Completed, "{report:?}");
}

#[test]
fn electron_cache_symlink_is_never_resolved_or_allowlisted() {
    let tmp = TempDir::new().unwrap();
    let home = tmp.path().join("home");
    let victim = tmp.path().join("Documents");
    fs::create_dir_all(home.join("Library/Caches")).unwrap();
    fs::create_dir_all(&victim).unwrap();
    fs::write(victim.join("important.txt"), b"keep me").unwrap();
    symlink(&victim, home.join("Library/Caches/electron")).unwrap();
    let path_env = std::env::var("PATH").unwrap_or("/usr/bin:/bin".into());
    let raw_env: Vec<(std::ffi::OsString, std::ffi::OsString)> = vec![
        ("HOME".into(), home.clone().into_os_string()),
        ("PATH".into(), std::ffi::OsString::from(path_env)),
    ];
    let env = resolve_global_cache_env(&raw_env, &|| false);
    assert!(
        env.electron_cache.is_none(),
        "symlinked Electron cache leaf must be rejected"
    );
    assert!(
        muxlayer_cleanup::ecosystem::allowlisted_global_tree_paths(&env).is_empty(),
        "symlink target must never enter the allowlist"
    );
    let (_, assets) = scan_global_caches(&env, &ProtectionPolicy::default(), 7, now_ms());
    assert!(
        !assets.iter().any(|a| a.kind == "electron_cache"),
        "victim directory was offered as Electron cache"
    );
    assert_eq!(fs::read(victim.join("important.txt")).unwrap(), b"keep me");
}

#[test]
fn protected_global_command_cache_is_not_cleanable_or_plannable() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let gocache = root.join("go-build");
    fs::create_dir_all(&gocache).unwrap();
    fs::write(gocache.join("entry"), vec![1u8; 4096]).unwrap();
    let env = GlobalCacheEnv {
        home: root.clone(),
        go_version: Some("go version test".into()),
        go_cache: Some(gocache.clone()),
        ..Default::default()
    };
    let rule = muxlayer_cleanup::types::ProtectionRule {
        id: "p-go".into(),
        kind: "path".into(),
        value: gocache.to_string_lossy().to_string(),
        note: None,
    };
    let policy = ProtectionPolicy::new(&[rule], &[]);
    let (infos, assets) = scan_global_caches(&env, &policy, 7, now_ms());
    assert!(
        !assets
            .iter()
            .any(|a| a.command_action.as_deref() == Some("go_clean_cache") && a.cleanable),
        "protected Go cache was cleanable"
    );
    assert!(
        !infos
            .iter()
            .any(|i| i.name == "Go Build Cache" && i.cleanable),
        "protected Go cache info was cleanable"
    );
    assert_eq!(fs::read(gocache.join("entry")).unwrap().len(), 4096);
}

#[test]
fn git_tracked_node_modules_is_not_cleanable_and_zero_reclaimable_when_blocked() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let tracked = root.join("tracked");
    fs::create_dir_all(tracked.join("node_modules/pkg")).unwrap();
    fs::write(tracked.join("package.json"), "{\"name\":\"tracked\"}\n").unwrap();
    fs::write(tracked.join("node_modules/pkg/index.js"), b"manual vendored").unwrap();
    let git = |args: &[&str]| {
        let out = Command::new("git")
            .args(args)
            .current_dir(&tracked)
            .output()
            .unwrap();
        assert!(out.status.success(), "git {args:?} failed: {}", String::from_utf8_lossy(&out.stderr));
    };
    git(&["init", "-q"]);
    git(&["add", "-f", "package.json", "node_modules/pkg/index.js"]);

    let untracked = root.join("untracked");
    fs::create_dir_all(untracked.join("node_modules/pkg")).unwrap();
    fs::write(untracked.join("package.json"), "{\"name\":\"untracked\"}\n").unwrap();
    fs::write(untracked.join("node_modules/pkg/index.js"), vec![b'x'; 4096]).unwrap();

    let snap = scan_root(&root);
    let tracked_nm = tracked.join("node_modules");
    let blocked = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "node_modules" && Path::new(&a.path) == tracked_nm)
        .expect("tracked node_modules asset");
    assert!(!blocked.cleanable, "git tracked node_modules must be protected");
    assert!(
        blocked.reasons.iter().any(|r| r.contains("Git 跟踪")),
        "blocked reason should explain git tracking: {:?}",
        blocked.reasons
    );
    assert_eq!(
        blocked.reclaimable_bytes, 0,
        "blocked asset must not report positive reclaimable bytes"
    );
    assert!(blocked.allocated_bytes > 0, "allocated bytes are still measured");

    let untracked_nm = untracked.join("node_modules");
    let allowed = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "node_modules" && Path::new(&a.path) == untracked_nm)
        .expect("untracked node_modules asset");
    assert!(allowed.cleanable, "untracked node_modules remains cleanable");
    assert!(allowed.reclaimable_bytes > 0);
}

#[test]
fn git_tracked_node_modules_in_monorepo_deep_and_special_paths_is_protected() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let repo = root.join("repo 中文 空格");
    fs::create_dir_all(repo.join(".git")).unwrap();
    for rel in [
        "packages/web",
        "packages/nested/deep/child",
    ] {
        let dir = repo.join(rel);
        fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
        fs::write(dir.join("package.json"), format!("{{\"name\":\"{}\"}}\n", rel.replace('/', "-"))).unwrap();
        fs::write(dir.join("node_modules/pkg/index.js"), b"vendored tracked").unwrap();
    }
    let git = |args: &[&str], cwd: &Path| {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q"], &repo);
    git(
        &[
            "add",
            "-f",
            "packages/web/package.json",
            "packages/web/node_modules/pkg/index.js",
            "packages/nested/deep/child/package.json",
            "packages/nested/deep/child/node_modules/pkg/index.js",
        ],
        &repo,
    );

    // Plain untracked sibling inside the same monorepo must stay cleanable.
    let clean = repo.join("packages/clean");
    fs::create_dir_all(clean.join("node_modules/pkg")).unwrap();
    fs::write(clean.join("package.json"), "{\"name\":\"clean\"}\n").unwrap();
    fs::write(clean.join("node_modules/pkg/index.js"), vec![b'x'; 4096]).unwrap();

    let snap = scan_root(&repo);
    for rel in ["packages/web", "packages/nested/deep/child"] {
        let nm = repo.join(rel).join("node_modules");
        let asset = snap
            .asset_candidates
            .values()
            .find(|a| a.kind == "node_modules" && Path::new(&a.path) == nm)
            .unwrap_or_else(|| panic!("asset for {}", nm.display()));
        assert!(!asset.cleanable, "{} must be protected (tracked)", nm.display());
        assert_eq!(asset.reclaimable_bytes, 0);
    }
    let clean_nm = clean.join("node_modules");
    let asset = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "node_modules" && Path::new(&a.path) == clean_nm)
        .expect("untracked package asset");
    assert!(asset.cleanable, "untracked package node_modules stays cleanable");
}

#[test]
fn git_tracked_node_modules_worktree_and_post_scan_tracking_is_rejected() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let repo = root.join("origin-repo");
    fs::create_dir_all(repo.join("src")).unwrap();
    fs::write(repo.join("README.md"), "base\n").unwrap();
    let git = |args: &[&str], cwd: &Path| {
        let out = Command::new("git")
            .args(args)
            .current_dir(cwd)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q"], &repo);
    git(&["add", "README.md"], &repo);
    git(
        &["-c", "user.name=t", "-c", "user.email=t@example.invalid", "commit", "-q", "-m", "base"],
        &repo,
    );
    let wt = root.join("linked-wt");
    git(
        &["worktree", "add", "-q", "-b", "feature", wt.to_str().unwrap()],
        &repo,
    );
    // `.git` in a linked worktree is a file (gitdir pointer), not a directory.
    assert!(wt.join(".git").is_file());
    fs::create_dir_all(wt.join("node_modules/pkg")).unwrap();
    fs::write(wt.join("package.json"), "{\"name\":\"wt\"}\n").unwrap();
    fs::write(wt.join("node_modules/pkg/index.js"), b"tracked in worktree").unwrap();
    git(
        &["add", "-f", "package.json", "node_modules/pkg/index.js"],
        &wt,
    );
    let snap = scan_root(&wt);
    let nm = wt.join("node_modules");
    let asset = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "node_modules" && Path::new(&a.path) == nm)
        .expect("worktree node_modules asset");
    assert!(!asset.cleanable, "tracked worktree node_modules must be protected");
    drop(snap);

    // Scan first while untracked, then track a file before planning: plan
    // revalidation must reject the stale candidate.
    let late = root.join("late-track");
    fs::create_dir_all(late.join("node_modules/pkg")).unwrap();
    fs::write(late.join("package.json"), "{\"name\":\"late\"}\n").unwrap();
    fs::write(late.join("node_modules/pkg/index.js"), vec![b'y'; 4096]).unwrap();
    let snap = scan_root(&late);
    let late_nm = late.join("node_modules");
    let asset_id = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "node_modules" && Path::new(&a.path) == late_nm)
        .expect("late asset")
        .id
        .clone();
    git(&["init", "-q"], &late);
    git(&["add", "-f", "package.json", "node_modules/pkg/index.js"], &late);
    let policy = ProtectionPolicy::default();
    let allowed = muxlayer_cleanup::ecosystem::allowlisted_global_tree_paths(&GlobalCacheEnv::default());
    let live = muxlayer_cleanup::rustmod::cargo_version().unwrap_or_default();
    let err = create_plan(&CreatePlanInput {
        plan_id: "late-track-plan",
        scan_id: &snap.scan_id,
        generation: snap.generation,
        confirm_token: "tok",
        selected_ids: &[asset_id],
        candidates: &snap.candidates,
        asset_candidates: &snap.asset_candidates,
        worktrees: &snap.worktrees,
        policy: &policy,
        authorized_roots: &[late.clone()],
        now_ms: now_ms(),
        ttl_ms: 60_000,
        cargo_verified: true,
        live_cargo_version: &live,
        allowed_global_trees: &allowed,
        live_global_env: None,
    })
    .unwrap_err();
    assert_eq!(err.code, "PROTECTED", "{err:?}");
}
