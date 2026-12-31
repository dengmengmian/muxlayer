//! R2.1-A scan side-effect negative controls.
//!
//! These tests verify the real probe boundary rather than mocking it: real
//! `cargo`/`rustup`/`git`/tool binaries are invoked with the hardened
//! environment, while fixtures contain spy hooks/build scripts that would
//! leave marker files if they ever ran.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fs;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use muxlayer_cleanup::ecosystem::resolve_global_cache_env;
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::rustmod::{
    probe_project, probe_project_with_env, sanitized_env, sanitized_env_from,
};
use muxlayer_cleanup::scan::{scan, ScanOptions};
use muxlayer_cleanup::worktree::discover_worktrees;
use tempfile::TempDir;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

#[derive(Debug, PartialEq, Eq)]
struct TreeState {
    entries: BTreeMap<String, (String, u64, i64, u64, u64)>,
}

fn snapshot_tree(root: &Path) -> TreeState {
    let mut entries = BTreeMap::new();
    for entry in walkdir::WalkDir::new(root)
        .follow_links(false)
        .sort_by_file_name()
    {
        let entry = entry.unwrap();
        if entry.path() == root {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(root)
            .unwrap()
            .to_string_lossy()
            .to_string();
        let meta = fs::symlink_metadata(entry.path()).unwrap();
        let kind = if meta.file_type().is_symlink() {
            "symlink".to_string()
        } else if meta.is_dir() {
            "dir".to_string()
        } else {
            format!(
                "file:{:08x}",
                fnv1a(&fs::read(entry.path()).unwrap_or_default())
            )
        };
        entries.insert(
            rel,
            (
                kind,
                meta.len(),
                meta.mtime().saturating_mul(1_000_000_000) + meta.mtime_nsec(),
                meta.ino(),
                meta.permissions().mode() as u64,
            ),
        );
    }
    TreeState { entries }
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn dir_is_empty(path: &Path) -> bool {
    fs::read_dir(path)
        .map(|mut it| it.next().is_none())
        .unwrap_or(true)
}

fn rustup_toolchains() -> Option<Vec<String>> {
    let home = std::env::var_os("RUSTUP_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".rustup")))?;
    let dir = home.join("toolchains");
    let mut names: Vec<String> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    names.sort();
    Some(names)
}

fn write_script(path: &Path, body: &str) {
    fs::write(path, body).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
}

fn make_rust_fixture(dir: &Path, toolchain_channel: Option<&str>, with_build_spy: bool) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::create_dir_all(dir.join(".cargo")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
    if let Some(channel) = toolchain_channel {
        fs::write(
            dir.join("rust-toolchain.toml"),
            format!("[toolchain]\nchannel = \"{channel}\"\n"),
        )
        .unwrap();
    }
    if with_build_spy {
        fs::write(
            dir.join("build.rs"),
            "fn main() { std::fs::write(\"BUILD_SCRIPT_RAN\", \"x\").unwrap(); }\n",
        )
        .unwrap();
    }
    // A project-local rustc wrapper and alias must never be executed by metadata.
    let spy = dir.join("rustc-spy.sh");
    write_script(
        &spy,
        "#!/bin/sh\ntouch \"$(dirname \"$0\")/RUSTC_WRAPPER_RAN\"\nexec \"$@\"\n",
    );
    fs::write(
        dir.join(".cargo/config.toml"),
        format!(
            "[build]\nrustc-wrapper = \"{}\"\n\n[alias]\nspy = \"run --bin never\"\n",
            spy.display()
        ),
    )
    .unwrap();
}

fn make_git_repo_with_fsmonitor(dir: &Path, marker: &Path) {
    fs::create_dir_all(dir).unwrap();
    let status = std::process::Command::new("/usr/bin/git")
        .args(["init", "-q"])
        .current_dir(dir)
        .status()
        .unwrap();
    assert!(status.success());
    std::process::Command::new("/usr/bin/git")
        .args(["config", "user.email", "test@example.com"])
        .current_dir(dir)
        .status()
        .unwrap();
    std::process::Command::new("/usr/bin/git")
        .args(["config", "user.name", "test"])
        .current_dir(dir)
        .status()
        .unwrap();
    let spy = dir.join("fsmonitor-spy.sh");
    write_script(
        &spy,
        &format!("#!/bin/sh\ntouch \"{}\"\nprintf '\\n'\n", marker.display()),
    );
    std::process::Command::new("/usr/bin/git")
        .args(["config", "core.fsmonitor", spy.to_str().unwrap()])
        .current_dir(dir)
        .status()
        .unwrap();
    std::process::Command::new("/usr/bin/git")
        .args(["config", "core.untrackedCache", "true"])
        .current_dir(dir)
        .status()
        .unwrap();
    fs::write(dir.join("README.md"), "hello\n").unwrap();
    fs::write(dir.join(".gitignore"), ".env\n*.log\n").unwrap();
    std::process::Command::new("/usr/bin/git")
        .args(["add", "README.md", ".gitignore"])
        .current_dir(dir)
        .status()
        .unwrap();
    std::process::Command::new("/usr/bin/git")
        .args(["commit", "-q", "-m", "init"])
        .current_dir(dir)
        .status()
        .unwrap();
    // Setup commands (add/commit) may themselves refresh the index through the
    // configured hook; clear the marker so the probe starts from a clean state.
    let _ = fs::remove_file(marker);
}

#[test]
fn sanitized_cargo_env_pins_toolchain_and_disables_install_and_network() {
    if rustup_toolchains().is_none() {
        eprintln!("skip: rustup not installed in this environment");
        return;
    }
    let env: BTreeMap<String, String> = sanitized_env()
        .into_iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().to_string(),
                v.to_string_lossy().to_string(),
            )
        })
        .collect();
    assert_eq!(
        env.get("RUSTUP_AUTO_INSTALL").map(String::as_str),
        Some("0")
    );
    assert_eq!(
        env.get("RUSTUP_NO_UPDATE_CHECK").map(String::as_str),
        Some("1")
    );
    assert_eq!(
        env.get("CARGO_NET_OFFLINE").map(String::as_str),
        Some("true")
    );
    assert!(
        env.get("RUSTUP_TOOLCHAIN")
            .map(|v| !v.is_empty())
            .unwrap_or(false),
        "active toolchain must be pinned so project files cannot switch/install toolchains"
    );
    // Inherited overrides must never leak in.
    for key in [
        "CARGO_TARGET_DIR",
        "CARGO_BUILD_BUILD_DIR",
        "CARGO_BUILD_RUSTC_WRAPPER",
        "CARGO_BUILD_TARGET",
        "RUSTC",
        "RUSTC_WRAPPER",
    ] {
        assert!(!env.contains_key(key), "unexpected inherited env {key}");
    }
}

