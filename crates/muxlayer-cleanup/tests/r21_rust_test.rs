//! R2.1-B real multi-version Cargo verification (isolated direct toolchain
//! binaries, never through rustup proxy and never writing the user rustup or
//! cargo home) plus pinned-toolchain safety tests.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::SystemTime;

use muxlayer_cleanup::execute::{execute_plan, ExecuteOptions};
use muxlayer_cleanup::plan::{create_plan, CreatePlanInput};
use muxlayer_cleanup::protection::ProtectionPolicy;
use muxlayer_cleanup::scan::{scan, ScanOptions};
use muxlayer_cleanup::types::{PlanState, ScanSnapshot, ScanState};
use tempfile::TempDir;

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn rustup_home() -> PathBuf {
    std::env::var_os("RUSTUP_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(".rustup"))
}

fn toolchain_dir(version: &str) -> Option<PathBuf> {
    let dir = rustup_home().join("toolchains");
    let mut found: Vec<PathBuf> = fs::read_dir(dir)
        .ok()?
        .flatten()
        .filter(|e| {
            e.file_name()
                .to_string_lossy()
                .starts_with(&format!("{version}-"))
        })
        .map(|e| e.path())
        .collect();
    found.sort();
    found
        .into_iter()
        .find(|p| p.join("bin/cargo").is_file() && p.join("bin/rustc").is_file())
}

/// Count payload files in a directory tree, ignoring Cargo's empty `.lock`
/// bookkeeping files and CACHEDIR.TAG markers which remain after session
/// cleanup.
fn count_files(dir: &Path) -> usize {
    let Ok(entries) = fs::read_dir(dir) else {
        return 0;
    };
    let mut n = 0;
    for entry in entries.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        let name = entry.file_name().to_string_lossy().to_string();
        if ft.is_dir() {
            n += count_files(&entry.path());
        } else if !name.ends_with(".lock") && name != "CACHEDIR.TAG" {
            n += 1;
        }
    }
    n
}

fn make_project(dir: &Path, name: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    )
    .unwrap();
    fs::write(
        dir.join("src/main.rs"),
        format!("fn main() {{ println!(\"{name}-ok\"); }}\n"),
    )
    .unwrap();
}

fn build_with_toolchain(
    project_dir: &Path,
    isolated_root: &Path,
    toolchain: &Path,
    args: &[&str],
) -> Output {
    let bin = toolchain.join("bin");
    let home = isolated_root.join("iso-home");
    let cargo_home = isolated_root.join("iso-cargo-home");
    let rustup_iso = isolated_root.join("iso-rustup-home");
    for d in [&home, &cargo_home, &rustup_iso] {
        fs::create_dir_all(d).unwrap();
    }
    Command::new(bin.join("cargo"))
        .args(args)
        .current_dir(project_dir)
        .env_clear()
        .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
        .env("HOME", &home)
        .env("CARGO_HOME", &cargo_home)
        .env("RUSTUP_HOME", &rustup_iso)
        .env("RUSTC", bin.join("rustc"))
        .env("CARGO_NET_OFFLINE", "true")
        .env("CARGO_TERM_COLOR", "never")
        .output()
        .unwrap()
}

