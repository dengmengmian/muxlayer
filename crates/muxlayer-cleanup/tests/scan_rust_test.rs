use std::fs;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::SystemTime;

use muxlayer_cleanup::scan::{scan, ScanOptions};
use muxlayer_cleanup::types::{
    BuildState, ProjectKind, ProjectStatus, ProtectionRule, RowKind, RowStatus, ScanState,
};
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

fn cargo_cmd(dir: &Path, args: &[&str]) -> Command {
    let mut cmd = Command::new("cargo");
    cmd.args(args)
        .current_dir(dir)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_BUILD_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        // Isolate from user cargo config (sccache wrapper rejects incremental).
        .env("CARGO_BUILD_RUSTC_WRAPPER", "")
        .env("CARGO_INCREMENTAL", "1");
    cmd
}

fn cargo_build(dir: &Path) {
    let out = cargo_cmd(dir, &["build"]).output().unwrap();
    assert!(
        out.status.success(),
        "cargo build failed in {}: {}",
        dir.display(),
        String::from_utf8_lossy(&out.stderr)
    );
}

fn make_cargo_project(dir: &Path, name: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
    )
    .unwrap();
    fs::write(
        dir.join("src/main.rs"),
        format!("fn main() {{ println!(\"{name}\"); }}\n#[cfg(test)] mod tests {{ #[test] fn t() {{ assert!(true); }} }}\n"),
    )
    .unwrap();
    fs::write(dir.join("build.rs"), "fn main() {}\n").unwrap();
}

fn rule(id: &str, kind: &str, value: &str) -> ProtectionRule {
    ProtectionRule {
        id: id.into(),
        kind: kind.into(),
        value: value.into(),
        note: None,
    }
}

fn opts(roots: Vec<PathBuf>, rules: Vec<ProtectionRule>, keep_days: u32) -> ScanOptions {
    ScanOptions {
        scan_id: "scan-test".into(),
        generation: 1,
        roots,
        authorized_roots: None,
        user_rules: rules,
        extra_protected: Vec::new(),
        keep_days,
        now_ms: now_ms(),
        scan_concurrency: 2,
        active_tasks: Vec::new(),
        global_cache_env: None,
        discover_authorized_roots: false,
        home_dir: None,
    }
}

fn run_scan(options: &ScanOptions) -> muxlayer_cleanup::types::ScanSnapshot {
    let mut progress_count = 0usize;
    let snap = scan(options, &|| false, &mut |_| progress_count += 1);
    assert!(progress_count > 0, "scan must report progress");
    snap
}

