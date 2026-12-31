//! R2.2-B build-unit level Rust artifact cleanup: mixed directories with
//! unknown/protected files must keep those files intact while verified Cargo
//! build units are still cleaned and rebuilt.

use std::fs;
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
    let mut cmd = Command::new("cargo");
    cmd.args(args)
        .current_dir(dir)
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_BUILD_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .env("CARGO_BUILD_RUSTC_WRAPPER", "")
        .env("CARGO_INCREMENTAL", "1");
    cmd.output().unwrap()
}

fn build_ok(dir: &Path, args: &[&str]) -> String {
    let out = cargo(dir, args);
    assert!(
        out.status.success(),
        "cargo {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

fn make_workspace(dir: &Path) {
    fs::create_dir_all(dir.join("app/src/bin")).unwrap();
    fs::create_dir_all(dir.join("app/tests")).unwrap();
    fs::create_dir_all(dir.join("corelib/src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"corelib\", \"app\"]\n",
    )
    .unwrap();
    fs::write(
        dir.join("corelib/Cargo.toml"),
        "[package]\nname = \"corelib\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[features]\nextra = []\n",
    )
    .unwrap();
    fs::write(
        dir.join("corelib/src/lib.rs"),
        "pub fn twice(x: i32) -> i32 { x * 2 }\n#[cfg(feature = \"extra\")]\npub fn extra() -> i32 { 7 }\n#[cfg(test)]\nmod tests { #[test]\n fn t() { assert_eq!(super::twice(2), 4); } }\n",
    )
    .unwrap();
    fs::write(
        dir.join("app/Cargo.toml"),
        "[package]\nname = \"app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\ncorelib = { path = \"../corelib\" }\n",
    )
    .unwrap();
    fs::write(
        dir.join("app/src/main.rs"),
        "fn main() { println!(\"app-ok {}\", corelib::twice(3)); }\n",
    )
    .unwrap();
    fs::write(
        dir.join("app/src/bin/tool.rs"),
        "fn main() { println!(\"tool-ok\"); }\n",
    )
    .unwrap();
    fs::write(
        dir.join("app/tests/integ.rs"),
        "#[test]\nfn it_works() { assert_eq!(corelib::twice(5), 10); }\n",
    )
    .unwrap();
    fs::write(
        dir.join("app/build.rs"),
        "fn main() { println!(\"cargo:rerun-if-changed=build.rs\"); }\n",
    )
    .unwrap();
}

fn scan_root(root: &Path) -> ScanSnapshot {
    let options = ScanOptions {
        scan_id: "r22-unit".into(),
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
        plan_id: "p-r22",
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

/// List all top-level entries (names) in a directory, sorted.
fn top_names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = fs::read_dir(dir)
        .map(|it| {
            it.flatten()
                .map(|e| e.file_name().to_string_lossy().to_string())
                .collect()
        })
        .unwrap_or_default();
    v.sort();
    v
}

#[test]
fn mixed_profile_units_clean_verified_build_while_unknown_files_survive_and_rebuild() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let proj = root.join("ws");
    make_workspace(&proj);
    build_ok(&proj, &["build"]);
    build_ok(&proj, &["test", "--no-run"]);

    let deps = proj.join("target/debug/deps");
    assert!(deps.is_dir(), "deps dir must exist after build");

    // Unknown / protected user content inside the generated deps directory:
    // these must never be deleted and must not block cleaning verified units.
    let user_bin = deps.join("my-candidate");
    let user_o = deps.join("user-object.o");
    let user_rmeta = deps.join("user-notes.rmeta");
    let user_env = deps.join(".env");
    let fake_rlib = deps.join("app-bbbbbbbbbbbbbbbb.rlib");
    fs::write(&user_bin, b"user candidate bytes").unwrap();
    fs::write(&user_o, b"user object").unwrap();
    fs::write(&user_rmeta, b"user notes").unwrap();
    fs::write(&user_env, b"SECRET=keep").unwrap();
    fs::write(&fake_rlib, b"not a cargo artifact").unwrap();

    let snap = scan_root(&root);
    let unit_asset = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "rust_build_artifacts" && a.cleanable)
        .unwrap_or_else(|| {
            panic!(
                "expected a cleanable rust_build_artifacts asset; assets: {:?}",
                snap.asset_candidates
                    .values()
                    .map(|a| (a.kind.clone(), a.cleanable, a.reasons.clone()))
                    .collect::<Vec<_>>()
            )
        });
    // The whole-profile bundle asset must stay blocked by the unknown files.
    assert!(
        !snap
            .asset_candidates
            .values()
            .any(|a| a.kind == "rust_profile_artifacts" && a.cleanable),
        "bundle must stay blocked when unknown files are present"
    );

    // Unit model: verified units carry exact entries; unknown names are excluded.
    assert!(!unit_asset.units.is_empty());
    assert!(unit_asset
        .unit_roots
        .iter()
        .any(|r| r.path.ends_with("/deps")));
    assert!(unit_asset
        .unit_roots
        .iter()
        .any(|r| r.path.ends_with("/.fingerprint")));
    assert!(
        unit_asset
            .unit_roots
            .iter()
            .any(|r| r.path.ends_with("/build")),
        "build-script output dir should be part of a verified unit"
    );
    for u in &unit_asset.units {
        for e in &u.entries {
            assert_ne!(e.rel_path, "my-candidate");
            assert_ne!(e.rel_path, "user-object.o");
            assert_ne!(e.rel_path, "user-notes.rmeta");
            assert_ne!(e.rel_path, ".env");
            assert_ne!(e.rel_path, "app-bbbbbbbbbbbbbbbb.rlib");
        }
    }
    assert!(
        unit_asset.residual_unknown_files >= 4,
        "{}",
        unit_asset.residual_unknown_files
    );
    assert!(unit_asset.residual_protected_files >= 1);
    assert!(unit_asset
        .reasons
        .iter()
        .any(|r| r.contains("无法整体清理")));
    // Rust page row exists with matching candidate id and unit count.
    let row = snap
        .projects
        .iter()
        .filter_map(|p| p.rust.as_ref())
        .flat_map(|r| r.profiles.iter())
        .flat_map(|pr| pr.rows.iter())
        .find(|row| row.kind == muxlayer_cleanup::types::RowKind::UnitArtifacts)
        .expect("unit artifacts row");
    assert_eq!(row.candidate_id.as_deref(), Some(unit_asset.id.as_str()));
    assert_eq!(row.unit_count, unit_asset.units.len());
    assert_eq!(row.status, muxlayer_cleanup::types::RowStatus::Cleanable);
    assert_eq!(row.reclaimable_bytes, unit_asset.reclaimable_bytes);

    let plan = plan_for(&snap, std::slice::from_ref(&unit_asset.id), &root).unwrap();
    assert_eq!(plan.asset_items.len(), 1);
    let report = execute(&plan, &root);
    assert_eq!(report.status, PlanState::Completed, "{report:?}");

    // Every unknown/protected file must survive byte-for-byte.
    assert_eq!(fs::read(&user_bin).unwrap(), b"user candidate bytes");
    assert_eq!(fs::read(&user_o).unwrap(), b"user object");
    assert_eq!(fs::read(&user_rmeta).unwrap(), b"user notes");
    assert_eq!(fs::read(&user_env).unwrap(), b"SECRET=keep");
    assert_eq!(fs::read(&fake_rlib).unwrap(), b"not a cargo artifact");
    assert_eq!(
        top_names(&deps),
        vec![
            ".env".to_string(),
            "app-bbbbbbbbbbbbbbbb.rlib".to_string(),
            "my-candidate".to_string(),
            "user-notes.rmeta".to_string(),
            "user-object.o".to_string(),
        ],
        "only unknown files should remain in deps"
    );

    // Generated roots contain no verified unit artifacts anymore.
    assert!(top_names(&proj.join("target/debug/.fingerprint")).is_empty());
    assert!(top_names(&proj.join("target/debug/build")).is_empty());

    // Final binaries at the profile root stay protected.
    assert!(proj.join("target/debug/app").is_file());
    assert!(proj.join("target/debug/tool").is_file());

    // Rebuild, test and run with the same toolchain.
    build_ok(&proj, &["build"]);
    build_ok(&proj, &["test"]);
    let run = Command::new(proj.join("target/debug/app"))
        .output()
        .unwrap();
    assert!(run.status.success());
    assert!(String::from_utf8_lossy(&run.stdout).contains("app-ok 6"));
    // A second build after the rebuild remains a correct no-op / succeeds.
    build_ok(&proj, &["build"]);
}
fn make_cdylib_project(dir: &Path, name: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        format!(
            "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[lib]\nname = \"{name}_lib\"\ncrate-type = [\"staticlib\", \"cdylib\", \"rlib\"]\n"
        ),
    )
    .unwrap();
    fs::write(
        dir.join("src/lib.rs"),
        "pub fn add(a: i32, b: i32) -> i32 { a + b }\n#[cfg(test)]\nmod tests { #[test]\n fn t() { assert_eq!(super::add(2, 3), 5); } }\n",
    )
    .unwrap();
}

/// cdylib/staticlib crate types emit `<crate>.<cgu>.<tag>.rcgu.o` objects in
/// deps without a fingerprint hash. They are only cleaned when the object
/// itself proves provenance: valid relocatable object + internal `@/<cgu>`
/// path marker matching the filename + the project's workspace root path.
#[test]
fn stale_cgu_objects_require_multi_signal_object_evidence() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let proj = root.join("cdy");
    make_cdylib_project(&proj, "cdy");
    build_ok(&proj, &["build"]);
    let deps = proj.join("target/debug/deps");
    let active: Vec<String> = top_names(&deps)
        .into_iter()
        .filter(|n| {
            let parts: Vec<&str> = n.strip_suffix(".rcgu.o").unwrap_or("").split('.').collect();
            parts.len() == 3 && parts[0] == "cdy_lib"
        })
        .collect();
    assert!(
        !active.is_empty(),
        "expected active-format CGU objects; deps: {:?}",
        top_names(&deps)
    );

    // Negative control 1: name pattern only, arbitrary content.
    let fake = deps.join("cdy_lib.zzzzzzzzzzzzzzzzzzzzzzzzz.0aaaaaa.rcgu.o");
    fs::write(&fake, b"not an object").unwrap();
    // Negative control 2: a real object copied under a different CGU id ->
    // internal `@/<cgu>` marker no longer matches the filename.
    let real_bytes = fs::read(deps.join(&active[0])).unwrap();
    let renamed_cgu = deps.join("cdy_lib.qqqqqqqqqqqqqqqqqqqqqqqqq.0bbbbbb.rcgu.o");
    fs::write(&renamed_cgu, &real_bytes).unwrap();
    // Negative control 3: real object with a crate name that has no verified
    // fingerprint target in this profile.
    let unknown_crate = deps.join("zz_crate_lib.qqqqqqqqqqqqqqqqqqqqqqqqq.0bbbbbb.rcgu.o");
    fs::write(&unknown_crate, &real_bytes).unwrap();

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
                    .map(|row| (row.kind, row.status, row.reasons.clone()))
                    .collect::<Vec<_>>()
            )
        });
    let loose = asset
        .units
        .iter()
        .find(|u| u.kinds == vec!["incremental_object".to_string()])
        .expect("loose incremental object group");
    assert_eq!(loose.evidence_level, "OBJECT_CGU_MARKER");
    assert!(loose.hash.is_none());
    let loose_names: Vec<&str> = loose.entries.iter().map(|e| e.rel_path.as_str()).collect();
    assert!(loose_names.contains(&active[0].as_str()));
    assert!(!loose_names.contains(&"cdy_lib.zzzzzzzzzzzzzzzzzzzzzzzzz.0aaaaaa.rcgu.o"));
    assert!(!loose_names.contains(&"cdy_lib.qqqqqqqqqqqqqqqqqqqqqqqqq.0bbbbbb.rcgu.o"));
    assert!(!loose_names.contains(&"zz_crate_lib.qqqqqqqqqqqqqqqqqqqqqqqqq.0bbbbbb.rcgu.o"));

    let plan = plan_for(&snap, std::slice::from_ref(&asset.id), &root).unwrap();
    let report = execute(&plan, &root);
    assert_eq!(report.status, PlanState::Completed, "{report:?}");

    // Verified active objects are gone; all negative controls survive intact.
    for n in &active {
        assert!(
            !deps.join(n).exists(),
            "verified CGU object {n} should be cleaned"
        );
    }
    assert_eq!(fs::read(&fake).unwrap(), b"not an object");
    assert_eq!(fs::read(&renamed_cgu).unwrap(), real_bytes);
    assert_eq!(fs::read(&unknown_crate).unwrap(), real_bytes);
    // Unhashed cdylib/staticlib outputs remain protected (residual).
    assert!(deps.join("libcdy_lib.dylib").exists() || deps.join("libcdy_lib.a").exists());

    build_ok(&proj, &["build"]);
    build_ok(&proj, &["test"]);
}

