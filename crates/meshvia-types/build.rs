//! Embed the source revision and build profile into every workspace binary.
//!
//! The product version alone (`0.1.0`) cannot identify a build. This script
//! records the git revision, whether tracked or untracked files differ from
//! that revision, the cargo profile and the target triple. The values are
//! compiled into `meshvia_types::build::BuildIdentity`, so an artifact can be
//! matched back to source without trusting a report or a filename.

use std::path::{Path, PathBuf};
use std::process::Command;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let root =
        PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("cargo sets CARGO_MANIFEST_DIR"))
            .parent()
            .and_then(Path::parent)
            .map(Path::to_path_buf);

    if let Some(root) = root.as_deref() {
        emit_git_rerun_paths(root);
    }

    let (revision, state) = match root.as_deref() {
        Some(root) if root.join(".git").exists() => git_facts(root),
        _ => ("unknown".to_owned(), "unknown".to_owned()),
    };

    println!("cargo:rustc-env=MESHVIA_GIT_REV={revision}");
    println!("cargo:rustc-env=MESHVIA_GIT_STATE={state}");
    println!(
        "cargo:rustc-env=MESHVIA_BUILD_PROFILE={}",
        std::env::var("PROFILE").unwrap_or_else(|_| "unknown".to_owned())
    );
    println!(
        "cargo:rustc-env=MESHVIA_BUILD_TARGET={}",
        std::env::var("TARGET").unwrap_or_else(|_| "unknown".to_owned())
    );
}

/// Cargo only reruns a build script when a declared input changes. `.git/HEAD`
/// is static while a branch is checked out, so the branch ref and packed refs
/// are declared as well.
fn emit_git_rerun_paths(root: &Path) {
    let git = root.join(".git");
    for name in ["HEAD", "index", "packed-refs"] {
        println!("cargo:rerun-if-changed={}", git.join(name).display());
    }
    if let Ok(head) = std::fs::read_to_string(git.join("HEAD")) {
        if let Some(reference) = head.trim().strip_prefix("ref: ") {
            println!("cargo:rerun-if-changed={}", git.join(reference).display());
        }
    }
}

fn git_facts(root: &Path) -> (String, String) {
    let revision = run_git(root, &["rev-parse", "--verify", "HEAD"])
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "unknown".to_owned());
    // Untracked files count as dirty: they can be compiled if a module points
    // at them, and a build identity must not claim a clean source tree when
    // the working tree contains material that is not in the commit.
    let status = run_git(root, &["status", "--porcelain", "--untracked-files=normal"]);
    let state = match status {
        Some(value) if value.is_empty() => "clean",
        Some(_) => "dirty",
        None => "unknown",
    };
    (revision, state.to_owned())
}

fn run_git(root: &Path, arguments: &[&str]) -> Option<String> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["-c", "core.fsmonitor=false"])
        .args(arguments)
        .env("GIT_OPTIONAL_LOCKS", "0")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&output.stdout).trim().to_owned())
}