#[test]
fn probe_with_missing_toolchain_home_fails_closed_without_writing() {
    if rustup_toolchains().is_none() {
        eprintln!("skip: rustup not installed in this environment");
        return;
    }
    let real = sanitized_env();
    let pinned = real
        .iter()
        .find(|(k, _)| k == "RUSTUP_TOOLCHAIN")
        .map(|(_, v)| v.to_string_lossy().to_string())
        .expect("rustup active toolchain");
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let proj = root.join("proj");
    make_rust_fixture(&proj, Some("9.9.9-nonexistent"), true);
    let home = root.join("home");
    let cargo_home = root.join("cargo-home");
    let rustup_home = root.join("rustup-home");
    for d in [&home, &cargo_home, &rustup_home] {
        fs::create_dir_all(d).unwrap();
    }
    let before = snapshot_tree(&proj);
    let env = sanitized_env_from(
        |key| match key {
            "HOME" => Some(OsString::from(home.as_os_str())),
            "CARGO_HOME" => Some(OsString::from(cargo_home.as_os_str())),
            "RUSTUP_HOME" => Some(OsString::from(rustup_home.as_os_str())),
            _ => std::env::var_os(key),
        },
        Some(pinned),
    );
    let base = probe_project_with_env(&proj, &proj.join("Cargo.toml"), &env, None);
    assert!(
        base.error.is_some(),
        "missing toolchain home must fail closed"
    );
    assert!(dir_is_empty(&rustup_home), "rustup home was written");
    assert!(dir_is_empty(&cargo_home), "cargo home was written");
    assert!(dir_is_empty(&home), "HOME was written");
    assert_eq!(before, snapshot_tree(&proj));
}

