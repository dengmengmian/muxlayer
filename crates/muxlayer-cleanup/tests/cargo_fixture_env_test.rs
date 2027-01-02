//! F1-04: Cargo test fixture environment isolation.
//!
//! Every real Cargo build in the cleanup test suite goes through the shared
//! `CargoFixtureEnvironment`, which must neutralise user wrappers, inherited
//! incremental/target/build-dir variables, and user Cargo config files while
//! preserving the real incremental-build semantics these tests rely on.

use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::Duration;

use tempfile::TempDir;

#[path = "common/cargo_fixture.rs"]
mod cargo_fixture;
use cargo_fixture::CargoFixtureEnvironment;

fn canonical(tmp: &TempDir) -> PathBuf {
    fs::canonicalize(tmp.path()).unwrap()
}

fn make_project(dir: &Path, name: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    )
    .unwrap();
    fs::write(dir.join("src/main.rs"), "fn main() { println!(\"ok\"); }\n").unwrap();
}

fn write_spy(path: &Path) -> PathBuf {
    let marker = path.parent().unwrap().join("WRAPPER_RAN");
    fs::write(
        path,
        format!(
            "#!/bin/sh\ntouch \"{}\"\nexec \"$@\"\n",
            marker.display()
        ),
    )
    .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    marker
}