#[test]
fn workspace_custom_dirs_shared_target_and_nested_projects() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);

    // Workspace with two members.
    let ws = root.join("ws");
    fs::create_dir_all(ws.join("crates/a/src")).unwrap();
    fs::create_dir_all(ws.join("crates/b/src")).unwrap();
    fs::write(
        ws.join("Cargo.toml"),
        "[workspace]\nmembers = [\"crates/a\", \"crates/b\"]\nresolver = \"2\"\n",
    )
    .unwrap();
    fs::write(
        ws.join("crates/a/Cargo.toml"),
        "[package]\nname = \"ws-a\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(ws.join("crates/a/src/lib.rs"), "pub fn a() -> i32 { 1 }\n").unwrap();
    fs::write(
        ws.join("crates/b/Cargo.toml"),
        "[package]\nname = \"ws-b\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(
        ws.join("crates/b/src/main.rs"),
        "fn main() { println!(\"b\"); }\n",
    )
    .unwrap();
    cargo_build(&ws);

    // Custom target-dir + custom build-dir.
    let custom = root.join("custom");
    make_cargo_project(&custom, "custom-demo");
    fs::create_dir_all(custom.join(".cargo")).unwrap();
    fs::write(
        custom.join(".cargo/config.toml"),
        "[build]\ntarget-dir = \"my-target\"\nbuild-dir = \"my-build\"\n",
    )
    .unwrap();
    cargo_build(&custom);

    // Two projects sharing the same target/build directory.
    let shared_target = root.join("shared-target");
    let shared_build = root.join("shared-build");
    for name in ["shared1", "shared2"] {
        let dir = root.join(name);
        make_cargo_project(&dir, name);
        fs::create_dir_all(dir.join(".cargo")).unwrap();
        fs::write(
            dir.join(".cargo/config.toml"),
            format!(
                "[build]\ntarget-dir = \"{}\"\nbuild-dir = \"{}\"\n",
                shared_target.display(),
                shared_build.display()
            ),
        )
        .unwrap();
        cargo_build(&dir);
    }

    // Nested node packages (no workspace config): parent must exclude child dir.
    let mono = root.join("mono");
    fs::create_dir_all(mono.join("src")).unwrap();
    fs::create_dir_all(mono.join("packages/child/src")).unwrap();
    fs::write(mono.join("package.json"), "{\"name\":\"mono\"}\n").unwrap();
    fs::write(mono.join("src/index.js"), vec![b'a'; 4096]).unwrap();
    fs::write(
        mono.join("packages/child/package.json"),
        "{\"name\":\"child\"}\n",
    )
    .unwrap();
    fs::write(mono.join("packages/child/src/index.js"), vec![b'b'; 32768]).unwrap();

    let options = opts(vec![root.clone()], vec![], 0);
    let snap = run_scan(&options);
    assert_eq!(snap.state, ScanState::Completed);
    assert!(snap.errors.samples.is_empty(), "errors: {:?}", snap.errors);

    let paths: Vec<&str> = snap.projects.iter().map(|p| p.path.as_str()).collect();
    assert!(paths.contains(&custom.to_str().unwrap()));
    assert!(paths.contains(&ws.to_str().unwrap()));
    assert!(paths.contains(&mono.to_str().unwrap()));
    assert!(
        !paths
            .iter()
            .any(|p| p.contains("crates/a") || p.contains("crates/b")),
        "workspace members must not be listed as separate projects: {paths:?}"
    );

    // Invariants across all projects.
    for p in &snap.projects {
        assert_eq!(
            p.total_bytes,
            p.build_bytes + p.source_bytes + p.deps_bytes + p.other_bytes,
            "component sum for {}",
            p.name
        );
    }
    let sum_total: u64 = snap.projects.iter().map(|p| p.total_bytes).sum();
    let sum_cleanable: u64 = snap.projects.iter().map(|p| p.cleanable_bytes).sum();
    let sum_cand: u64 = snap
        .candidates
        .values()
        .map(|c| c.reclaimable_bytes)
        .sum::<u64>()
        + snap
            .asset_candidates
            .values()
            .filter(|a| a.cleanable)
            .map(|a| a.reclaimable_bytes)
            .sum::<u64>();
    let cleanable_assets = snap
        .asset_candidates
        .values()
        .filter(|a| a.cleanable)
        .count();
    assert_eq!(snap.totals.total_bytes, sum_total);
    assert_eq!(snap.totals.cleanable_bytes, sum_cleanable);
    assert_eq!(sum_cleanable, sum_cand);
    assert_eq!(
        snap.totals.cleanable_candidates,
        snap.candidates.len() + cleanable_assets
    );
    assert!(snap.candidates.len() >= 2);
    for c in snap.candidates.values() {
        assert_eq!(c.allocated_bytes, c.snapshot.allocated_bytes);
        let expected_reclaimable: u64 = c
            .snapshot
            .files
            .iter()
            .filter(|f| f.nlink <= 1)
            .map(|f| f.blocks * 512)
            .sum();
        assert_eq!(c.reclaimable_bytes, expected_reclaimable);
        assert_eq!(
            c.reclaimable_bytes + c.shared_hardlink_bytes,
            c.allocated_bytes
        );
        assert_eq!(c.files, c.snapshot.files.len() as u64);
        assert!(c.default_selected, "keepDays=0 preselects cleanable units");
        assert_eq!(c.evidence_level, "RUNTIME_VERIFIED");
    }

    // Workspace root merged, members not separate.
    let ws_proj = snap.projects.iter().find(|p| p.name == "ws").unwrap();
    assert_eq!(ws_proj.kind, ProjectKind::Rust);
    assert!(ws_proj.is_workspace);
    assert!(
        ws_proj.cleanable_count >= 1,
        "workspace built units should be cleanable"
    );
    assert!(ws_proj.build_bytes > 0);

    // Custom dirs discovered with two locks.
    let custom_proj = snap.projects.iter().find(|p| p.name == "custom").unwrap();
    let rust = custom_proj.rust.as_ref().unwrap();
    assert!(rust.custom_dir);
    assert!(rust.target_dir.as_ref().unwrap().ends_with("my-target"));
    assert!(rust.build_dir.as_ref().unwrap().ends_with("my-build"));
    assert!(!rust.same_dir);
    assert!(custom_proj.cleanable_count >= 1);
    let custom_cand = snap
        .candidates
        .values()
        .find(|c| c.project_id == custom_proj.id)
        .unwrap();
    assert!(custom_cand.target_lock.is_some());
    assert_ne!(
        custom_cand.target_lock.as_ref().unwrap().path,
        custom_cand.lock.path
    );

    // Shared target dirs are protected for both projects.
    let shared1 = snap.projects.iter().find(|p| p.name == "shared1").unwrap();
    let shared2 = snap.projects.iter().find(|p| p.name == "shared2").unwrap();
    for p in [shared1, shared2] {
        let r = p.rust.as_ref().unwrap();
        assert!(r.shared, "{} must be flagged shared", p.name);
        assert_eq!(p.cleanable_count, 0);
        assert_eq!(p.status, ProjectStatus::Protected);
        assert!(p
            .protected_reasons
            .iter()
            .any(|s| s.contains("共享构建目录")));
        assert!(!snap.candidates.values().any(|c| c.project_id == p.id));
    }

    // Nested node project is not double counted in the parent.
    let mono_proj = snap
        .projects
        .iter()
        .find(|p| p.path == mono.to_str().unwrap())
        .unwrap();
    let child_proj = snap
        .projects
        .iter()
        .find(|p| p.path.ends_with("packages/child"))
        .unwrap();
    assert_eq!(mono_proj.kind, ProjectKind::Node);
    assert_eq!(child_proj.kind, ProjectKind::Node);
    assert!(child_proj.total_bytes >= 32768);
    assert!(
        mono_proj.total_bytes < child_proj.total_bytes,
        "parent must not include child project bytes: parent={} child={}",
        mono_proj.total_bytes,
        child_proj.total_bytes
    );
    assert_eq!(mono_proj.cleanable_count, 0);

    // Stable IDs across scans.
    let mut options2 = options.clone();
    options2.scan_id = "scan-test-2".into();
    options2.generation = 2;
    let snap2 = run_scan(&options2);
    for p in &snap.projects {
        let p2 = snap2.projects.iter().find(|x| x.path == p.path).unwrap();
        assert_eq!(p.id, p2.id, "project id must be stable");
    }
    for id in snap.candidates.keys() {
        assert!(
            snap2.candidates.contains_key(id),
            "candidate id must be stable"
        );
    }

    // Overlapping roots merge to the ancestor.
    let overlap = opts(vec![root.clone(), ws.clone()], vec![], 0);
    let snap_overlap = run_scan(&overlap);
    assert_eq!(snap_overlap.roots, vec![root.to_string_lossy().to_string()]);
    assert_eq!(
        snap_overlap
            .projects
            .iter()
            .filter(|p| p.name == "ws")
            .count(),
        1
    );
}