#[test]
fn probe_of_missing_project_toolchain_channel_never_installs_or_mutates() {
    if rustup_toolchains().is_none() {
        eprintln!("skip: rustup not installed in this environment");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let proj = root.join("proj");
    make_rust_fixture(&proj, Some("9.9.9-nonexistent"), true);
    let before = snapshot_tree(&proj);
    let tools_before = rustup_toolchains().unwrap();
    let base = probe_project(&proj, &proj.join("Cargo.toml"));
    // The probe is pinned to the active toolchain and still analyses the
    // manifest read-only; it must never follow the project channel.
    assert!(
        base.error.is_none(),
        "pinned probe should succeed: {:?}",
        base.error
    );
    assert!(base.toolchain_pinned);
    assert_eq!(before, snapshot_tree(&proj), "project tree was mutated");
    assert!(!proj.join("Cargo.lock").exists());
    assert!(!proj.join("target").exists());
    assert!(!proj.join("BUILD_SCRIPT_RAN").exists());
    assert!(!proj.join("RUSTC_WRAPPER_RAN").exists());
    let tools_after = rustup_toolchains().unwrap();
    assert_eq!(tools_before, tools_after, "toolchain list changed");
    assert!(tools_after.iter().all(|t| !t.contains("9.9.9")));
}

#[test]
fn git_probe_disables_fsmonitor_and_optional_locks() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let repo = root.join("repo");
    let marker = root.join("FSMONITOR_RAN");
    make_git_repo_with_fsmonitor(&repo, &marker);
    assert!(!marker.exists());
    let index_path = repo.join(".git/index");
    let index_before = fs::read(&index_path).unwrap();
    let index_mtime_before = fs::metadata(&index_path).unwrap().mtime_nsec();
    let before = snapshot_tree(&repo);

    let policy = ProtectionPolicy::default();
    let mut errors = Vec::new();
    let repos = discover_worktrees(
        std::slice::from_ref(&repo),
        std::slice::from_ref(&root),
        &policy,
        &[],
        &|| false,
        &mut errors,
    );
    assert_eq!(repos.len(), 1);
    assert_eq!(repos[0].worktrees.len(), 1);
    assert!(
        !marker.exists(),
        "fsmonitor hook ran during read-only probe"
    );
    assert_eq!(fs::read(&index_path).unwrap(), index_before);
    assert_eq!(
        fs::metadata(&index_path).unwrap().mtime_nsec(),
        index_mtime_before
    );
    assert_eq!(before, snapshot_tree(&repo), "git probe mutated repo");

    // Positive control: a plain `git status` does execute the configured hook,
    // proving the test would catch an unhardened invocation.
    let _ = std::process::Command::new("/usr/bin/git")
        .args(["status", "--porcelain"])
        .current_dir(&repo)
        .output();
    assert!(
        marker.exists(),
        "control failed: configured fsmonitor hook is not active in this git version"
    );
}