#[test]
fn user_sccache_wrapper_and_incremental_overrides_are_neutralised() {
    let tmp = TempDir::new().unwrap();
    let root = canonical(&tmp);
    let proj = root.join("proj");
    make_project(&proj, "wrapper-neutralised");
    let spy = root.join("sccache-spy.sh");
    let marker = write_spy(&spy);
    // A user CARGO_HOME whose global config points at the spy wrapper, plus
    // shell variables that would otherwise disable incremental or redirect
    // the target directory. The fixture overrides all of them.
    let fake_user_cargo_home = root.join("user-cargo-home");
    fs::create_dir_all(&fake_user_cargo_home).unwrap();
    fs::write(
        fake_user_cargo_home.join("config.toml"),
        format!(
            "[build]\nrustc-wrapper = \"{}\"\nincremental = false\n",
            spy.display()
        ),
    )
    .unwrap();
    let user_target = root.join("user-target");
    let env = CargoFixtureEnvironment::new()
        .with_user_env("CARGO_HOME", fake_user_cargo_home.to_string_lossy())
        .with_user_env("RUSTC_WRAPPER", spy.to_string_lossy())
        .with_user_env("CARGO_BUILD_RUSTC_WRAPPER", spy.to_string_lossy())
        .with_user_env("CARGO_INCREMENTAL", "0")
        .with_user_env("CARGO_TARGET_DIR", user_target.to_string_lossy());
    let out = env.output(&proj, &["build"]);
    assert!(
        out.status.success(),
        "fixture build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!marker.exists(), "user rustc wrapper must never execute");
    assert!(
        !user_target.exists(),
        "inherited CARGO_TARGET_DIR must not redirect fixture builds"
    );
    assert!(proj.join("target/debug/incremental").is_dir());
    assert!(
        fs::read_dir(proj.join("target/debug/incremental"))
            .unwrap()
            .next()
            .is_some(),
        "incremental compilations must still be produced"
    );
}

#[test]
fn incremental_zero_and_one_both_build_with_real_semantics() {
    let tmp = TempDir::new().unwrap();
    let root = canonical(&tmp);
    let proj = root.join("proj");
    make_project(&proj, "inc-toggle");

    let env_off = CargoFixtureEnvironment::new()
        .with_incremental(false)
        .with_user_env("CARGO_INCREMENTAL", "1");
    let out = env_off.output(&proj, &["build"]);
    assert!(
        out.status.success(),
        "CARGO_INCREMENTAL=0 build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let off_sessions = count_incremental_sessions(&proj.join("target/debug/incremental"));
    assert_eq!(off_sessions, 0, "incremental=0 must not emit session dirs");

    fs::remove_dir_all(proj.join("target")).unwrap();
    let env_on = CargoFixtureEnvironment::new()
        .with_incremental(true)
        .with_user_env("CARGO_INCREMENTAL", "0");
    let out = env_on.output(&proj, &["build"]);
    assert!(
        out.status.success(),
        "CARGO_INCREMENTAL=1 build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(
        count_incremental_sessions(&proj.join("target/debug/incremental")) > 0,
        "incremental=1 must produce a real session directory"
    );
}

fn count_incremental_sessions(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| e.path().is_dir() && !e.file_name().to_string_lossy().starts_with('.'))
        .count()
}

#[test]
fn split_build_dir_and_project_wrapper_config_are_handled() {
    let tmp = TempDir::new().unwrap();
    let root = canonical(&tmp);
    let proj = root.join("split");
    make_project(&proj, "split-layout");
    let spy = root.join("project-wrapper-spy.sh");
    let marker = write_spy(&spy);
    fs::create_dir_all(proj.join(".cargo")).unwrap();
    fs::write(
        proj.join(".cargo/config.toml"),
        format!(
            "[build]\nbuild-dir = \"custom-build\"\ntarget-dir = \"custom-target\"\nrustc-wrapper = \"{}\"\n",
            spy.display()
        ),
    )
    .unwrap();
    let env = CargoFixtureEnvironment::new()
        .with_user_env("CARGO_BUILD_BUILD_DIR", "/nonexistent/build-dir")
        .with_user_env("CARGO_BUILD_TARGET_DIR", "/nonexistent/target-dir");
    let out = env.output(&proj, &["build"]);
    assert!(
        out.status.success(),
        "split build-dir build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(proj.join("custom-build/debug/incremental").is_dir());
    assert!(proj.join("custom-target/debug").is_dir());
    assert!(!Path::new("/nonexistent/build-dir").exists());
    assert!(
        !marker.exists(),
        "fixture-local wrapper must be disabled by isolation"
    );
}

#[test]
fn explicit_target_dir_is_isolated_per_fixture() {
    let tmp = TempDir::new().unwrap();
    let root = canonical(&tmp);
    let proj = root.join("proj");
    make_project(&proj, "explicit-target");
    let target = root.join("isolated-target");
    let env = CargoFixtureEnvironment::new().with_target_dir(&target);
    let out = env.output(&proj, &["build"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(target.join("debug").is_dir());
    assert!(!proj.join("target").exists());
}

#[test]
fn concurrent_fixtures_with_unicode_and_space_paths_all_succeed() {
    let tmp = TempDir::new().unwrap();
    let root = canonical(&tmp);
    let mut handles = Vec::new();
    let (tx, rx) = mpsc::channel();
    for i in 0..4 {
        let proj = root
            .join("中文 空格")
            .join(format!("项目 {i}"));
        make_project(&proj, &format!("fixture-{i}"));
        let tx = tx.clone();
        handles.push(thread::spawn(move || {
            let env = CargoFixtureEnvironment::new()
                .with_user_env("CARGO_INCREMENTAL", if i % 2 == 0 { "1" } else { "0" });
            let out = env.output(&proj, &["build"]);
            let ok = out.status.success();
            let msg = if ok {
                String::new()
            } else {
                String::from_utf8_lossy(&out.stderr).into_owned()
            };
            tx.send((i, ok, msg)).unwrap();
        }));
    }
    drop(tx);
    for h in handles {
        h.join().unwrap();
    }
    let mut seen = 0;
    while let Ok((i, ok, msg)) = rx.recv_timeout(Duration::from_secs(5)) {
        assert!(ok, "concurrent fixture {i} failed: {msg}");
        seen += 1;
    }
    assert_eq!(seen, 4);
    for i in 0..4 {
        let t = root.join("中文 空格").join(format!("项目 {i}")).join("target/debug");
        assert!(t.join("deps").is_dir(), "fixture {i} target missing");
    }
}