#[test]
fn build_script_symlinks_contained_cleaned_escaping_protected() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();

    let make = |dir: &Path, name: &str, escape: bool| {
        fs::create_dir_all(dir.join("src")).unwrap();
        fs::write(
            dir.join("Cargo.toml"),
            format!(
                "[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\nbuild = \"build.rs\"\n"
            ),
        )
        .unwrap();
        fs::write(
            dir.join("src/main.rs"),
            format!("fn main() {{ println!(\"{name}-ok\"); }}\n"),
        )
        .unwrap();
        let link = if escape {
            "out/escape -> ../../escape-target"
        } else {
            "out/inside-link -> inner.txt"
        };
        fs::write(
            dir.join("build.rs"),
            format!(
                "fn main() {{\n let out = std::path::PathBuf::from(std::env::var_os(\"OUT_DIR\").unwrap());\n std::fs::write(out.join(\"inner.txt\"), b\"inner\").unwrap();\n let _ = {link:?};\n std::os::unix::fs::symlink({target:?}, out.join({name:?})).unwrap();\n println!(\"cargo:rerun-if-changed=build.rs\");\n}}\n",
                link = link,
                target = if escape { "../../escape-target" } else { "inner.txt" },
                name = if escape { "escape" } else { "inside-link" },
            ),
        )
        .unwrap();
    };
    make(&root.join("contained"), "contained", false);
    make(&root.join("escaping"), "escaping", true);
    build_ok(&root.join("contained"), &["build"]);
    build_ok(&root.join("escaping"), &["build"]);

    // Force the bundle-blocked path for both profiles by placing an unknown
    // file in each deps dir.
    fs::write(root.join("contained/target/debug/deps/user-keep"), b"keep").unwrap();
    fs::write(root.join("escaping/target/debug/deps/user-keep"), b"keep").unwrap();

    let snap = scan_root(&root);
    let asset_for = |project_suffix: &str| -> String {
        snap.asset_candidates
            .values()
            .find(|a| {
                a.kind == "rust_build_artifacts" && a.cleanable && a.path.contains(project_suffix)
            })
            .unwrap_or_else(|| panic!("expected unit asset for {project_suffix}"))
            .id
            .clone()
    };
    let contained_id = asset_for("/contained/target/debug");
    let escaping_id = asset_for("/escaping/target/debug");

    // The build dir holding the escaping symlink has no verified unit
    // carrying it (the sibling build-script dir without the symlink may).
    let escaping_build = root.join("escaping/target/debug/build");
    let escaping_dir: String = top_names(&escaping_build)
        .into_iter()
        .find(|n| escaping_build.join(n).join("out/escape").is_symlink())
        .expect("escaping out dir with symlink");
    let escaping_asset = &snap.asset_candidates[&escaping_id];
    assert!(
        !escaping_asset
            .units
            .iter()
            .flat_map(|u| u.entries.iter())
            .any(|e| e.root == "build" && e.rel_path == escaping_dir),
        "escaping build dir {escaping_dir} must not be attributed: {:?}",
        escaping_asset
            .units
            .iter()
            .flat_map(|u| u.entries.iter())
            .map(|e| (e.root.clone(), e.rel_path.clone()))
            .collect::<Vec<_>>()
    );

    let plan = plan_for(&snap, &[contained_id, escaping_id], &root).unwrap();
    let report = execute(&plan, &root);
    assert_eq!(report.status, PlanState::Completed, "{report:?}");

    // Contained build dir removed.
    assert!(top_names(&root.join("contained/target/debug/build")).is_empty());
    // Escaping build dir kept fully intact together with its coupled sibling
    // build-script dir (Cargo would otherwise rerun build.rs into the retained
    // OUT_DIR).
    let kept: Vec<String> = top_names(&escaping_build)
        .into_iter()
        .filter(|n| n.starts_with("escaping-"))
        .collect();
    assert!(
        kept.contains(&escaping_dir),
        "escaping build unit dir must remain: {kept:?}"
    );
    assert_eq!(
        kept.len(),
        2,
        "coupled build-script pair must stay protected: {kept:?}"
    );
    assert!(escaping_build
        .join(&escaping_dir)
        .join("out")
        .join("escape")
        .is_symlink());
    // Unknown files survive in both.
    assert_eq!(
        fs::read(root.join("contained/target/debug/deps/user-keep")).unwrap(),
        b"keep"
    );
    assert_eq!(
        fs::read(root.join("escaping/target/debug/deps/user-keep")).unwrap(),
        b"keep"
    );

    build_ok(&root.join("contained"), &["build"]);
    build_ok(&root.join("escaping"), &["build"]);
    let run = Command::new(root.join("escaping/target/debug/escaping"))
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&run.stdout).contains("escaping-ok"));
}

