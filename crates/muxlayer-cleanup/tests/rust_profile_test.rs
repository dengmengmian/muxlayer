use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::SystemTime;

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

fn make_project(dir: &Path, name: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    )
    .unwrap();
    fs::write(
        dir.join("src/main.rs"),
        format!("fn main() {{ println!(\"{name}-ok\"); }}\n#[cfg(test)] mod tests {{ #[test] fn ok() {{ assert!(true); }} }}\n"),
    )
    .unwrap();
    fs::write(
        dir.join("build.rs"),
        "fn main() { println!(\"cargo:rerun-if-changed=build.rs\"); }\n",
    )
    .unwrap();
}

fn cargo(dir: &Path, args: &[&str]) -> std::process::Output {
    let mut cmd = Command::new("cargo");
    cmd.args(args)
        .current_dir(dir)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_BUILD_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .env("CARGO_INCREMENTAL", "1");
    cmd.output().unwrap()
}

fn build(dir: &Path) {
    let out = cargo(dir, &["build"]);
    assert!(
        out.status.success(),
        "cargo build failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

fn scan_root(root: &Path) -> muxlayer_cleanup::types::ScanSnapshot {
    let options = ScanOptions {
        scan_id: "scan-profile".into(),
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

#[test]
fn profile_artifact_cleanup_deletes_generated_caches_and_rebuilds() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let proj = root.join("deep");
    make_project(&proj, "deep");
    build(&proj);
    // Keep user artifacts at the target root: they must survive.
    let user_bin = proj.join("target/debug/my-candidate");
    fs::write(&user_bin, b"candidate").unwrap();
    let source_before = fs::read(proj.join("src/main.rs")).unwrap();

    let snap = scan_root(&root);
    let asset = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "rust_profile_artifacts" && a.cleanable)
        .expect("profile artifacts candidate");
    assert!(asset.allocated_bytes > 0);
    let paths: Vec<&str> = asset.targets.iter().map(|t| t.path.as_str()).collect();
    assert!(
        paths.iter().any(|p| p.ends_with("/debug/deps")),
        "{paths:?}"
    );
    assert!(!paths.iter().any(|p| p.ends_with("/incremental")));

    let policy = ProtectionPolicy::default();
    let plan = create_plan(&CreatePlanInput {
        plan_id: "p-profile",
        scan_id: "scan-profile",
        generation: 1,
        confirm_token: "tok",
        selected_ids: std::slice::from_ref(&asset.id),
        candidates: &snap.candidates,
        asset_candidates: &snap.asset_candidates,
        worktrees: &snap.worktrees,
        policy: &policy,
        authorized_roots: &snap.authorized_roots,
        now_ms: now_ms(),
        ttl_ms: 60_000,
        cargo_verified: true,
        live_cargo_version: &muxlayer_cleanup::rustmod::cargo_version().unwrap_or_default(),
        allowed_global_trees: &[],
        live_global_env: None,
    })
    .unwrap();
    assert_eq!(plan.asset_items.len(), 1);
    assert_eq!(plan.items.len(), 0);
    assert_eq!(plan.total_item_count(), 1);

    let cancel = || false;
    let mut opts = ExecuteOptions {
        policy: &policy,
        authorized_roots: &snap.authorized_roots,
        cancel: &cancel,
        now_ms: now_ms(),
        cargo_verified: true,
        live_cargo_version: &muxlayer_cleanup::rustmod::cargo_version().unwrap_or_default(),
        allowed_global_trees: &[],
        live_global_env: None,
        active_tasks: &[],
        events: None,
        progress: &mut |_| {},
    };
    let report = execute_plan(&plan, &mut opts).unwrap();
    assert_eq!(report.status, PlanState::Completed, "{report:?}");
    assert!(!proj.join("target/debug/deps").exists());
    assert!(user_bin.exists(), "candidate binary must survive");
    assert_eq!(fs::read(proj.join("src/main.rs")).unwrap(), source_before);
    assert!(proj.join("Cargo.toml").exists());

    build(&proj);
    let out = cargo(&proj, &["test"]);
    assert!(
        out.status.success(),
        "cargo test after cleanup failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let run = Command::new(proj.join("target/debug/deep"))
        .output()
        .unwrap();
    assert!(run.status.success());
    assert!(String::from_utf8_lossy(&run.stdout).contains("deep-ok"));
}

#[test]
fn unknown_user_file_in_deps_blocks_profile_cleanup() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let proj = root.join("guarded");
    make_project(&proj, "guarded");
    build(&proj);
    let candidate = proj.join("target/debug/deps/my-candidate");
    fs::write(&candidate, b"keep me").unwrap();

    let snap = scan_root(&root);
    let cleanable = snap
        .asset_candidates
        .values()
        .filter(|a| a.kind == "rust_profile_artifacts" && a.cleanable)
        .count();
    assert_eq!(cleanable, 0, "unknown file inside deps must block bundle");
    assert!(candidate.exists());
}

#[test]
fn full_cleanup_with_incremental_and_profile_bundle_survives_shared_hardlinks() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let proj = root.join("mixo");
    make_project(&proj, "mixo");
    build(&proj);
    // Force real incremental hardlinks inside deps (Cargo 1.95 behavior) and
    // keep a user candidate at the target root.
    let out = cargo(&proj, &["test", "--no-run"]);
    assert!(out.status.success());
    let user_bin = proj.join("target/debug/mixo-candidate");
    fs::write(&user_bin, b"candidate").unwrap();

    let snap = scan_root(&root);
    let profile = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "rust_profile_artifacts" && a.cleanable)
        .expect("profile asset")
        .id
        .clone();
    let incremental: Vec<String> = snap.candidates.keys().cloned().collect();
    assert!(!incremental.is_empty());
    let mut selected = incremental;
    selected.push(profile);

    let policy = ProtectionPolicy::default();
    let live = muxlayer_cleanup::rustmod::cargo_version().unwrap_or_default();
    let plan = create_plan(&CreatePlanInput {
        plan_id: "p-mix",
        scan_id: "scan-profile",
        generation: 1,
        confirm_token: "tok",
        selected_ids: &selected,
        candidates: &snap.candidates,
        asset_candidates: &snap.asset_candidates,
        worktrees: &snap.worktrees,
        policy: &policy,
        authorized_roots: &snap.authorized_roots,
        now_ms: now_ms(),
        ttl_ms: 60_000,
        cargo_verified: true,
        live_cargo_version: &live,
        allowed_global_trees: &[],
        live_global_env: None,
    })
    .unwrap();
    assert_eq!(plan.items.len(), selected.len() - 1);
    assert_eq!(plan.asset_items.len(), 1);

    let cancel = || false;
    let mut progress = |_| {};
    let mut opts = ExecuteOptions {
        policy: &policy,
        authorized_roots: &snap.authorized_roots,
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
    let report = execute_plan(&plan, &mut opts).unwrap();
    assert_eq!(report.status, PlanState::Completed, "{report:?}");
    assert!(!proj.join("target/debug/deps").exists());
    assert!(user_bin.exists());
    build(&proj);
    let run = Command::new(proj.join("target/debug/mixo"))
        .output()
        .unwrap();
    assert!(run.status.success());
}

#[test]
fn empty_generated_dirs_do_not_block_profile_bundle() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let proj = root.join("plain");
    fs::create_dir_all(proj.join("src")).unwrap();
    fs::write(
        proj.join("Cargo.toml"),
        "[package]
name = \"plain\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        proj.join("src/main.rs"),
        "fn main() { println!(\"plain\"); }\n",
    )
    .unwrap();
    build(&proj);
    // Default Cargo build creates empty build/ and examples/ directories.
    let snap = scan_root(&root);
    let asset = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "rust_profile_artifacts" && a.cleanable)
        .expect("profile bundle must stay cleanable when build/ is empty");
    assert!(asset.targets.iter().any(|t| t.path.ends_with("/deps")));
    assert!(!asset.targets.iter().any(|t| t.path.ends_with("/build")));
}