#[test]
fn tool_probes_use_isolated_python_and_hardened_manager_env() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let bin = root.join("bin");
    let home = root.join("home");
    fs::create_dir_all(&bin).unwrap();
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(home.join("Library/pnpm/store/v10")).unwrap();
    let log = home.join("spy.log");
    let write_logged = "LOG=\"$HOME/spy.log\"\n{ echo \"CMD $(basename \"$0\") $*\"; for v in GOTOOLCHAIN GOTELEMETRY RUSTUP_AUTO_INSTALL RUSTUP_NO_UPDATE_CHECK RUSTUP_TOOLCHAIN COREPACK_ENABLE_NETWORK COREPACK_ENABLE_DOWNLOAD_PROMPT npm_config_update_notifier npm_config_manage_package_manager_versions NO_UPDATE_NOTIFIER YARN_ENABLE_NETWORK YARN_ENABLE_TELEMETRY UV_OFFLINE PYTHONSAFEPATH PYTHONPATH PIP_DISABLE_PIP_VERSION_CHECK; do eval \"val=\\$$v\"; echo \"ENV $v=$val\"; done; } >> \"$LOG\"\n";
    write_script(
        &bin.join("cargo"),
        &format!("#!/bin/sh\n{write_logged}echo 'cargo 1.95.0 (test)'\n"),
    );
    write_script(
        &bin.join("npm"),
        &format!("#!/bin/sh\n{write_logged}echo '11.0.0'\n"),
    );
    write_script(
        &bin.join("pnpm"),
        &format!(
            "#!/bin/sh\n{write_logged}if [ \"$1\" = store ]; then echo \"$HOME/Library/pnpm/store/v10\"; else echo '10.0.0'; fi\n"
        ),
    );
    write_script(
        &bin.join("yarn"),
        &format!("#!/bin/sh\n{write_logged}echo '1.22.0'\n"),
    );
    write_script(
        &bin.join("go"),
        &format!(
            "#!/bin/sh\n{write_logged}if [ \"$1\" = version ]; then echo 'go version go1.26.0 darwin/arm64'; else printf '%s\\n' \"$HOME/gocache\" \"$HOME/gomodcache\" \"$HOME/go\"; fi\n"
        ),
    );
    write_script(
        &bin.join("python3"),
        &format!("#!/bin/sh\n{write_logged}echo 'pip 21.2.4 from /x (python 3.9)'\n"),
    );
    write_script(
        &bin.join("uv"),
        &format!(
            "#!/bin/sh\n{write_logged}if [ \"$1\" = cache ]; then echo \"$HOME/uv-cache\"; else echo 'uv 0.5.0'; fi\n"
        ),
    );
    let raw_env: Vec<(OsString, OsString)> = vec![
        (OsString::from("HOME"), OsString::from(home.as_os_str())),
        (
            OsString::from("PATH"),
            OsString::from(format!("{}:/usr/bin:/bin", bin.display())),
        ),
        (
            OsString::from("PYTHONPATH"),
            OsString::from("/tmp/should-not-leak"),
        ),
        (
            OsString::from("RUSTUP_TOOLCHAIN"),
            OsString::from("1.95.0-aarch64-apple-darwin"),
        ),
    ];
    let resolved = resolve_global_cache_env(&raw_env, &|| false);
    assert_eq!(
        resolved.pnpm_store.as_deref(),
        Some(home.join("Library/pnpm/store/v10").as_path())
    );
    assert!(resolved.pip_version.is_some());
    assert!(resolved.go_version.is_some());
    let text = fs::read_to_string(&log).unwrap();
    // Every line is "CMD ..." or "ENV key=value"
    let mut cmd_lines = Vec::new();
    let mut env = BTreeMap::new();
    for line in text.lines() {
        if let Some(rest) = line.strip_prefix("CMD ") {
            cmd_lines.push(rest.to_string());
        } else if let Some(rest) = line.strip_prefix("ENV ") {
            if let Some((k, v)) = rest.split_once('=') {
                env.entry(k.to_string()).or_insert_with(|| v.to_string());
            }
        }
    }
    assert!(!cmd_lines.is_empty());
    for line in &cmd_lines {
        assert!(
            !line.starts_with("python3 -m "),
            "python probe must run isolated: {line}"
        );
        assert!(
            line.starts_with("python3 -I -m ") || !line.starts_with("python3"),
            "python probe missing -I: {line}"
        );
    }
    assert!(env.get("RUSTUP_AUTO_INSTALL").map(String::as_str) == Some("0"));
    assert_eq!(
        env.get("RUSTUP_TOOLCHAIN").map(String::as_str),
        Some("1.95.0-aarch64-apple-darwin")
    );
    assert_eq!(env.get("GOTOOLCHAIN").map(String::as_str), Some("local"));
    assert_eq!(env.get("GOTELEMETRY").map(String::as_str), Some("off"));
    assert_eq!(
        env.get("COREPACK_ENABLE_NETWORK").map(String::as_str),
        Some("0")
    );
    assert_eq!(
        env.get("npm_config_update_notifier").map(String::as_str),
        Some("false")
    );
    assert_eq!(
        env.get("npm_config_manage_package_manager_versions")
            .map(String::as_str),
        Some("false")
    );
    assert_eq!(env.get("NODE_OPTIONS"), None);
    assert!(
        env.get("PYTHONPATH").unwrap_or(&String::new()).is_empty(),
        "PYTHONPATH leaked"
    );
}

