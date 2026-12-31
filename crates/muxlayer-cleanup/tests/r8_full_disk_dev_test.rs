//! R8: whole-disk developer discovery derives cleanup authorization from the
//! discovered projects instead of the scan root, and prunes home noise dirs.

use std::fs;

use tempfile::TempDir;

use muxlayer_cleanup::scan::{scan, ScanOptions};
use muxlayer_cleanup::types::ProtectionRule;

fn run(options: &ScanOptions) -> muxlayer_cleanup::types::ScanSnapshot {
    let mut progress = 0usize;
    let snap = scan(options, &|| false, &mut |_| progress += 1);
    assert!(progress > 0);
    snap
}

fn write_node_project(dir: &std::path::Path, name: &str) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("package.json"),
        format!("{{\"name\":\"{name}\",\"version\":\"1.0.0\"}}"),
    )
    .unwrap();
    fs::write(dir.join("src/index.js"), "console.log('ok')\n").unwrap();
    fs::create_dir_all(dir.join("node_modules/pkg")).unwrap();
    fs::write(
        dir.join("node_modules/pkg/index.js"),
        "module.exports = 1\n",
    )
    .unwrap();
}

#[test]
fn discovered_projects_are_authorized_not_the_parent_root() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let project = root.join("work/WebApp");
    write_node_project(&project, "webapp");
    let sibling = root.join("plain");
    fs::create_dir_all(&sibling).unwrap();
    fs::write(sibling.join("notes.txt"), "hello").unwrap();

    let options = ScanOptions {
        scan_id: "r8-auth".into(),
        generation: 1,
        roots: vec![root.clone()],
        authorized_roots: None,
        user_rules: Vec::new(),
        extra_protected: Vec::new(),
        keep_days: 7,
        now_ms: muxlayer_cleanup::util::now_ms(),
        scan_concurrency: 2,
        active_tasks: Vec::new(),
        global_cache_env: None,
        discover_authorized_roots: true,
        home_dir: None,
    };
    let snap = run(&options);
    assert!(snap.projects.iter().any(|p| p.name == "WebApp"));
    assert!(
        !snap.authorized_roots.contains(&root),
        "the whole scan root must never become an execution authorization root"
    );
    assert!(
        snap.authorized_roots
            .iter()
            .any(|r| r == &fs::canonicalize(&project).unwrap()),
        "discovered project directory must be authorized"
    );
    assert!(
        !snap.authorized_roots.iter().any(|r| r == &sibling),
        "unrelated directories are not authorized"
    );
}

#[test]
fn whole_disk_home_scan_prunes_library_and_media_noise() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let real_project = home.join("Develop/RealProject");
    write_node_project(&real_project, "real-project");

    // Noise dirs under the home directory that should not be traversed.
    write_node_project(&home.join("Library/Caches/NoiseApp"), "noise-lib");
    write_node_project(&home.join("Movies/NoiseMovie"), "noise-movies");
    write_node_project(&home.join(".npm/noise-pkg"), "noise-npm");

    let options = ScanOptions {
        scan_id: "r8-home".into(),
        generation: 1,
        roots: vec![home.clone()],
        authorized_roots: None,
        user_rules: Vec::new(),
        extra_protected: Vec::new(),
        keep_days: 7,
        now_ms: muxlayer_cleanup::util::now_ms(),
        scan_concurrency: 2,
        active_tasks: Vec::new(),
        global_cache_env: None,
        discover_authorized_roots: true,
        home_dir: Some(home.clone()),
    };
    let snap = run(&options);
    let names: Vec<&str> = snap.projects.iter().map(|p| p.name.as_str()).collect();
    assert!(names.contains(&"RealProject"), "projects: {names:?}");
    assert!(
        !names.contains(&"NoiseApp"),
        "Library must be pruned: {names:?}"
    );
    assert!(
        !names.contains(&"NoiseMovie"),
        "media folders must be pruned: {names:?}"
    );
    assert!(
        !names.contains(&"noise-pkg"),
        "tool cache dirs must be pruned: {names:?}"
    );
    assert!(snap
        .authorized_roots
        .iter()
        .any(|r| r == &fs::canonicalize(&real_project).unwrap()));
}

#[test]
fn scope_exclude_rule_removes_project_from_discovery() {
    let tmp = TempDir::new().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    let kept = root.join("work/Kept");
    let excluded = root.join("work/Skipped");
    write_node_project(&kept, "kept");
    write_node_project(&excluded, "skipped");

    let rules = vec![ProtectionRule {
        id: "scope-exclude:0".into(),
        kind: "exclude".into(),
        value: excluded.to_string_lossy().into_owned(),
        note: Some("scope exclusion".into()),
    }];
    let options = ScanOptions {
        scan_id: "r8-exclude".into(),
        generation: 1,
        roots: vec![root.clone()],
        authorized_roots: None,
        user_rules: rules,
        extra_protected: Vec::new(),
        keep_days: 7,
        now_ms: muxlayer_cleanup::util::now_ms(),
        scan_concurrency: 2,
        active_tasks: Vec::new(),
        global_cache_env: None,
        discover_authorized_roots: true,
        home_dir: None,
    };
    let snap = run(&options);
    let names: Vec<&str> = snap.projects.iter().map(|p| p.name.as_str()).collect();
    assert!(names.contains(&"Kept"), "projects: {names:?}");
    assert!(
        !names.contains(&"Skipped"),
        "exclusion must prune: {names:?}"
    );
}

#[test]
fn root_slash_covers_abs_paths_for_worktree_visibility() {
    use std::path::{Path, PathBuf};
    assert!(muxlayer_cleanup::rustmod::path_within_roots(
        Path::new("/Users/demo/work/repo"),
        &[PathBuf::from("/")]
    ));
    assert!(!muxlayer_cleanup::rustmod::path_within_roots(
        Path::new("/Users/demo/work/repo"),
        &[PathBuf::from("/Users/other")]
    ));
}

#[test]
fn explicit_subdirectory_root_keeps_project_named_like_home_noise() {
    let tmp = TempDir::new().unwrap();
    let home = fs::canonicalize(tmp.path()).unwrap();
    let root = home.join("Develop");
    write_node_project(&root.join("Applications/AppA"), "app-a");
    write_node_project(&root.join("Music/AppB"), "app-b");
    write_node_project(&root.join(".local/AppC"), "app-c");
    let options = ScanOptions {
        scan_id: "r8-explicit-noise".into(),
        generation: 1,
        roots: vec![root.clone()],
        authorized_roots: None,
        user_rules: Vec::new(),
        extra_protected: Vec::new(),
        keep_days: 7,
        now_ms: muxlayer_cleanup::util::now_ms(),
        scan_concurrency: 2,
        active_tasks: Vec::new(),
        global_cache_env: None,
        discover_authorized_roots: true,
        home_dir: Some(home),
    };
    let snap = run(&options);
    let names: Vec<&str> = snap.projects.iter().map(|p| p.name.as_str()).collect();
    for expected in ["AppA", "AppB", "AppC"] {
        assert!(names.contains(&expected), "missing {expected}: {names:?}");
    }
}