#[test]
fn added_file_after_scan_or_plan_blocks_unit_cleanup_without_deleting() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let proj = root.join("ws");
    make_workspace(&proj);
    build_ok(&proj, &["build"]);
    build_ok(&proj, &["test", "--no-run"]);
    let deps = proj.join("target/debug/deps");
    fs::write(deps.join("first-unknown"), b"u1").unwrap();

    let snap = scan_root(&root);
    let asset_id = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "rust_build_artifacts" && a.cleanable)
        .expect("unit asset")
        .id
        .clone();

    // A new file appearing after the scan invalidates plan creation.
    fs::write(deps.join("second-unknown"), b"u2").unwrap();
    let err =
        plan_for(&snap, std::slice::from_ref(&asset_id), &root).expect_err("plan must be rejected");
    assert_eq!(err.code, "DIR_CHANGED", "{err:?}");
    assert!(deps.join("first-unknown").exists() && deps.join("second-unknown").exists());

    // Remove it -> plan succeeds. Then add a file again after plan creation:
    // execution must skip and delete nothing.
    fs::remove_file(deps.join("second-unknown")).unwrap();
    let snap = scan_root(&root);
    let asset_id = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "rust_build_artifacts" && a.cleanable)
        .expect("unit asset")
        .id
        .clone();
    let plan = plan_for(&snap, &[asset_id], &root).unwrap();
    fs::write(deps.join("third-unknown"), b"u3").unwrap();
    let report = execute(&plan, &root);
    assert_ne!(report.status, PlanState::Completed, "{report:?}");
    assert!(deps.join("first-unknown").exists());
    assert!(deps.join("third-unknown").exists());
    // No verified artifact deleted: deps still has cargo artifacts.
    assert!(
        top_names(&deps)
            .iter()
            .any(|n| n.ends_with(".rlib") || n.ends_with(".rmeta")),
        "verified artifacts must remain when the root changed after planning"
    );
}

