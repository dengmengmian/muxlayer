//! R2.3-A ownership hardening negative controls on a real Cargo project:
//! lookalike artifact names with valid hashes, external hardlinks, corrupted
//! fingerprint JSON, unknown files inside a verified build-script dir, hidden
//! files, .env, and rebuild after verified-unit cleanup.

use std::fs;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};
use std::process::Command;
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

fn build_ok(dir: &Path, args: &[&str]) {
    let out = cargo(dir, args);
    assert!(
        out.status.success(),
        "cargo {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
}

fn scan_root(root: &Path) -> ScanSnapshot {
    let options = ScanOptions {
        scan_id: "r23-own".into(),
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

fn plan_for(
    snap: &ScanSnapshot,
    ids: &[String],
    root: &Path,
) -> Result<muxlayer_cleanup::types::Plan, muxlayer_cleanup::types::PlanError> {
    let policy = ProtectionPolicy::default();
    create_plan(&CreatePlanInput {
        plan_id: "p-r23-own",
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
}

fn execute(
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

fn fp_entries(fp_dir: &Path) -> Vec<String> {
    fs::read_dir(fp_dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect()
}

fn hash_of_fp_dir(name: &str) -> String {
    name.rsplit_once('-').unwrap().1.to_string()
}

fn top_entries(dir: &Path) -> Vec<PathBuf> {
    fs::read_dir(dir)
        .map(|it| it.flatten().map(|e| e.path()).collect())
        .unwrap_or_default()
}

#[test]
fn real_hash_lookalikes_corrupt_fp_and_build_dir_unknowns_survive_verified_cleanup() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let proj = root.join("app");
    fs::create_dir_all(proj.join("src/bin")).unwrap();
    fs::create_dir_all(proj.join("tests")).unwrap();
    fs::write(
        proj.join("Cargo.toml"),
        "[package]\nname = \"ownapp\"\nversion = \"0.1.0\"\nedition = \"2021\"\nbuild = \"build.rs\"\n\n[features]\nextra = []\n",
    )
    .unwrap();
    fs::write(
        proj.join("src/lib.rs"),
        "pub fn val() -> u32 { 7 }\n#[cfg(feature = \"extra\")] pub fn extra() -> u32 { 9 }\n",
    )
    .unwrap();
    fs::write(
        proj.join("src/main.rs"),
        "fn main() { println!(\"ownapp-ok {}\", ownapp::val()); }\n",
    )
    .unwrap();
    fs::write(
        proj.join("src/bin/tool.rs"),
        "fn main() { println!(\"tool-ok\"); }\n",
    )
    .unwrap();
    fs::write(
        proj.join("tests/check.rs"),
        "#[test]\nfn check() { assert_eq!(ownapp::val(), 7); }\n",
    )
    .unwrap();
    fs::write(
        proj.join("build.rs"),
        "fn main() {\n let out = std::path::PathBuf::from(std::env::var_os(\"OUT_DIR\").unwrap());\n std::fs::write(out.join(\"generated.txt\"), b\"gen\").unwrap();\n println!(\"cargo:rerun-if-changed=build.rs\");\n}\n",
    )
    .unwrap();
    build_ok(&proj, &["build", "--tests", "--bins"]);

    let debug = proj.join("target/debug");
    let deps = debug.join("deps");
    let fp_root = debug.join(".fingerprint");

    // Discover real verified units / build dirs from the build.
    let mut lib_hash: Option<String> = None;
    let mut bin_hash: Option<String> = None;
    let mut test_hash: Option<String> = None;
    let mut lib_fp: Option<PathBuf> = None;
    let mut test_fp: Option<PathBuf> = None;
    for fp in top_entries(&fp_root) {
        let name = fp.file_name().unwrap().to_string_lossy().to_string();
        let entries = fp_entries(&fp);
        let has = |p: &str| entries.iter().any(|n| n.starts_with(p));
        if has("lib-ownapp") && name.starts_with("ownapp-") {
            lib_hash = Some(hash_of_fp_dir(&name));
            lib_fp = Some(fp.clone());
        }
        if has("bin-ownapp") && name.starts_with("ownapp-") {
            bin_hash = Some(hash_of_fp_dir(&name));
        }
        if has("test-") && name.starts_with("ownapp-") {
            test_hash = Some(hash_of_fp_dir(&name));
            test_fp = Some(fp.clone());
        }
    }
    let lib_hash = lib_hash.expect("lib fp unit");
    let bin_hash = bin_hash.expect("bin fp unit");
    let test_hash = test_hash.expect("test fp unit");
    let test_fp = test_fp.expect("test fp dir");
    let lib_fp = lib_fp.expect("lib fp dir");

    // Unknown / protected content to force unit-level mode and check residuals.
    let user_keep = deps.join("user-keep.bin");
    let hidden = deps.join(".hidden-notes");
    let env_file = deps.join(".env");
    fs::write(&user_keep, b"USER-KEEP-CONTENT").unwrap();
    fs::write(&hidden, b"HIDDEN-KEEP").unwrap();
    fs::write(&env_file, b"SECRET=keep").unwrap();

    // Lookalike hashed names with *real* fingerprint hashes but non-artifact
    // content: must never be attributed.
    let fake_rlib = deps.join(format!("ownapp-{lib_hash}.rlib"));
    let fake_exe = deps.join(format!("ownapp-{lib_hash}"));
    let fake_rmeta = deps.join(format!("ownapp-{lib_hash}.rmeta"));
    assert!(!fake_rlib.exists() && !fake_exe.exists() && !fake_rmeta.exists());
    fs::write(&fake_rlib, b"USER NOTES, NOT AN ARCHIVE").unwrap();
    fs::write(&fake_exe, b"#!/bin/sh\necho user script\n").unwrap();
    fs::write(&fake_rmeta, b"plain text notes").unwrap();

    // External hardlink using a valid hashed artifact name (bin target hash):
    // the linked inode is user data, not a Cargo artifact.
    let outside = root.join("outside-user-data.bin");
    fs::write(&outside, b"OUTSIDE-USER-DATA").unwrap();
    let hardlink = deps.join(format!("ownapp-{bin_hash}.rlib"));
    assert!(!hardlink.exists());
    fs::hard_link(&outside, &hardlink).unwrap();
    let outside_dev_ino = {
        let m = fs::symlink_metadata(&outside).unwrap();
        (m.dev(), m.ino())
    };

    // Unknown user file inside the run-build-script OUT_DIR's hashed dir at
    // top level: must be preserved and block the coupled build-script pair.
    let build_root = debug.join("build");
    let run_build_dir = top_entries(&build_root)
        .into_iter()
        .find(|d| d.join("out").is_dir())
        .expect("run-build-script build dir");
    let build_user_note = run_build_dir.join("user-note.txt");
    fs::write(&build_user_note, b"BUILD-DIR-USER-NOTE").unwrap();
    let run_hash = hash_of_fp_dir(&run_build_dir.file_name().unwrap().to_string_lossy());

    // Corrupted fingerprint JSON for the integration test unit.
    let mut corrupt_json = None;
    for e in fs::read_dir(&test_fp).unwrap().flatten() {
        let n = e.file_name().to_string_lossy().to_string();
        if n.starts_with("test-") && n.ends_with(".json") {
            fs::write(e.path(), b"{corrupted").unwrap();
            corrupt_json = Some(n);
            break;
        }
    }
    assert!(corrupt_json.is_some(), "test fp json");

    let snap = scan_root(&root);
    let asset = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "rust_build_artifacts" && a.cleanable)
        .unwrap_or_else(|| {
            panic!(
                "expected cleanable unit asset; rows: {:?}",
                snap.projects
                    .iter()
                    .filter_map(|p| p.rust.as_ref())
                    .flat_map(|r| r.profiles.iter())
                    .flat_map(|pr| pr.rows.iter())
                    .map(|r| (r.kind, r.status, r.reasons.clone()))
                    .collect::<Vec<_>>()
            )
        });
    assert!(
        !snap
            .asset_candidates
            .values()
            .any(|a| a.kind == "rust_profile_artifacts" && a.cleanable),
        "bundle must stay blocked by unknown/corrupt content"
    );
    assert!(
        asset.residual_unknown_files >= 5,
        "residual unknown files: {}",
        asset.residual_unknown_files
    );
    assert!(
        asset.residual_protected_files >= 1,
        "protected .env residual"
    );
    let attributed_names: Vec<String> = asset
        .units
        .iter()
        .flat_map(|u| u.entries.iter())
        .filter(|e| e.root == "deps")
        .map(|e| e.rel_path.clone())
        .collect();
    for bad in [
        &fake_rlib,
        &fake_exe,
        &fake_rmeta,
        &hardlink,
        &hidden,
        &env_file,
        &user_keep,
    ] {
        let n = bad.file_name().unwrap().to_string_lossy().to_string();
        assert!(
            !attributed_names.contains(&n),
            "unsafe file was attributed: {n}"
        );
    }
    assert!(
        !asset
            .units
            .iter()
            .flat_map(|u| u.entries.iter())
            .any(|e| e.root == "build"
                && e.rel_path
                    .rsplit_once('-')
                    .is_some_and(|(_, h)| h == run_hash)),
        "blocked build-script dir must not be attributed"
    );
    assert!(
        asset
            .units
            .iter()
            .flat_map(|u| u.entries.iter())
            .all(|e| !e.rel_path.contains(&test_hash)),
        "corrupted fingerprint unit must not be attributed"
    );
    assert!(!asset.units.is_empty());

    // Snapshot identities/content of everything that must survive.
    let preserve = [
        &user_keep,
        &hidden,
        &env_file,
        &fake_rlib,
        &fake_exe,
        &fake_rmeta,
        &hardlink,
        &outside,
        &build_user_note,
    ];
    let before: Vec<Vec<u8>> = preserve.iter().map(|p| fs::read(p).unwrap()).collect();

    let plan = plan_for(&snap, std::slice::from_ref(&asset.id), &root).unwrap();
    let report = execute(&plan, &root);
    assert_eq!(report.status, PlanState::Completed, "{report:?}");

    for (p, bytes) in preserve.iter().zip(before.iter()) {
        assert_eq!(&fs::read(p).unwrap(), bytes, "{} changed", p.display());
    }
    let m = fs::symlink_metadata(&outside).unwrap();
    assert_eq!((m.dev(), m.ino()), outside_dev_ino);
    assert!(corrupt_json.is_some());
    assert!(test_fp.exists(), "corrupted fingerprint dir must stay");
    assert!(run_build_dir.exists(), "build-script output dir must stay");
    assert!(
        !lib_fp.exists(),
        "verified lib unit (including its fingerprint dir) should be cleaned"
    );
    // A previously built test binary for the corrupted unit must remain.
    let test_artifacts: Vec<PathBuf> = top_entries(&deps)
        .into_iter()
        .filter(|p| {
            p.file_name()
                .map(|n| n.to_string_lossy().contains(&test_hash))
                .unwrap_or(false)
        })
        .collect();
    assert!(
        test_artifacts.iter().any(|p| p.exists()),
        "corrupted unit artifacts must remain: {test_artifacts:?}"
    );

    // Rebuild, test and run still work after verified-unit cleanup.
    build_ok(&proj, &["build", "--tests", "--bins"]);
    let test_out = cargo(&proj, &["test"]);
    assert!(
        test_out.status.success(),
        "cargo test failed: {}",
        String::from_utf8_lossy(&test_out.stderr)
    );
    let run = Command::new(proj.join("target/debug/ownapp"))
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&run.stdout).contains("ownapp-ok 7"));
}