fn shapes_cleanable(snap: &muxlayer_cleanup::types::ScanSnapshot) -> bool {
    snap.asset_candidates.values().any(|a| {
        a.kind == "rust_profile_artifacts"
            && a.cleanable
            && a.path.ends_with("/shapes/target/debug")
    })
}

fn shapes_block_reasons(snap: &muxlayer_cleanup::types::ScanSnapshot) -> String {
    snap.projects
        .iter()
        .find(|p| p.name == "shapes")
        .and_then(|p| p.rust.as_ref())
        .map(|r| {
            r.profiles
                .iter()
                .flat_map(|pr| pr.rows.clone())
                .flat_map(|row| row.reasons)
                .collect::<Vec<_>>()
                .join(" | ")
        })
        .unwrap_or_default()
}

#[test]
fn deps_artifacts_require_fingerprint_and_hardlink_ownership_evidence() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let proj = root.join("shapes");
    make_project(&proj, "shapes");
    build(&proj);
    let deps = proj.join("target/debug/deps");

    // A real Cargo 1.95 macOS build (dot rcgu objects hardlinked into deps,
    // root outputs, fingerprint dirs) is recognized from real evidence.
    let snap = scan_root(&root);
    assert!(
        shapes_cleanable(&snap),
        "real build must be cleanable: {}",
        shapes_block_reasons(&snap)
    );

    // A file that only looks like an artifact (matching name shape, unknown
    // hash not present in any .fingerprint unit) must NOT be trusted.
    fs::write(deps.join("shapes-bbbbbbbbbbbbbbbb.rlib"), b"fake").unwrap();
    let snap = scan_root(&root);
    let reasons = shapes_block_reasons(&snap);
    assert!(!shapes_cleanable(&snap));
    assert!(
        reasons.contains("哈希无法与 .fingerprint"),
        "unexpected reasons: {reasons}"
    );
    fs::remove_file(deps.join("shapes-bbbbbbbbbbbbbbbb.rlib")).unwrap();

    // A structurally valid dSYM bundle whose crate-hash matches a verified
    // fingerprint unit is accepted.
    let fp = proj.join("target/debug/.fingerprint/shapes-aaaaaaaaaaaaaaaa");
    fs::create_dir_all(&fp).unwrap();
    fs::write(fp.join("lib-shapes"), b"x").unwrap();
    fs::write(
        fp.join("lib-shapes.json"),
        r#"{"rustc":1,"features":"[]","declared_features":"[]","target":2,"profile":3,"path":4,"deps":[],"local":[],"rustflags":[]}"#,
    )
    .unwrap();
    let dsym_root = deps.join("shapes-aaaaaaaaaaaaaaaa.dSYM");
    let dsym = dsym_root.join("Contents/Resources/DWARF");
    fs::create_dir_all(&dsym).unwrap();
    fs::create_dir_all(dsym_root.join("Contents/Resources/Relocations/aarch64")).unwrap();
    fs::write(
        dsym_root.join("Contents/Info.plist"),
        b"<?xml version=\"1.0\"?>\n<plist version=\"1.0\"><dict/></plist>\n",
    )
    .unwrap();
    let mut dwarf = vec![0u8; 32];
    dwarf[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
    dwarf[12..16].copy_from_slice(&10u32.to_le_bytes());
    fs::write(dsym.join("shapes-aaaaaaaaaaaaaaaa"), &dwarf).unwrap();
    fs::write(
        dsym_root.join("Contents/Resources/Relocations/aarch64/shapes-aaaaaaaaaaaaaaaa.yml"),
        b"---\ntriple: arm64\n",
    )
    .unwrap();
    let snap = scan_root(&root);
    assert!(
        shapes_cleanable(&snap),
        "matched valid dSYM should not block: {}",
        shapes_block_reasons(&snap)
    );

    // A dot rcgu object with a matching hash but without a hardlink into a
    // verified incremental session has no ownership evidence and is rejected.
    fs::write(
        deps.join("shapes-aaaaaaaaaaaaaaaa.00ct18dpd8ipeud0tzyup01ni.0qqfkx0.rcgu.o"),
        b"o",
    )
    .unwrap();
    let snap = scan_root(&root);
    let reasons = shapes_block_reasons(&snap);
    assert!(!shapes_cleanable(&snap));
    assert!(
        reasons.contains("未与已验证增量会话硬链接"),
        "unexpected reasons: {reasons}"
    );
}