fn scan_root(root: &Path) -> ScanSnapshot {
    let options = ScanOptions {
        scan_id: "r21-rust".into(),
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
    assert_eq!(snap.state, ScanState::Completed);
    snap
}

fn plan_for(snap: &ScanSnapshot, ids: &[String], root: &Path) -> muxlayer_cleanup::types::Plan {
    let policy = ProtectionPolicy::default();
    create_plan(&CreatePlanInput {
        plan_id: "p-r21",
        scan_id: &snap.scan_id,
        generation: snap.generation,
        confirm_token: "tok",
        selected_ids: ids,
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

fn execute_plan_on(
    plan: &muxlayer_cleanup::types::Plan,
    root: &Path,
) -> muxlayer_cleanup::types::ExecReport {
    let policy = ProtectionPolicy::default();
    let cancel = || false;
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
        active_tasks: &[],
        events: None,
        progress: &mut progress,
    };
    execute_plan(plan, &mut opts).unwrap()
}

#[test]
fn real_toolchains_190_194_195_198_layout_cleanup_and_rebuild() {
    let versions = ["1.90.0", "1.94.0", "1.95.0", "1.98.0"];
    let available: Vec<(&str, PathBuf)> = versions
        .iter()
        .filter_map(|v| toolchain_dir(v).map(|p| (*v, p)))
        .collect();
    if available.len() < 4 {
        eprintln!(
            "skip: not all verified toolchains installed ({:?})",
            available.iter().map(|(v, _)| *v).collect::<Vec<_>>()
        );
        return;
    }
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let mut projects = Vec::new();
    for (ver, toolchain) in &available {
        let proj = root.join(format!("proj-{ver}"));
        make_project(&proj, "demo");
        let out = build_with_toolchain(
            &proj,
            &root.join(format!("iso-{ver}")),
            toolchain,
            &["build"],
        );
        assert!(
            out.status.success(),
            "toolchain {ver} build failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        // Pin the project to the installed toolchain used for the build.
        let tc_name = toolchain.file_name().unwrap().to_string_lossy().to_string();
        let channel = tc_name.split('-').next().unwrap().to_string();
        fs::write(
            proj.join("rust-toolchain.toml"),
            format!("[toolchain]\nchannel = \"{channel}\"\n"),
        )
        .unwrap();
        assert!(proj.join("target/debug/deps").is_dir());
        assert!(proj.join("target/debug/incremental").is_dir());
        projects.push((ver.to_string(), proj));
    }

    let snap = scan_root(&root);
    for (ver, proj) in &projects {
        let project = snap
            .projects
            .iter()
            .find(|p| p.path == proj.to_string_lossy())
            .unwrap_or_else(|| panic!("project {ver} not found"));
        let rust = project.rust.as_ref().expect("rust analysis");
        assert_eq!(
            rust.effective_cargo_version, *ver,
            "effective cargo version mismatch: {rust:?}"
        );
        assert!(
            rust.cargo_version_verified,
            "{ver}: pinned toolchain must be cleanup-capable: {:?}",
            rust.build_state_reasons
        );
        assert!(rust.toolchain_pin.is_some());
        assert!(
            rust.fully_regenerable_dirs
                .iter()
                .any(|d| d.ends_with("/target")),
            "{ver}: target dir should be fully regenerable: {:?}",
            rust.fully_regenerable_dirs
        );
        let asset = snap
            .asset_candidates
            .values()
            .find(|a| {
                a.kind == "rust_profile_artifacts"
                    && a.cleanable
                    && a.project_id.as_deref() == Some(project.id.as_str())
            })
            .unwrap_or_else(|| panic!("{ver}: no cleanable profile asset for {proj:?}"));
        assert_eq!(asset.cargo_version.as_deref(), Some(ver.as_str()));
        assert!(asset.allocated_bytes > 0);
        assert!(asset
            .targets
            .iter()
            .any(|t| t.path.ends_with("/debug/deps")));

        // Select profile bundle + the project's incremental candidates.
        let mut selected: Vec<String> = vec![asset.id.clone()];
        for c in snap.candidates.values() {
            if c.project_id == project.id {
                selected.push(c.id.clone());
            }
        }
        let plan = plan_for(&snap, &selected, &root);
        assert!(plan.asset_items.len() == 1, "{ver}: {plan:?}");
        let report = execute_plan_on(&plan, &root);
        assert_eq!(report.status, PlanState::Completed, "{ver}: {report:?}");
        // Root final binary was protected and must survive cleanup.
        assert!(
            proj.join("target/debug/demo").is_file(),
            "{ver}: final binary must be preserved"
        );
        assert!(!proj.join("target/debug/deps").exists());
        assert_eq!(
            count_files(&proj.join("target/debug/incremental")),
            0,
            "{ver}: incremental session files must be removed"
        );

        // Rebuild with the same real toolchain, then run the program.
        let toolchain = &available.iter().find(|(v, _)| v == ver).unwrap().1;
        let out = build_with_toolchain(
            proj,
            &root.join(format!("iso-{ver}")),
            toolchain,
            &["build"],
        );
        assert!(
            out.status.success(),
            "{ver}: rebuild failed after cleanup: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let run = Command::new(proj.join("target/debug/demo"))
            .output()
            .unwrap();
        assert!(run.status.success());
        assert_eq!(String::from_utf8_lossy(&run.stdout).trim(), "demo-ok");
        assert!(proj.join("target/debug/deps").is_dir());
    }
}

#[test]
fn pinned_toolchain_config_change_invalidates_plan() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let proj = root.join("pinned");
    make_project(&proj, "pinned");
    let out = Command::new("cargo")
        .arg("build")
        .current_dir(&proj)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_BUILD_DIR")
        .env("CARGO_BUILD_RUSTC_WRAPPER", "")
        .env("CARGO_INCREMENTAL", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let active = muxlayer_cleanup::rustmod::cargo_version().expect("active cargo version");
    if !muxlayer_cleanup::rustmod::cargo_capability(&active).cleanup_enabled {
        eprintln!("skip: active cargo {active} is not a verified cleanup-capable version");
        return;
    }
    fs::write(
        proj.join("rust-toolchain.toml"),
        format!("[toolchain]\nchannel = \"{active}\"\n"),
    )
    .unwrap();
    let snap = scan_root(&root);
    let asset = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "rust_profile_artifacts" && a.cleanable)
        .unwrap_or_else(|| {
            let p = snap.projects.iter().find(|p| p.name == "pinned");
            panic!(
                "cleanable profile bundle for installed pinned toolchain (active={active}); project={:?} assets={:?}",
                p.map(|p| (&p.status, &p.status_reasons, &p.protected_reasons, p.rust.as_ref().map(|r| (&r.error, &r.build_state, &r.build_state_reasons, r.cargo_version_verified, r.cargo_version.clone())))),
                snap.asset_candidates.values().map(|a| (&a.kind, &a.path, a.cleanable, &a.reasons)).collect::<Vec<_>>()
            )
        });
    // Change the pinned channel after scan; the existing plan must be rejected.
    let changed = if active == "1.94.0" { "1.95.0" } else { "1.94.0" };
    fs::write(
        proj.join("rust-toolchain.toml"),
        format!("[toolchain]\nchannel = \"{changed}\"\n"),
    )
    .unwrap();
    let policy = ProtectionPolicy::default();
    let err = create_plan(&CreatePlanInput {
        plan_id: "p-change",
        scan_id: &snap.scan_id,
        generation: snap.generation,
        confirm_token: "tok",
        selected_ids: std::slice::from_ref(&asset.id),
        candidates: &snap.candidates,
        asset_candidates: &snap.asset_candidates,
        worktrees: &snap.worktrees,
        policy: &policy,
        authorized_roots: std::slice::from_ref(&root),
        now_ms: now_ms(),
        ttl_ms: 60_000,
        cargo_verified: true,
        live_cargo_version: &muxlayer_cleanup::rustmod::cargo_version().unwrap_or_default(),
        allowed_global_trees: &[],
        live_global_env: None,
    })
    .unwrap_err();
    assert_eq!(err.code, "DIR_CHANGED", "{err:?}");
    assert!(err.message.contains("工具链配置"), "{}", err.message);
}

#[test]
fn missing_pinned_toolchain_stays_read_only_without_installing() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let proj = root.join("missing-pin");
    make_project(&proj, "missing");
    let out = Command::new("cargo")
        .arg("build")
        .current_dir(&proj)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_BUILD_DIR")
        .env("CARGO_BUILD_RUSTC_WRAPPER", "")
        .env("CARGO_INCREMENTAL", "1")
        .output()
        .unwrap();
    assert!(out.status.success());
    fs::write(
        proj.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"9.9.9-nonexistent\"\n",
    )
    .unwrap();
    let tools_before: Vec<String> = fs::read_dir(rustup_home().join("toolchains"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    let snap = scan_root(&root);
    let project = snap
        .projects
        .iter()
        .find(|p| p.path == proj.to_string_lossy())
        .unwrap();
    let rust = project.rust.as_ref().unwrap();
    assert!(!rust.cargo_version_verified);
    let reasons = rust.build_state_reasons.join(" | ");
    assert!(reasons.contains("Cargo 版本可用性"), "{reasons}");
    assert!(reasons.contains("不会安装"), "{reasons}");
    assert!(!snap
        .asset_candidates
        .values()
        .any(|a| a.kind == "rust_profile_artifacts" && a.cleanable));
    assert!(snap.candidates.values().all(|c| c.project_id != project.id));
    let tools_after: Vec<String> = fs::read_dir(rustup_home().join("toolchains"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(tools_before, tools_after);
    assert!(tools_after.iter().all(|t| !t.contains("9.9.9")));
}

#[test]
fn legacy_190_probe_reports_default_build_dir_without_writes() {
    let Some(tc) = toolchain_dir("1.90.0") else {
        eprintln!("skip: cargo 1.90 not installed");
        return;
    };
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let proj = root.join("probe190");
    make_project(&proj, "p190");
    let rustup_iso = root.join("rustup-iso");
    let tc_name = tc.file_name().unwrap().to_string_lossy().to_string();
    fs::create_dir_all(rustup_iso.join("toolchains")).unwrap();
    std::os::unix::fs::symlink(&tc, rustup_iso.join("toolchains").join(&tc_name)).unwrap();
    let home = root.join("home");
    fs::create_dir_all(&home).unwrap();
    let env = vec![
        (
            "PATH".to_string(),
            format!("{}:/usr/bin:/bin", tc.join("bin").display()),
        ),
        ("HOME".to_string(), home.to_string_lossy().to_string()),
        (
            "RUSTUP_HOME".to_string(),
            rustup_iso.to_string_lossy().to_string(),
        ),
        ("RUSTUP_TOOLCHAIN".to_string(), tc_name.clone()),
        ("CARGO_NET_OFFLINE".to_string(), "true".to_string()),
        ("RUSTUP_AUTO_INSTALL".to_string(), "0".to_string()),
    ]
    .into_iter()
    .map(|(k, v)| (std::ffi::OsString::from(k), std::ffi::OsString::from(v)))
    .collect::<Vec<_>>();
    let base = muxlayer_cleanup::rustmod::probe_project_with_env(
        &proj,
        &proj.join("Cargo.toml"),
        &env,
        None,
    );
    assert!(base.error.is_none(), "{:?}", base.error);
    assert!(base.build_dir_from_legacy_default);
    assert_eq!(base.target_dir, base.build_dir);
    assert_eq!(
        base.target_dir.as_deref(),
        Some(fs::canonicalize(&proj).unwrap().join("target").as_path())
    );
    assert!(!proj.join("Cargo.lock").exists());
    assert!(!proj.join("target").exists());
    assert!(!rustup_iso.join("settings.toml").exists());
    assert!(
        home.read_dir().unwrap().next().is_none(),
        "isolated HOME was written"
    );
}

#[test]
fn legacy_rcgu_naming_and_missing_target_dir_behave_safely() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let proj = root.join("legacy");
    make_project(&proj, "asn1_rs_derive");
    let out = Command::new("cargo")
        .arg("build")
        .current_dir(&proj)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_BUILD_DIR")
        .env("CARGO_BUILD_RUSTC_WRAPPER", "")
        .env("CARGO_INCREMENTAL", "1")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let deps = proj.join("target/debug/deps");
    // Valid 32-byte Mach-O 64 LE MH_OBJECT header.
    let mut macho_buf = vec![0u8; 32];
    macho_buf[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
    macho_buf[12..16].copy_from_slice(&1u32.to_le_bytes());
    let macho_magic: &[u8] = &macho_buf;
    let cleanable = |snap: &muxlayer_cleanup::types::ScanSnapshot| {
        snap.asset_candidates
            .values()
            .any(|a| a.kind == "rust_profile_artifacts" && a.cleanable)
    };
    let write_fp = |pkg: &str, hash: &str, target: &str| {
        let fp = proj
            .join("target/debug/.fingerprint")
            .join(format!("{pkg}-{hash}"));
        fs::create_dir_all(&fp).unwrap();
        fs::write(fp.join(format!("lib-{target}")), b"x").unwrap();
        fs::write(
            fp.join(format!("lib-{target}.json")),
            r#"{"rustc":1,"features":"[]","declared_features":"[]","target":2,"profile":3,"path":4,"deps":[],"local":[],"rustflags":[]}"#,
        )
        .unwrap();
    };
    let legacy_name =
        "asn1_rs_derive-cd75144258b3cf23.asn1_rs_derive.a8e0f3b8c497fc9b-cgu.0.rcgu.o";
    fs::write(deps.join(legacy_name), macho_magic).unwrap();
    // Without a matching fingerprint unit this must be blocked.
    assert!(!cleanable(&scan_root(&root)));
    write_fp("asn1_rs_derive", "cd75144258b3cf23", "asn1_rs_derive");
    // Correct legacy name + fingerprint + object header => owned.
    assert!(
        cleanable(&scan_root(&root)),
        "valid synthetic fingerprint+object should keep profile cleanable"
    );
    // Internal crate name mismatch is rejected.
    fs::remove_file(deps.join(legacy_name)).unwrap();
    fs::write(
        deps.join("asn1_rs_derive-cd75144258b3cf23.evil_crate.a8e0f3b8c497fc9b-cgu.0.rcgu.o"),
        macho_magic,
    )
    .unwrap();
    assert!(!cleanable(&scan_root(&root)));
    // Correct legacy name + fingerprint but plain text content is rejected.
    fs::remove_file(
        deps.join("asn1_rs_derive-cd75144258b3cf23.evil_crate.a8e0f3b8c497fc9b-cgu.0.rcgu.o"),
    )
    .unwrap();
    fs::write(deps.join(legacy_name), b"not an object file").unwrap();
    assert!(!cleanable(&scan_root(&root)));

    // Stale current-format CGU object (no incremental hardlink): requires a
    // matching fingerprint hash AND valid object header; text is rejected.
    fs::remove_file(deps.join(legacy_name)).unwrap();
    // The synthetic fingerprint unit with no remaining artifacts is residual;
    // remove it so the profile can be fully covered by the remaining units.
    fs::remove_dir_all(proj.join("target/debug/.fingerprint/asn1_rs_derive-cd75144258b3cf23"))
        .unwrap();
    let rcgu_name = "asn1_rs_derive-0000000000000000.0123456789abcdef.abc123.rcgu.o";
    let rcgu = deps.join(rcgu_name);
    fs::write(&rcgu, macho_magic).unwrap();
    assert!(!cleanable(&scan_root(&root)), "hash without fingerprint");
    write_fp("asn1_rs_derive", "0000000000000000", "asn1_rs_derive");
    fs::write(&rcgu, b"plain text not object").unwrap();
    assert!(!cleanable(&scan_root(&root)), "non-object content");
    fs::write(&rcgu, macho_magic).unwrap();
    assert!(
        cleanable(&scan_root(&root)),
        "stale CGU object with valid object header should be accepted: {:?}",
        snap_reasons(&scan_root(&root), "legacy")
    );

    // Active-format CGU name without an incremental hardlink is rejected even
    // when it has a valid object header.
    let active_name = "asn1_rs_derive.00mfbn7jke8epu6ru0fdey7p6.06nz61v.rcgu.o";
    fs::write(deps.join(active_name), macho_magic).unwrap();
    assert!(
        !cleanable(&scan_root(&root)),
        "active-format CGU without hardlink evidence"
    );
    fs::remove_file(deps.join(active_name)).unwrap();

    // Never-built Rust project (target dir absent) is idle, not unknown.
    let unbuilt = root.join("unbuilt");
    make_project(&unbuilt, "unbuilt");
    let snap = scan_root(&root);
    let p = snap.projects.iter().find(|p| p.name == "unbuilt").unwrap();
    let r = p.rust.as_ref().unwrap();
    assert!(
        r.build_state_reasons
            .iter()
            .all(|x| !x.contains("无法读取构建目录")),
        "{:?}",
        r.build_state_reasons
    );
    assert_eq!(r.build_state, muxlayer_cleanup::types::BuildState::Idle);
    assert_ne!(p.status, muxlayer_cleanup::types::ProjectStatus::Unknown);
}

fn snap_reasons(snap: &muxlayer_cleanup::types::ScanSnapshot, name: &str) -> Vec<String> {
    snap.projects
        .iter()
        .find(|p| p.name == name)
        .and_then(|p| p.rust.as_ref())
        .map(|r| {
            r.profiles
                .iter()
                .flat_map(|pr| pr.rows.clone())
                .flat_map(|row| row.reasons)
                .collect::<Vec<_>>()
        })
        .unwrap_or_default()
}

#[test]
fn ancestor_pin_uses_pinned_cargo_and_coexisting_pin_files_are_readonly() {
    let (Some(tc190), Some(_tc194), Some(tc195)) = (
        toolchain_dir("1.90.0"),
        toolchain_dir("1.94.0"),
        toolchain_dir("1.95.0"),
    ) else {
        eprintln!("skip: 1.90/1.94/1.95 toolchains not all installed");
        return;
    };
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    // Monorepo root pins 1.90; child crate has no own toolchain file.
    fs::write(
        root.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.90.0\"\n",
    )
    .unwrap();
    let nested = root.join("nested");
    make_project(&nested, "nested");
    let out = build_with_toolchain(&nested, &root.join("iso-build"), &tc190, &["build"]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(nested.join("target/debug/deps").is_dir());

    // Explicit env forces active toolchain to 1.95: the probe must still use
    // the ancestor-pinned 1.90 toolchain.
    let mut env = muxlayer_cleanup::rustmod::sanitized_env();
    let tc195_name = tc195.file_name().unwrap().to_string_lossy().to_string();
    env.retain(|(k, _)| k != std::ffi::OsStr::new("RUSTUP_TOOLCHAIN"));
    env.push((
        std::ffi::OsString::from("RUSTUP_TOOLCHAIN"),
        std::ffi::OsString::from(tc195_name),
    ));
    let base = muxlayer_cleanup::rustmod::probe_project_with_env(
        &nested,
        &nested.join("Cargo.toml"),
        &env,
        None,
    );
    assert!(base.error.is_none(), "{:?}", base.error);
    let pin = base.pinned.as_ref().expect("ancestor pin must be detected");
    assert_eq!(pin.resolved_version.as_deref(), Some("1.90.0"));
    assert_eq!(pin.source_dir, root);
    assert_eq!(base.pinned_probe_version.as_deref(), Some("1.90.0"));
    assert!(
        base.build_dir_from_legacy_default,
        "metadata must come from pinned 1.90 cargo (no build_directory)"
    );

    // Scan must treat the child as verified 1.90 and open its built profile.
    let snap = scan_root(&root);
    let p = snap
        .projects
        .iter()
        .find(|p| p.path == nested.to_string_lossy())
        .unwrap();
    let rust = p.rust.as_ref().unwrap();
    assert!(
        rust.cargo_version_verified,
        "{:?}",
        rust.build_state_reasons
    );
    assert_eq!(rust.effective_cargo_version, "1.90.0");
    assert!(snap
        .asset_candidates
        .values()
        .any(|a| a.cleanable && a.project_id.as_deref() == Some(p.id.as_str())));

    // Child's own rust-toolchain.toml wins over ancestor.
    fs::write(
        nested.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.94.0\"\n",
    )
    .unwrap();
    let pin =
        muxlayer_cleanup::rustmod::resolve_pinned_toolchain(&nested, Some(&rustup_home())).unwrap();
    assert_eq!(pin.resolved_version.as_deref(), Some("1.94.0"));
    assert_eq!(pin.source_dir, nested);

    // Both files in same directory: ambiguous => read-only, never guess.
    fs::write(nested.join("rust-toolchain"), "1.95.0\n").unwrap();
    let pin =
        muxlayer_cleanup::rustmod::resolve_pinned_toolchain(&nested, Some(&rustup_home())).unwrap();
    assert!(pin.is_usable().is_none());
    assert!(pin.error.is_some());
}