#[test]
fn excludes_protections_permission_errors_and_symlinks() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp).join("root");
    fs::create_dir_all(&root).unwrap();
    let app = root.join("app");
    make_cargo_project(&app, "guard-app");
    cargo_build(&app);
    fs::write(app.join(".env"), "SECRET=1\n").unwrap();

    // Marker inside node_modules/target must not create projects.
    fs::create_dir_all(app.join("node_modules/pkg")).unwrap();
    fs::write(app.join("node_modules/pkg/package.json"), "{}\n").unwrap();
    fs::create_dir_all(app.join("target/fake-project")).unwrap();
    fs::write(
        app.join("target/fake-project/Cargo.toml"),
        "[package]\nname=\"fake\"\n",
    )
    .unwrap();

    // Symlink to outside repo and outside big file: never followed.
    let outside = base(&tmp).join("outside");
    make_cargo_project(&outside, "outside-proj");
    fs::write(outside.join("big.bin"), vec![7u8; 32 * 1024 * 1024]).unwrap();
    symlink(&outside, app.join("linked-outside")).unwrap();
    symlink(outside.join("big.bin"), app.join("link-file.bin")).unwrap();

    // Unreadable directory produces permission_denied (never treated as empty).
    let locked_dir = root.join("locked-dir");
    fs::create_dir_all(&locked_dir).unwrap();
    fs::write(locked_dir.join("package.json"), "{}\n").unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o000)).unwrap();
    }

    let snap = run_scan(&opts(vec![root.clone()], vec![], 0));
    assert_eq!(snap.state, ScanState::Completed);
    let paths: Vec<&str> = snap.projects.iter().map(|p| p.path.as_str()).collect();
    assert!(!paths.iter().any(|p| p.contains("linked-outside")));
    assert!(!paths.iter().any(|p| p.contains("node_modules")));
    assert!(!paths.iter().any(|p| p.contains("target/fake-project")));
    assert!(!paths.iter().any(|p| p.contains("outside")));
    assert!(
        snap.errors.permission_denied >= 1,
        "errors: {:?}",
        snap.errors
    );
    assert!(snap.incomplete);

    let app_proj = snap
        .projects
        .iter()
        .find(|p| p.path == app.to_str().unwrap())
        .unwrap();
    assert!(
        app_proj.total_bytes < 16 * 1024 * 1024,
        "sizes must not follow symlinks to 32MB outside file: {}",
        app_proj.total_bytes
    );
    assert!(app_proj.cleanable_count >= 1);
    for c in snap.candidates.values() {
        assert!(!c.unit_path.contains(".env"));
        assert!(!c.unit_path.contains("outside"));
    }

    // Restore permissions before the TempDir is cleaned up.
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&locked_dir, fs::Permissions::from_mode(0o755)).unwrap();
    }

    // Excluding target dir removes candidates and its build bytes.
    let excluded_target = app.join("target");
    let snap_excl = run_scan(&opts(
        vec![root.clone()],
        vec![rule("ex1", "exclude", excluded_target.to_str().unwrap())],
        0,
    ));
    assert!(snap_excl.candidates.is_empty());
    let app_excl = snap_excl
        .projects
        .iter()
        .find(|p| p.path == app.to_str().unwrap())
        .unwrap();
    assert_eq!(app_excl.cleanable_count, 0);
    assert_eq!(app_excl.build_bytes, 0);

    // Protecting the project path blocks candidates and marks it protected.
    let snap_prot = run_scan(&opts(
        vec![root.clone()],
        vec![rule("p1", "path", app.to_str().unwrap())],
        0,
    ));
    assert!(snap_prot.candidates.is_empty());
    let app_prot = snap_prot
        .projects
        .iter()
        .find(|p| p.path == app.to_str().unwrap())
        .unwrap();
    assert_eq!(app_prot.status, ProjectStatus::Protected);
    assert_eq!(app_prot.cleanable_count, 0);
}

