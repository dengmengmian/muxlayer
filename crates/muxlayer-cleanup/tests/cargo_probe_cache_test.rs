//! F3: cargo metadata caching keyed by all metadata inputs. Ordinary source
//! changes must not respawn `cargo metadata`; manifest/lock/pin/config changes
//! must invalidate and re-probe.

use std::fs;
use std::path::Path;

use muxlayer_cleanup::rustmod::probe_project_cancellable;
use muxlayer_cleanup::proc::{process_records_snapshot, reset_process_records};

fn write_project(dir: &Path) {
    fs::create_dir_all(dir.join("src")).unwrap();
    fs::write(
        dir.join("Cargo.toml"),
        "[package]\nname = \"cacheprobe\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();
}

fn probe_spawn_delta(dir: &Path) -> (usize, muxlayer_cleanup::rustmod::RustBase) {
    reset_process_records();
    let base = probe_project_cancellable(dir, &dir.join("Cargo.toml"), None);
    let records = process_records_snapshot();
    let cargo = records.iter().filter(|r| r.program == "cargo").count();
    (cargo, base)
}

#[test]
fn cargo_metadata_cache_reuses_until_metadata_inputs_change() {
    let tmp = tempfile::tempdir().unwrap();
    let root = fs::canonicalize(tmp.path()).unwrap();
    // Workspace root ancestor whose Cargo.toml is a metadata input too.
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"member\"]\n",
    )
    .unwrap();
    let proj = root.join("member");
    write_project(&proj);

    let (spawn1, first) = probe_spawn_delta(&proj);
    assert!(first.error.is_none(), "{:?}", first.error);
    assert_eq!(spawn1, 1, "first probe must spawn cargo metadata once");
    let records = process_records_snapshot();
    assert_eq!(records[0].reason, "cargo_metadata");
    assert!(records[0].project_id.is_some());
    assert!(records[0].elapsed_ms <= 60_000);

    // Unchanged metadata: cached, zero subprocess.
    let (spawn2, second) = probe_spawn_delta(&proj);
    assert_eq!(spawn2, 0, "unchanged metadata must not respawn cargo");
    assert_eq!(second.workspace_root, first.workspace_root);
    assert_eq!(second.target_dir, first.target_dir);

    // Source-only change: does not affect metadata, cache stays hot.
    fs::write(proj.join("src/main.rs"), "fn main() { println!(\"x\"); }\n").unwrap();
    let (spawn3, _) = probe_spawn_delta(&proj);
    assert_eq!(spawn3, 0, "source change must not respawn cargo metadata");

    // Project manifest change invalidates exactly this project's probe.
    fs::write(
        proj.join("Cargo.toml"),
        "[package]\nname = \"cacheprobe\"\nversion = \"0.2.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    let (spawn4, _) = probe_spawn_delta(&proj);
    assert_eq!(spawn4, 1, "Cargo.toml change must re-probe metadata");

    // Ancestor workspace manifest change invalidates the member probe.
    fs::write(
        root.join("Cargo.toml"),
        "[workspace]\nresolver = \"2\"\nmembers = [\"member\"]\ndefault-members = [\"member\"]\n",
    )
    .unwrap();
    let (spawn5, _) = probe_spawn_delta(&proj);
    assert_eq!(spawn5, 1, "workspace Cargo.toml change must invalidate");

    // Project-local cargo config is a metadata input.
    fs::create_dir_all(proj.join(".cargo")).unwrap();
    fs::write(proj.join(".cargo/config.toml"), "[build]\n").unwrap();
    let (spawn6, _) = probe_spawn_delta(&proj);
    assert_eq!(spawn6, 1, ".cargo/config.toml change must invalidate");

    // Hidden toolchain pin is a metadata input (may fail closed -> no cache).
    fs::write(proj.join("rust-toolchain.toml"), "[toolchain]\nchannel = \"1.98.0\"\n").unwrap();
    let (spawn7, _) = probe_spawn_delta(&proj);
    assert!(spawn7 >= 1, "rust-toolchain change must invalidate");
}
