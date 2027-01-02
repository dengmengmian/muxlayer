//! Shared Cargo test-fixture environment.
//!
//! Real Cargo builds in tests must not depend on the developer's global Cargo
//! configuration (for example `rustc-wrapper = "sccache"` in `~/.cargo/config.toml`,
//! which rejects `CARGO_INCREMENTAL=1`) or on inherited build-directory overrides.
//! Every fixture gets an isolated `CARGO_HOME`, a pinned already-installed
//! toolchain, offline mode and explicit incremental / wrapper settings.
#![allow(dead_code)]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::Duration;

use tempfile::TempDir;

/// Isolated Cargo environment for one test fixture.
///
/// The temporary directory backing `CARGO_HOME` is owned by this value; keep it
/// alive until every spawned `cargo` process has exited.
pub struct CargoFixtureEnvironment {
    _tmp: TempDir,
    pub home: PathBuf,
    pub cargo_home: PathBuf,
    pub target_dir: Option<PathBuf>,
    pub toolchain: Option<String>,
    pub incremental: bool,
    pub offline: bool,
    user_env: Vec<(String, String)>,
}

impl CargoFixtureEnvironment {
    pub fn new() -> Self {
        let tmp = TempDir::new().expect("cargo fixture tempdir");
        let base = std::fs::canonicalize(tmp.path()).unwrap_or_else(|_| tmp.path().to_path_buf());
        let home = base.join("home");
        let cargo_home = base.join("cargo-home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&cargo_home).unwrap();
        Self {
            _tmp: tmp,
            home,
            cargo_home,
            target_dir: None,
            toolchain: None,
            incremental: true,
            offline: true,
            user_env: Vec::new(),
        }
    }

    /// Use an explicit target directory instead of `<project>/target`.
    pub fn with_target_dir(mut self, dir: impl Into<PathBuf>) -> Self {
        self.target_dir = Some(dir.into());
        self
    }

    /// Override the pinned toolchain (must already be installed).
    pub fn with_toolchain(mut self, toolchain: impl Into<String>) -> Self {
        self.toolchain = Some(toolchain.into());
        self
    }

    /// Toggle incremental compilation. Defaults to enabled so incremental
    /// artifact tests keep their real semantics.
    pub fn with_incremental(mut self, enabled: bool) -> Self {
        self.incremental = enabled;
        self
    }

    /// Allow network access (off by default for deterministic fixtures).
    pub fn with_offline(mut self, offline: bool) -> Self {
        self.offline = offline;
        self
    }

    /// Simulate variables inherited from a user's shell. They are applied
    /// before the fixture isolation settings, so the latter always win and a
    /// test can prove they were neutralised.
    pub fn with_user_env(mut self, key: impl Into<String>, value: impl Into<String>) -> Self {
        self.user_env.push((key.into(), value.into()));
        self
    }

    /// Build a `cargo` command rooted at `project_dir`.
    pub fn command(&self, project_dir: &Path, args: &[&str]) -> Command {
        let mut sanitized = muxlayer_cleanup::rustmod::sanitized_env();
        // Replace the inherited CARGO_HOME with the fixture-isolated one.
        sanitized.retain(|(k, _)| k != std::ffi::OsStr::new("CARGO_HOME"));
        sanitized.push((
            OsString::from("CARGO_HOME"),
            self.cargo_home.clone().into_os_string(),
        ));
        if let Some(tc) = &self.toolchain {
            sanitized.retain(|(k, _)| k != std::ffi::OsStr::new("RUSTUP_TOOLCHAIN"));
            sanitized.push((
                OsString::from("RUSTUP_TOOLCHAIN"),
                OsString::from(tc),
            ));
        }
        let program = muxlayer_cleanup::rustmod::resolve_cargo_program(&sanitized)
            .map(OsString::from)
            .unwrap_or_else(|_| OsString::from("cargo"));
        let mut cmd = Command::new(program);
        cmd.args(args);
        cmd.current_dir(project_dir);
        cmd.env_clear();
        for (k, v) in &sanitized {
            cmd.env(k, v);
        }
        for (k, v) in &self.user_env {
            cmd.env(k, v);
        }
        // Isolation overrides always come last.
        cmd.env("CARGO_HOME", &self.cargo_home);
        cmd.env("CARGO_INCREMENTAL", if self.incremental { "1" } else { "0" });
        cmd.env("CARGO_BUILD_RUSTC_WRAPPER", "");
        cmd.env("CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER", "");
        cmd.env("RUSTC_WRAPPER", "");
        cmd.env("RUSTC_WORKSPACE_WRAPPER", "");
        cmd.env("CARGO_NET_OFFLINE", if self.offline { "true" } else { "false" });
        cmd.env("CARGO_TERM_COLOR", "never");
        cmd.env("RUSTUP_AUTO_INSTALL", "0");
        cmd.env("RUSTUP_NO_UPDATE_CHECK", "1");
        // Never inherit a user build/install directory selection.
        cmd.env_remove("CARGO_TARGET_DIR");
        cmd.env_remove("CARGO_BUILD_TARGET_DIR");
        cmd.env_remove("CARGO_BUILD_BUILD_DIR");
        if let Some(target) = &self.target_dir {
            cmd.env("CARGO_TARGET_DIR", target);
        }
        cmd
    }

    pub fn output(&self, project_dir: &Path, args: &[&str]) -> Output {
        self.command(project_dir, args)
            .output()
            .expect("spawn cargo")
    }

    pub fn run_ok(&self, project_dir: &Path, args: &[&str]) -> String {
        let out = self.output(project_dir, args);
        assert!(
            out.status.success(),
            "cargo {:?} failed in {}: {}",
            args,
            project_dir.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    pub fn output_with_timeout(
        &self,
        project_dir: &Path,
        args: &[&str],
        timeout: Duration,
    ) -> Output {
        let mut child = self
            .command(project_dir, args)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn cargo");
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match child.try_wait().expect("wait cargo") {
                Some(_) => break,
                None if std::time::Instant::now() >= deadline => {
                    let _ = child.kill();
                    let _ = child.wait();
                    panic!("cargo {:?} timed out after {:?}", args, timeout);
                }
                None => std::thread::sleep(Duration::from_millis(20)),
            }
        }
        child.wait_with_output().expect("collect cargo output")
    }
}

/// One-shot convenience helper for synchronous builds.
pub fn cargo_output(project_dir: &Path, args: &[&str]) -> Output {
    CargoFixtureEnvironment::new().output(project_dir, args)
}

/// One-shot convenience helper asserting success.
pub fn cargo_ok(project_dir: &Path, args: &[&str]) -> String {
    CargoFixtureEnvironment::new().run_ok(project_dir, args)
}