#[test]
fn deps_symlinks_user_dirs_and_protected_files_survive_unit_cleanup() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let proj = root.join("ws");
    make_workspace(&proj);
    build_ok(&proj, &["build"]);
    let deps = proj.join("target/debug/deps");
    let outside = root.join("outside-secret.txt");
    fs::write(&outside, b"external data").unwrap();
    let link = deps.join("external-link");
    std::os::unix::fs::symlink(&outside, &link).unwrap();
    let user_dir = deps.join("my-notes-dir");
    fs::create_dir_all(user_dir.join("nested")).unwrap();
    fs::write(user_dir.join("nested/note.txt"), b"note").unwrap();
    fs::write(deps.join(".env"), b"K=V").unwrap();

    let snap = scan_root(&root);
    let asset = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "rust_build_artifacts" && a.cleanable)
        .expect("unit asset");
    assert!(
        asset.residual_protected_files >= 1,
        "symlink in deps is residual"
    );
    let plan = plan_for(&snap, std::slice::from_ref(&asset.id), &root).unwrap();
    let report = execute(&plan, &root);
    assert_eq!(report.status, PlanState::Completed, "{report:?}");
    assert!(
        link.is_symlink(),
        "external symlink must not be followed or removed"
    );
    assert_eq!(fs::read(&outside).unwrap(), b"external data");
    assert_eq!(fs::read(user_dir.join("nested/note.txt")).unwrap(), b"note");
    assert_eq!(fs::read(deps.join(".env")).unwrap(), b"K=V");
}