#[test]
fn rust_rows_unknown_content_final_binary_and_protected_categories() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let proj = root.join("rowproj");
    make_cargo_project(&proj, "rowproj");
    cargo_build(&proj);

    // Put an unknown file inside one real incremental session; that unit must
    // become non-cleanable (whole unit preserved) while its siblings stay cleanable.
    let incremental = proj.join("target/debug/incremental");
    let mut session_dirs: Vec<PathBuf> = Vec::new();
    for crate_entry in fs::read_dir(&incremental).unwrap() {
        let crate_entry = crate_entry.unwrap();
        if !crate_entry.file_type().unwrap().is_dir() {
            continue;
        }
        for sess in fs::read_dir(crate_entry.path()).unwrap() {
            let sess = sess.unwrap();
            if sess.file_type().unwrap().is_dir() {
                session_dirs.push(sess.path());
            }
        }
    }
    session_dirs.sort();
    assert!(
        session_dirs.len() >= 2,
        "two crates (app + build script) expected"
    );
    fs::write(session_dirs[0].join("user-notes.txt"), b"my notes").unwrap();
    // Manual file at profile root and manual unknown dir.
    fs::write(proj.join("target/debug/my-notes.txt"), b"keep").unwrap();
    fs::create_dir_all(proj.join("target/debug/extra-dir")).unwrap();
    fs::write(proj.join("target/debug/extra-dir/data.bin"), b"keep").unwrap();
    fs::write(proj.join(".env"), "A=1").unwrap();

    let snap = run_scan(&opts(vec![root.clone()], vec![], 0));
    let p = snap
        .projects
        .iter()
        .find(|p| p.path == proj.to_str().unwrap())
        .unwrap();
    let rust = p.rust.as_ref().unwrap();
    assert!(
        rust.cargo_version_verified,
        "local cargo should be a verified capability version"
    );
    assert_eq!(rust.build_state, BuildState::Idle);
    let rows: Vec<&muxlayer_cleanup::types::RustRow> =
        rust.profiles.iter().flat_map(|pr| pr.rows.iter()).collect();

    // Unknown-content session unit is retained, not a candidate.
    let dirty_unit = session_dirs[0].to_str().unwrap();
    let dirty_row = rows
        .iter()
        .find(|r| r.path == dirty_unit)
        .expect("row for modified unit");
    assert_ne!(dirty_row.status, RowStatus::Cleanable);
    assert!(dirty_row.candidate_id.is_none());
    assert!(dirty_row.reasons.iter().any(|r| r.contains("保留")));
    assert!(!snap.candidates.values().any(|c| c.unit_path == dirty_unit));

    // Sibling unit remains cleanable.
    assert!(snap.candidates.values().any(|c| c.unit_path != dirty_unit));

    // Final binary and manual root files are protected rows.
    assert!(rows.iter().any(|r| r.kind == RowKind::Binary
        && r.status == RowStatus::Protected
        && r.name == "rowproj"));
    assert!(rows.iter().any(|r| r.kind == RowKind::Unknown
        && r.status == RowStatus::Protected
        && r.name == "my-notes.txt"
        && r.path.ends_with("target/debug/my-notes.txt")));
    assert!(rows.iter().any(|r| r.kind == RowKind::Unknown
        && r.status == RowStatus::Protected
        && r.name == "extra-dir"));
    assert!(rows
        .iter()
        .any(|r| r.kind == RowKind::Deps && r.status == RowStatus::Stat));
    assert!(rows
        .iter()
        .any(|r| r.kind == RowKind::Fingerprint && r.status == RowStatus::Stat));

    // Protecting the profile dir blocks every incremental unit.
    let profile = proj.join("target/debug");
    let snap2 = run_scan(&opts(
        vec![root.clone()],
        vec![rule("pt", "path", profile.to_str().unwrap())],
        0,
    ));
    assert!(snap2.candidates.is_empty());
    let p2 = snap2
        .projects
        .iter()
        .find(|p| p.path == proj.to_str().unwrap())
        .unwrap();
    assert_eq!(p2.status, ProjectStatus::Protected);
    assert_eq!(p2.cleanable_count, 0);
}