#[test]
fn full_scan_leaves_untrusted_projects_and_toolchain_state_unchanged() {
    if rustup_toolchains().is_none() {
        eprintln!("skip: rustup not installed in this environment");
        return;
    }
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let scan_root = root.join("dev");
    fs::create_dir_all(&scan_root).unwrap();

    // Rust project with a missing rust-toolchain channel, build script spy,
    // rustc wrapper spy and project cargo config.
    let rust_proj = scan_root.join("rust-proj");
    make_rust_fixture(&rust_proj, Some("9.9.9-nonexistent"), true);

    // Git repo with fsmonitor hook spy and ignored secret/unknown files.
    let repo = scan_root.join("repo");
    let fs_marker = root.join("FSMONITOR_RAN");
    make_git_repo_with_fsmonitor(&repo, &fs_marker);
    fs::write(repo.join(".env"), "SECRET=1\n").unwrap();
    fs::write(repo.join("notes.log"), "unknown ignored\n").unwrap();

    // Node project with install script and node_modules.
    let node_proj = scan_root.join("node-proj");
    fs::create_dir_all(node_proj.join("node_modules/pkg")).unwrap();
    fs::write(
        node_proj.join("package.json"),
        "{\"name\":\"n\",\"version\":\"1.0.0\",\"scripts\":{\"preinstall\":\"touch NODE_SCRIPT_RAN\"}}\n",
    )
    .unwrap();
    fs::write(node_proj.join("package-lock.json"), "{}\n").unwrap();
    fs::write(
        node_proj.join("node_modules/pkg/index.js"),
        "module.exports=1\n",
    )
    .unwrap();

    // Python project with venv containing a spy interpreter & sitecustomize.
    let py_proj = scan_root.join("py-proj");
    fs::create_dir_all(py_proj.join(".venv/bin")).unwrap();
    fs::create_dir_all(py_proj.join(".venv/lib/python3.9/site-packages")).unwrap();
    fs::write(py_proj.join("requirements.txt"), "requests\n").unwrap();
    fs::write(py_proj.join(".venv/pyvenv.cfg"), "home = /usr/bin\n").unwrap();
    write_script(
        &py_proj.join(".venv/bin/python"),
        &format!(
            "#!/bin/sh\ntouch \"{}\"\n",
            root.join("VENV_PYTHON_RAN").display()
        ),
    );
    fs::write(
        py_proj.join(".venv/lib/python3.9/site-packages/sitecustomize.py"),
        format!(
            "open({:?}, 'w').write('x')\n",
            root.join("SITECUSTOMIZE_RAN").display()
        ),
    )
    .unwrap();

    // Go project requesting a newer toolchain.
    let go_proj = scan_root.join("go-proj");
    fs::create_dir_all(&go_proj).unwrap();
    fs::write(
        go_proj.join("go.mod"),
        "module example.com/x\n\ngo 1.99\ntoolchain go1.99.0\n",
    )
    .unwrap();
    fs::write(go_proj.join("main.go"), "package main\nfunc main(){}\n").unwrap();

    let before = snapshot_tree(&root);
    let tools_before = rustup_toolchains().unwrap();
    let options = ScanOptions {
        scan_id: "safety-scan".into(),
        generation: 1,
        roots: vec![scan_root.clone()],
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
    assert!(!snap.projects.is_empty());

    assert_eq!(
        before,
        snapshot_tree(&root),
        "scan mutated the scanned fixture tree (or executed a spy)"
    );
    for marker in [
        root.join("FSMONITOR_RAN"),
        root.join("VENV_PYTHON_RAN"),
        root.join("SITECUSTOMIZE_RAN"),
        rust_proj.join("BUILD_SCRIPT_RAN"),
        rust_proj.join("RUSTC_WRAPPER_RAN"),
        node_proj.join("NODE_SCRIPT_RAN"),
        rust_proj.join("Cargo.lock"),
        rust_proj.join("target"),
    ] {
        assert!(!marker.exists(), "marker was created: {}", marker.display());
    }
    let tools_after = rustup_toolchains().unwrap();
    assert_eq!(tools_before, tools_after, "scan changed rustup toolchains");
    assert!(tools_after.iter().all(|t| !t.contains("9.9.9")));
}

fn make_git_repo_with_filter_spy(dir: &Path, wt: &Path, marker: &Path) {
    fs::create_dir_all(dir).unwrap();
    let run_git = |cwd: &Path, args: &[&str]| {
        let out = std::process::Command::new("/usr/bin/git")
            .args(args)
            .current_dir(cwd)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    };
    run_git(dir, &["init", "-q", "-b", "main"]);
    run_git(dir, &["config", "user.email", "test@example.invalid"]);
    run_git(dir, &["config", "user.name", "test"]);
    let spy = dir.join("filter-spy.sh");
    write_script(
        &spy,
        &format!("#!/bin/sh\ntouch \"{}\"\ncat\n", marker.display()),
    );
    fs::write(dir.join(".gitattributes"), "*.dat filter=spy\n").unwrap();
    fs::write(dir.join("data.dat"), "hello\n").unwrap();
    fs::write(dir.join("README.md"), "readme\n").unwrap();
    run_git(dir, &["config", "filter.spy.clean", spy.to_str().unwrap()]);
    run_git(dir, &["config", "filter.spy.smudge", "cat"]);
    run_git(dir, &["config", "filter.spy.required", "true"]);
    run_git(dir, &["add", ".gitattributes", "data.dat", "README.md"]);
    run_git(dir, &["commit", "-q", "-m", "init"]);
    run_git(
        dir,
        &[
            "worktree",
            "add",
            "-q",
            "-b",
            "filter-branch",
            wt.to_str().unwrap(),
            "main",
        ],
    );
    let _ = fs::remove_file(marker);
    // Make a tracked file in the linked worktree stat-dirty across a second
    // boundary so a status refresh must run the clean filter.
    std::thread::sleep(std::time::Duration::from_millis(1100));
    fs::write(wt.join("data.dat"), "HELLO\n").unwrap();
}

#[test]
fn git_probe_disables_clean_filters_and_repo_owned_external_programs() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let repo = root.join("repo");
    let wt = root.join("wt-filter");
    let marker = root.join("FILTER_RAN");
    make_git_repo_with_filter_spy(&repo, &wt, &marker);
    assert!(!marker.exists());
    let policy = ProtectionPolicy::default();
    let mut errors = Vec::new();
    let repos = discover_worktrees(
        std::slice::from_ref(&repo),
        std::slice::from_ref(&root),
        &policy,
        &[],
        &|| false,
        &mut errors,
    );
    assert_eq!(repos.len(), 1);
    assert!(!marker.exists(), "local git clean filter ran during scan");

    // Positive control: a plain git status in the linked worktree triggers
    // the configured filter.
    let _ = std::process::Command::new("/usr/bin/git")
        .args(["status", "--porcelain"])
        .current_dir(&wt)
        .output();
    assert!(
        marker.exists(),
        "control failed: configured clean filter did not run"
    );
}