/// Real toolchain matrix (1.90 / 1.94 / 1.95 / 1.98 when installed): unit-level
/// cleanup in a mixed directory followed by a real rebuild with the same
/// pinned toolchain.
#[test]
fn real_toolchains_unit_cleanup_and_rebuild() {
    let rustup = std::env::var_os("RUSTUP_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(std::env::var_os("HOME").unwrap()).join(".rustup"));
    let versions = ["1.90.0", "1.94.0", "1.95.0", "1.98.0"];
    let mut toolchains: Vec<(&str, PathBuf)> = Vec::new();
    for v in versions {
        let dir = fs::read_dir(rustup.join("toolchains"))
            .ok()
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .map(|n| n.to_string_lossy().starts_with(&format!("{v}-")))
                    .unwrap_or(false)
                    && p.join("bin/cargo").is_file()
                    && p.join("bin/rustc").is_file()
            });
        if let Some(d) = dir {
            toolchains.push((v, d));
        }
    }
    if toolchains.len() < 4 {
        eprintln!(
            "skip: not all verified toolchains installed: {:?}",
            toolchains.iter().map(|(v, _)| *v).collect::<Vec<_>>()
        );
        return;
    }
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let mut projects = Vec::new();
    for (ver, tc) in &toolchains {
        let proj = root.join(format!("ws-{ver}"));
        make_workspace(&proj);
        fs::write(
            proj.join("rust-toolchain.toml"),
            format!("[toolchain]\nchannel = \"{ver}\"\n"),
        )
        .unwrap();
        let bin = tc.join("bin");
        let iso = root.join(format!("iso-{ver}"));
        let home = iso.join("home");
        let cargo_home = iso.join("cargo");
        let rustup_iso = iso.join("rustup");
        for d in [&home, &cargo_home, &rustup_iso] {
            fs::create_dir_all(d).unwrap();
        }
        for args in [&["build"][..], &["test", "--no-run"][..]] {
            let out = Command::new(bin.join("cargo"))
                .args(args)
                .current_dir(&proj)
                .env_clear()
                .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
                .env("HOME", &home)
                .env("CARGO_HOME", &cargo_home)
                .env("RUSTUP_HOME", &rustup_iso)
                .env("RUSTC", bin.join("rustc"))
                .env("CARGO_NET_OFFLINE", "true")
                .env("CARGO_TERM_COLOR", "never")
                .env("CARGO_INCREMENTAL", "1")
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{ver}: cargo {:?} failed: {}",
                args,
                String::from_utf8_lossy(&out.stderr)
            );
        }
        projects.push((ver.to_string(), proj, bin, home, cargo_home, rustup_iso));
    }
    for (_, proj, _, _, _, _) in &projects {
        fs::write(proj.join("target/debug/deps/user-unknown.bin"), b"keep").unwrap();
    }
    let snap = scan_root(&root);
    let mut ids = Vec::new();
    for (ver, proj, _, _, _, _) in &projects {
        let asset = snap
            .asset_candidates
            .values()
            .find(|a| {
                a.kind == "rust_build_artifacts"
                    && a.cleanable
                    && a.path.starts_with(&proj.to_string_lossy().to_string())
            })
            .unwrap_or_else(|| panic!("{ver}: no cleanable unit asset"));
        ids.push(asset.id.clone());
    }
    let plan = plan_for(&snap, &ids, &root).unwrap();
    let report = execute(&plan, &root);
    assert_eq!(report.status, PlanState::Completed, "{report:?}");
    for (ver, proj, bin, home, cargo_home, rustup_iso) in &projects {
        assert_eq!(
            fs::read(proj.join("target/debug/deps/user-unknown.bin")).unwrap(),
            b"keep"
        );
        let out = Command::new(bin.join("cargo"))
            .args(["test"])
            .current_dir(proj)
            .env_clear()
            .env("PATH", format!("{}:/usr/bin:/bin", bin.display()))
            .env("HOME", home)
            .env("CARGO_HOME", cargo_home)
            .env("RUSTUP_HOME", rustup_iso)
            .env("RUSTC", bin.join("rustc"))
            .env("CARGO_NET_OFFLINE", "true")
            .env("CARGO_TERM_COLOR", "never")
            .env("CARGO_INCREMENTAL", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{ver}: rebuild test failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let run = Command::new(proj.join("target/debug/app"))
            .output()
            .unwrap();
        assert!(run.status.success(), "{ver}: app run failed");
        assert!(String::from_utf8_lossy(&run.stdout).contains("app-ok 6"));
    }
}