#[test]
fn component_classification_and_hardlink_dedupe() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let proj = root.join("web");
    fs::create_dir_all(proj.join("src")).unwrap();
    fs::create_dir_all(proj.join("node_modules/pkg")).unwrap();
    fs::create_dir_all(proj.join("dist")).unwrap();
    fs::write(proj.join("package.json"), "{}\n").unwrap();
    fs::write(proj.join("src/main.js"), vec![b'm'; 8192]).unwrap();
    fs::hard_link(proj.join("src/main.js"), proj.join("src/copy.js")).unwrap();
    fs::write(proj.join("node_modules/pkg/index.js"), vec![b'n'; 16384]).unwrap();
    fs::write(proj.join("dist/bundle.js"), vec![b'd'; 65536]).unwrap();

    let snap = run_scan(&opts(vec![root], vec![], 0));
    let p = snap.projects.iter().find(|p| p.name == "web").unwrap();
    assert_eq!(p.kind, ProjectKind::Node);
    assert!(p.deps_bytes >= 16384);
    assert!(p.build_bytes >= 65536);
    assert!(
        p.source_bytes < 2 * 8192,
        "hardlink duplicate must be counted once: {}",
        p.source_bytes
    );
    // R2: a real node_modules with package.json is a project-level candidate
    // (requires reinstall; never default selected).
    assert_eq!(p.cleanable_count, 1);
    assert!(p.cleanable_bytes > 0);
    let asset = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "node_modules")
        .expect("node_modules asset");
    assert!(!asset.default_selected);
    assert!(asset.requires_reinstall);
    assert_eq!(
        p.total_bytes,
        p.build_bytes + p.source_bytes + p.deps_bytes + p.other_bytes
    );
}

