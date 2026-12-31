//! T1/T2/T3 real Cargo verification against the actual implementation:
//! lock probing during `cargo build`, exclusive guard vs a concurrent build,
//! verified incremental structure and cleanup -> rebuild round trip.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use muxlayer_cleanup::fs_safety::{
    acquire_lock, delete_unit, probe_lock, unit_snapshot, LockState,
};
use muxlayer_cleanup::types::OutcomeStatus;
use tempfile::TempDir;

fn base(tmp: &TempDir) -> PathBuf {
    fs::canonicalize(tmp.path()).unwrap()
}

fn make_project(root: &Path, build_sleep_ms: u64) {
    fs::create_dir_all(root.join("src")).unwrap();
    fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"lockdemo\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        root.join("src/main.rs"),
        "fn main() { println!(\"lockdemo {}\", add(2, 3)); }\nfn add(a: i32, b: i32) -> i32 { a + b }\n#[cfg(test)] mod tests { #[test] fn ok() { assert_eq!(super::add(2,3), 5); } }\n",
    )
    .unwrap();
    fs::write(
        root.join("build.rs"),
        format!(
            "fn main() {{ std::thread::sleep(std::time::Duration::from_millis({build_sleep_ms})); }}\n"
        ),
    )
    .unwrap();
}

fn cargo(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("cargo");
    cmd.args(args)
        .current_dir(dir)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_BUILD_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

fn run_ok(dir: &Path, args: &[&str]) -> String {
    let out = cargo(dir, args).output().unwrap();
    if !out.status.success() {
        panic!(
            "cargo {:?} failed: {}\n{}",
            args,
            out.status,
            String::from_utf8_lossy(&out.stderr)
        );
    }
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn wait_until(mut cond: impl FnMut() -> bool, timeout: Duration) -> bool {
    let start = Instant::now();
    while start.elapsed() < timeout {
        if cond() {
            return true;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    cond()
}

#[test]
fn real_cargo_build_holds_lock_then_releases_and_guard_blocks_build() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    make_project(&root, 500);
    let profile = root.join("target/debug");

    // During the real build the lock file exists and is held: probe must see Building.
    let mut child = cargo(&root, &["build"]).spawn().unwrap();
    let saw_build_lock = wait_until(
        || matches!(probe_lock(&profile), LockState::Building),
        Duration::from_secs(10),
    );
    assert!(
        saw_build_lock,
        "probe must observe Cargo's held .cargo-lock during build"
    );
    let status = child.wait().unwrap();
    assert!(status.success());
    assert!(!matches!(probe_lock(&profile), LockState::Building));

    let identity = match probe_lock(&profile) {
        LockState::Idle(id) => id,
        other => panic!("expected Idle after build, got {other:?}"),
    };
    assert!(identity.regular && identity.ino > 0);

    // Hold the verified lock and start a real rebuild: cargo must wait.
    let guard = acquire_lock(&profile.join(".cargo-lock"), &identity).expect("acquire lock");
    assert!(matches!(probe_lock(&profile), LockState::Building));
    // Touch source so cargo has work to do after acquiring the lock.
    let main_rs = root.join("src/main.rs");
    let src = fs::read_to_string(&main_rs).unwrap();
    fs::write(&main_rs, format!("{src}\n// change\n")).unwrap();
    let mut child = cargo(&root, &["build"]).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(
        child.try_wait().unwrap().is_none(),
        "cargo build must wait while our guard holds the verified lock"
    );
    guard.unlock();
    let done = wait_until(
        || child.try_wait().unwrap().is_some(),
        Duration::from_secs(20),
    );
    assert!(done, "cargo build should finish after lock is released");
    let status = child.wait().unwrap();
    assert!(
        status.success(),
        "cargo build after lock release must succeed"
    );
    assert!(matches!(probe_lock(&profile), LockState::Idle(_)));
}

#[test]
fn custom_build_dir_exposes_two_locks_and_build_waits_while_held() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    make_project(&root, 300);
    fs::create_dir_all(root.join(".cargo")).unwrap();
    fs::write(
        root.join(".cargo/config.toml"),
        "[build]\ntarget-dir = \"custom-target\"\nbuild-dir = \"custom-build\"\n",
    )
    .unwrap();
    run_ok(&root, &["build"]);

    let build_profile = root.join("custom-build/debug");
    let target_profile = root.join("custom-target/debug");
    let target_id = match probe_lock(&target_profile) {
        LockState::Idle(id) => id,
        other => panic!("target profile expected Idle, got {other:?}"),
    };
    assert!(target_profile.join(".cargo-lock").is_file());
    assert!(build_profile.join("incremental").is_dir());
    assert!(!target_profile.join("incremental").exists());
    if !build_profile.join(".cargo-lock").is_file() {
        // Newer Cargo (1.98+) no longer writes a separate build-dir lock. The
        // product must report Unknown instead of claiming the build is idle.
        assert!(
            matches!(probe_lock(&build_profile), LockState::Unknown(_)),
            "missing build lock must be reported as Unknown"
        );
        assert!(matches!(probe_lock(&target_profile), LockState::Idle(_)));
        return;
    }
    let build_id = match probe_lock(&build_profile) {
        LockState::Idle(id) => id,
        other => panic!("build profile expected Idle, got {other:?}"),
    };

    // Hold the build-dir lock; cargo must wait for it.
    let guard = acquire_lock(&build_profile.join(".cargo-lock"), &build_id).expect("build lock");
    let guard2 =
        acquire_lock(&target_profile.join(".cargo-lock"), &target_id).expect("target lock");
    let main_rs = root.join("src/main.rs");
    let src = fs::read_to_string(&main_rs).unwrap();
    fs::write(&main_rs, format!("{src}\n// change2\n")).unwrap();
    let mut child = cargo(&root, &["build"]).spawn().unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert!(child.try_wait().unwrap().is_none());
    guard.unlock();
    std::thread::sleep(Duration::from_millis(300));
    assert!(
        child.try_wait().unwrap().is_none(),
        "cargo still needs the second (target-dir) lock"
    );
    guard2.unlock();
    let done = wait_until(
        || child.try_wait().unwrap().is_some(),
        Duration::from_secs(20),
    );
    assert!(done);
    assert!(child.wait().unwrap().success());
}

#[test]
fn real_incremental_units_validate_and_cleanup_rebuilds_tests_and_runs() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    make_project(&root, 0);
    run_ok(&root, &["build"]);
    // Second incremental build after modifying source creates another session dir.
    let main_rs = root.join("src/main.rs");
    let src = fs::read_to_string(&main_rs).unwrap();
    fs::write(&main_rs, format!("{src}\n// second build\n")).unwrap();
    run_ok(&root, &["build"]);

    let incremental = root.join("target/debug/incremental");
    let mut sessions: Vec<PathBuf> = Vec::new();
    for crate_entry in fs::read_dir(&incremental).unwrap() {
        let crate_entry = crate_entry.unwrap();
        if !crate_entry.file_type().unwrap().is_dir() {
            continue;
        }
        for sess in fs::read_dir(crate_entry.path()).unwrap() {
            let sess = sess.unwrap();
            if sess.file_type().unwrap().is_dir() {
                sessions.push(sess.path());
            }
        }
    }
    assert!(
        sessions.len() >= 2,
        "expected multiple incremental sessions, got {sessions:?}"
    );
    // Validate one unit containing a manually placed user file is rejected.
    let manual = sessions[0].join("user-notes.txt");
    fs::write(&manual, b"user data").unwrap();
    assert!(unit_snapshot(&sessions[0]).is_err());
    fs::remove_file(&manual).unwrap();

    let mut snapshots = Vec::new();
    for s in &sessions {
        let snap =
            unit_snapshot(s).unwrap_or_else(|e| panic!("unit {} invalid: {e:?}", s.display()));
        assert!(!snap.files.is_empty());
        snapshots.push((s.clone(), snap));
    }

    // Delete the first session unit through the verified executor while holding
    // the profile lock for the whole operation (same protocol as production).
    let profile = root.join("target/debug");
    let lock_id = match probe_lock(&profile) {
        LockState::Idle(id) => id,
        other => panic!("expected Idle, got {other:?}"),
    };
    let guard = acquire_lock(&profile.join(".cargo-lock"), &lock_id).unwrap();
    let (unit, snap) = &snapshots[0];
    let out = delete_unit(unit, snap, &|| false);
    guard.unlock();
    assert_eq!(out.status, OutcomeStatus::Completed, "{out:?}");
    assert!(!unit.exists());
    assert!(profile.join(".cargo-lock").exists());
    assert!(
        profile.join("lockdemo").exists(),
        "final binary must be preserved"
    );

    // Full rebuild, test and run after removing incremental caches.
    run_ok(&root, &["build"]);
    let test_out = run_ok(&root, &["test"]);
    assert!(test_out.contains("1 passed"), "{test_out}");
    let run_out = run_ok(&root, &["run", "-q"]);
    assert!(run_out.contains("lockdemo 5"), "{run_out}");
    // Other sessions that were not selected are still there.
    assert!(sessions.iter().skip(1).any(|p| p.exists()));
}