#[test]
fn joint_incremental_and_unit_cleanup_with_shared_hardlinks() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let proj = root.join("ws");
    make_workspace(&proj);
    build_ok(&proj, &["build"]);
    build_ok(&proj, &["test", "--no-run"]);
    let deps = proj.join("target/debug/deps");
    let is_rcgu = |n: &str| n.ends_with(".rcgu.o");
    assert!(
        top_names(&deps).iter().any(|n| is_rcgu(n)),
        "expected some rcgu objects"
    );
    fs::write(deps.join("my-candidate"), b"keep").unwrap();

    let snap = scan_root(&root);
    let asset_id = snap
        .asset_candidates
        .values()
        .find(|a| a.kind == "rust_build_artifacts" && a.cleanable)
        .expect("unit asset")
        .id
        .clone();
    assert!(
        !snap.candidates.is_empty(),
        "expected incremental candidates"
    );
    let mut selected: Vec<String> = snap.candidates.keys().cloned().collect();
    selected.push(asset_id);
    let plan = plan_for(&snap, &selected, &root).unwrap();
    assert_eq!(plan.items.len(), selected.len() - 1);
    assert_eq!(plan.asset_items.len(), 1);
    let report = execute(&plan, &root);
    assert_eq!(report.status, PlanState::Completed, "{report:?}");
    assert_eq!(top_names(&deps), vec!["my-candidate".to_string()]);
    assert!(proj.join("target/debug/app").is_file());
    // incremental payload cleared
    let inc = proj.join("target/debug/incremental");
    let mut remaining_sessions = 0usize;
    if let Ok(entries) = fs::read_dir(&inc) {
        for crate_dir in entries.flatten() {
            if !crate_dir.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                continue;
            }
            if let Ok(inner) = fs::read_dir(crate_dir.path()) {
                for e in inner.flatten() {
                    if e.file_type().map(|t| t.is_dir()).unwrap_or(false) {
                        remaining_sessions += 1;
                    }
                }
            }
        }
    }
    assert_eq!(
        remaining_sessions, 0,
        "incremental crate dirs should contain no payload sessions"
    );

    build_ok(&proj, &["build"]);
    build_ok(&proj, &["test"]);
    let run = Command::new(proj.join("target/debug/app"))
        .output()
        .unwrap();
    assert!(String::from_utf8_lossy(&run.stdout).contains("app-ok 6"));
}