#[test]
fn cancellation_is_observed_and_reports_cancelled_state() {
    let tmp = TempDir::new().unwrap();
    let base = base(&tmp);
    let r1 = base.join("r1");
    let r2 = base.join("r2");
    fs::create_dir_all(&r1).unwrap();
    fs::create_dir_all(&r2).unwrap();
    fs::write(r1.join("package.json"), "{}\n").unwrap();
    fs::write(r2.join("package.json"), "{}\n").unwrap();
    let cancelled = Arc::new(AtomicBool::new(false));
    let c = cancelled.clone();
    let mut first = true;
    let snapshot = scan(
        &opts(vec![r1, r2], vec![], 0),
        &move || cancelled.load(Ordering::Relaxed),
        &mut |progress| {
            if progress.phase == "discovering" && first {
                first = false;
                c.store(true, Ordering::Relaxed);
            }
        },
    );
    assert_eq!(snapshot.state, ScanState::Cancelled);
    assert!(snapshot.projects.is_empty());
    assert!(snapshot.candidates.is_empty());
}

#[test]
fn project_rust_toolchain_file_never_triggers_install_and_stays_readonly() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let proj = root.join("pinned");
    make_cargo_project(&proj, "pinned");
    // A channel that does not exist locally. If probes honored this file,
    // rustup would attempt to download/switch and corrupt the user toolchain.
    fs::write(
        proj.join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"nightly-2099-01-01\"\n",
    )
    .unwrap();
    cargo_build(&proj);
    let snap = run_scan(&opts(vec![root.clone()], vec![], 0));
    let p = snap.projects.iter().find(|p| p.name == "pinned").unwrap();
    let rust = p.rust.as_ref().expect("rust analysis present");
    assert!(
        rust.error.is_none(),
        "pinned probe must still use active toolchain: {:?}",
        rust.error
    );
    let active = muxlayer_cleanup::rustmod::cargo_version().expect("active cargo version");
    assert_eq!(rust.cargo_version, active);
    assert_eq!(rust.cleanable_count, 0, "pinned project cleanup disabled");
    assert_eq!(rust.profile_cleanable_count, 0);
    assert!(snap.candidates.is_empty());
    assert!(rust
        .build_state_reasons
        .iter()
        .any(|r| r.contains("rust-toolchain")));
}

#[test]
fn personal_target_and_build_dirs_in_plain_git_repo_are_not_build_bytes() {
    let tmp = TempDir::new().unwrap();
    let root = base(&tmp);
    let repo = root.join("notes");
    fs::create_dir_all(repo.join(".git")).unwrap();
    fs::create_dir_all(repo.join("target")).unwrap();
    fs::create_dir_all(repo.join("build")).unwrap();
    fs::write(repo.join("README.md"), "notes\n").unwrap();
    fs::write(repo.join("target/private.txt"), vec![b'a'; 8192]).unwrap();
    fs::write(repo.join("build/private.txt"), vec![b'b'; 4096]).unwrap();

    let snap = run_scan(&opts(vec![root], vec![], 0));
    let p = snap.projects.iter().find(|p| p.name == "notes").unwrap();
    assert_eq!(p.build_bytes, 0, "personal target/build must not count as build");
    assert!(p.source_bytes >= 8192 + 4096);
    assert!(snap.candidates.is_empty());
    assert!(snap.asset_candidates.values().all(|a| !a.cleanable));
}