#[test]
fn custom_profile_and_split_build_dir_unit_cleanup_and_rebuild() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let proj = root.join("custom");
    fs::create_dir_all(proj.join("src")).unwrap();
    fs::create_dir_all(proj.join(".cargo")).unwrap();
    fs::write(
        proj.join("Cargo.toml"),
        "[package]\nname = \"custom\"\nversion = \"0.1.0\"\nedition = \"2021\"\n\n[profile.customdev]\ninherits = \"dev\"\n",
    )
    .unwrap();
    fs::write(
        proj.join("src/main.rs"),
        "fn main() { println!(\"custom-ok\"); }\n",
    )
    .unwrap();
    fs::write(
        proj.join(".cargo/config.toml"),
        "[build]\ntarget-dir = \"custom-target\"\nbuild-dir = \"custom-build\"\n",
    )
    .unwrap();
    build_ok(&proj, &["build"]);
    build_ok(&proj, &["build", "--profile", "customdev"]);
    let build_debug_deps = proj.join("custom-build/debug/deps");
    let build_custom_deps = proj.join("custom-build/customdev/deps");
    assert!(build_debug_deps.is_dir(), "build-dir debug deps missing");
    assert!(
        build_custom_deps.is_dir() || proj.join("custom-build/debug/deps").is_dir(),
        "custom profile dir not found: {:?}",
        top_names(&proj.join("custom-build"))
    );
    let custom_profile_deps = if build_custom_deps.is_dir() {
        build_custom_deps.clone()
    } else {
        proj.join("custom-build/customdev").join("deps")
    };
    fs::write(build_debug_deps.join("user-keep"), b"k1").unwrap();
    if custom_profile_deps.is_dir() {
        fs::write(custom_profile_deps.join("user-keep-2"), b"k2").unwrap();
    }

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
                    .map(|row| (row.kind, row.status, row.reasons.clone()))
                    .collect::<Vec<_>>()
            )
        });
    assert!(asset.path.starts_with(&proj.to_string_lossy().to_string()));
    let plan = plan_for(&snap, std::slice::from_ref(&asset.id), &root).unwrap();
    let report = execute(&plan, &root);
    assert_eq!(report.status, PlanState::Completed, "{report:?}");
    assert_eq!(fs::read(build_debug_deps.join("user-keep")).unwrap(), b"k1");
    if custom_profile_deps.is_dir() {
        assert_eq!(
            fs::read(custom_profile_deps.join("user-keep-2")).unwrap(),
            b"k2"
        );
    }
    // Rebuild both profiles from the split build dir.
    build_ok(&proj, &["build"]);
    build_ok(&proj, &["build", "--profile", "customdev"]);
    let run = Command::new(proj.join("custom-target/debug/custom"))
        .output()
        .unwrap();
    assert!(run.status.success());
    assert!(String::from_utf8_lossy(&run.stdout).contains("custom-ok"));
}

#[test]
fn protecting_a_fingerprint_unit_keeps_the_whole_unit_protected() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let proj = root.join("ws");
    make_workspace(&proj);
    build_ok(&proj, &["build"]);
    build_ok(&proj, &["test", "--no-run"]);
    let deps = proj.join("target/debug/deps");
    fs::write(deps.join("user-unknown.bin"), b"keep").unwrap();
    // Choose one verified fingerprint unit and protect its directory via a
    // user path rule; the whole unit (deps artifacts included) must stay.
    let fp_root = proj.join("target/debug/.fingerprint");
    let unit_dir = fs::read_dir(&fp_root)
        .unwrap()
        .flatten()
        .find(|e| {
            let n = e.file_name().to_string_lossy().to_string();
            n.starts_with("corelib-") && e.path().join("lib-corelib").exists()
        })
        .expect("corelib lib fingerprint unit")
        .file_name()
        .to_string_lossy()
        .to_string();
    let hash = unit_dir.rsplit('-').next().unwrap().to_string();
    let protected_path = fp_root.join(&unit_dir);

    let options = ScanOptions {
        scan_id: "r22-unit-policy".into(),
        generation: 1,
        roots: vec![root.clone()],
        authorized_roots: None,
        user_rules: vec![muxlayer_cleanup::types::ProtectionRule {
            id: "p1".into(),
            kind: "path".into(),
            value: protected_path.to_string_lossy().to_string(),
            note: None,
        }],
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
    let asset = snap
        .asset_candidates
        .values()
        .find(|a| {
            a.kind == "rust_build_artifacts" && a.cleanable && a.path.contains("/ws/target/debug")
        })
        .expect("unit asset with other units still cleanable");
    assert!(
        asset.residual_protected_files >= 1,
        "protected unit counted as residual"
    );
    for u in &asset.units {
        assert_ne!(
            u.hash.as_deref(),
            Some(hash.as_str()),
            "protected unit must not be a cleanup unit"
        );
        for e in &u.entries {
            assert!(
                !e.rel_path.contains(&hash),
                "no artifact of protected unit may be deleted: {}",
                e.rel_path
            );
        }
    }
    let plan = plan_for(&snap, std::slice::from_ref(&asset.id), &root).unwrap();
    let report = execute(&plan, &root);
    assert_eq!(report.status, PlanState::Completed, "{report:?}");
    assert!(
        protected_path.is_dir(),
        "protected fingerprint dir must remain"
    );
    let deps_names = top_names(&deps);
    assert!(
        deps_names.iter().any(|n| n.contains(&hash)),
        "deps artifacts of the protected unit must remain: {deps_names:?}"
    );
    assert!(deps_names.contains(&"user-unknown.bin".to_string()));
    build_ok(&proj, &["build"]);
    build_ok(&proj, &["test"]);
}
