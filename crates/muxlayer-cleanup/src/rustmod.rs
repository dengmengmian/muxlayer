//! Rust / Cargo build-artifact analysis (read-only discovery + verified
//! incremental candidates).
//!
//! `cargo metadata --no-deps --offline` runs with a sanitized environment
//! (inherited `CARGO_TARGET_DIR` / `CARGO_BUILD_BUILD_DIR` cannot leak in) and
//! a hard timeout. Scanning never runs build scripts or project scripts.
//! Only incremental session dirs that pass the T2 structure whitelist, sit
//! under an authorized dev root, belong to an unshared target dir, have both
//! build/target `.cargo-lock` files idle and match the verified Cargo version
//! become candidates.

use std::collections::HashSet;
use std::ffi::OsString;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use crate::accounting::{stat_file, summarize_dir, SizeSummary};
use crate::ecosystem::asset_stable_id;
use crate::fs_safety::{
    is_valid_crate_unit_name, is_valid_session_name, probe_lock, unit_snapshot, LockState,
};
use crate::proc::{run_command_cancellable, CmdOutput};
use crate::protection::lexical_normalize;
use crate::protection::ProtectionPolicy;
use crate::tree::tree_snapshot;
use crate::types::{
    AssetCandidate, BuildState, Candidate, FileIdentity, LockSnapshot, Millis, ProjectKind,
    RowKind, RowStatus, RustAnalysis, RustProfile, RustRow, TreeTarget, UnitSnapshot,
};

/// Cargo capability profile: only versions whose metadata/lock/artifact
/// protocol was verified end-to-end are enabled for cleanup. New versions are
/// read-only until re-verified (no blanket ">= 1.95" range).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CargoCapability {
    pub version: String,
    pub profile: &'static str,
    pub cleanup_enabled: bool,
    pub profile_artifacts_enabled: bool,
    pub incremental_enabled: bool,
    pub reason: String,
}

pub const CAPABILITY_PROFILE_TARGET_BUILD_DIR: &str = "cargo_target_and_build_dir_lock_v1";

/// Capability matrix from real builds on 2026-12-28: Cargo 1.90 lacks
/// `build_directory` in metadata (read-only); 1.94/1.95/1.98 expose identical
/// target/build-dir metadata, `metadata.rmeta`, incremental `.bin` names and
/// `.cargo-lock` protocol. Other versions remain read-only.
pub fn cargo_capability(version: &str) -> CargoCapability {
    let mut parts = version.split('.');
    let major = parts.next().and_then(|s| s.parse::<u32>().ok());
    let minor = parts.next().and_then(|s| s.parse::<u32>().ok());
    let verified = matches!((major, minor), (Some(1), Some(94 | 95 | 98)));
    if verified {
        CargoCapability {
            version: version.to_string(),
            profile: CAPABILITY_PROFILE_TARGET_BUILD_DIR,
            cleanup_enabled: true,
            profile_artifacts_enabled: true,
            incremental_enabled: true,
            reason: "已验证的 Cargo 构建目录/构建锁/增量产物能力组合".to_string(),
        }
    } else if matches!((major, minor), (Some(1), Some(90))) {
        CargoCapability {
            version: version.to_string(),
            profile: "cargo_legacy_no_build_dir",
            cleanup_enabled: false,
            profile_artifacts_enabled: false,
            incremental_enabled: false,
            reason: "Cargo 1.90 metadata 缺少 build_directory，仅只读分析".to_string(),
        }
    } else {
        CargoCapability {
            version: version.to_string(),
            profile: "unverified",
            cleanup_enabled: false,
            profile_artifacts_enabled: false,
            incremental_enabled: false,
            reason: "未验证的 Cargo 版本/能力组合，仅只读分析".to_string(),
        }
    }
}

pub const METADATA_TIMEOUT_MS: u64 = 10_000;

pub fn candidate_id_for(unit_path: &Path) -> String {
    format!("u{:016x}", fnv1a(unit_path.as_os_str().as_bytes()))
}

pub fn stable_id(prefix: &str, bytes: &[u8]) -> String {
    format!("{prefix}{:016x}", fnv1a(bytes))
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf29ce484222325;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x100000001b3);
    }
    hash
}

pub fn canon_path(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| lexical_normalize(path))
}

pub fn display_path(path: &Path) -> String {
    path.to_string_lossy().to_string()
}

pub fn path_within_roots(path: &Path, roots: &[PathBuf]) -> bool {
    let p = lexical_normalize(path);
    roots.iter().any(|root| components_within(&p, root))
}

fn components_within(child: &Path, parent: &Path) -> bool {
    let c: Vec<String> = child
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    let p: Vec<String> = parent
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().to_ascii_lowercase()),
            _ => None,
        })
        .collect();
    !p.is_empty() && c.len() >= p.len() && c[..p.len()] == p[..]
}

/// Parse the rustup default toolchain from `settings.toml` (read-only) and
/// resolve the active toolchain name without executing `rustup`: invoking the
/// rustup proxy would write `settings.toml` when missing and could follow a
/// project `rust-toolchain` file.
fn read_rustup_default_toolchain(get: &dyn Fn(&str) -> Option<OsString>) -> Option<String> {
    let rustup_home = get("RUSTUP_HOME")
        .map(PathBuf::from)
        .or_else(|| get("HOME").map(|h| PathBuf::from(h).join(".rustup")))?;
    let text = fs::read_to_string(rustup_home.join("settings.toml")).ok()?;
    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            break;
        }
        if let Some(rest) = trimmed.strip_prefix("default_toolchain") {
            let (_, value) = rest.split_once('=')?;
            let name = value
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_string();
            if valid_toolchain_token(&name) {
                return Some(name);
            }
        }
    }
    None
}

fn valid_toolchain_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 128
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn active_toolchain_static() -> Option<String> {
    static CACHE: OnceLock<Option<String>> = OnceLock::new();
    CACHE
        .get_or_init(|| {
            if let Some(value) = std::env::var_os("RUSTUP_TOOLCHAIN") {
                let text = value.to_string_lossy().trim().to_string();
                if valid_toolchain_token(&text) {
                    return Some(text);
                }
            }
            read_rustup_default_toolchain(&|key| std::env::var_os(key))
        })
        .clone()
}

/// Name of the already-active rustup toolchain, resolved statically without
/// running `rustup`. `None` when rustup is not used on this machine.
pub(crate) fn active_rustup_toolchain() -> Option<String> {
    active_toolchain_static()
}

/// Resolve the cargo executable to run for a given sanitized environment.
///
/// When a rustup toolchain is pinned, the toolchain's real `bin/cargo` is
/// executed directly (never the rustup proxy), so the rustup settings file is
/// never written and project `rust-toolchain` files cannot switch anything.
/// If the pinned toolchain directory does not exist the probe fails closed.
pub fn resolve_cargo_program(env: &[(OsString, OsString)]) -> Result<OsString, String> {
    let get = |key: &str| -> Option<OsString> {
        env.iter()
            .find(|(k, _)| k == std::ffi::OsStr::new(key))
            .map(|(_, v)| v.clone())
    };
    let Some(tc) = get("RUSTUP_TOOLCHAIN") else {
        return Ok(OsString::from("cargo"));
    };
    let tc_name = tc.to_string_lossy().trim().to_string();
    if !valid_toolchain_token(&tc_name) {
        return Err("固定工具链名称无效".to_string());
    }
    let rustup_home = get("RUSTUP_HOME")
        .map(PathBuf::from)
        .or_else(|| get("HOME").map(|h| PathBuf::from(h).join(".rustup")))
        .ok_or_else(|| "无法确定 RUSTUP_HOME/HOME，拒绝调用 rustup 代理".to_string())?;
    if !rustup_home.is_absolute() {
        return Err("RUSTUP_HOME/HOME 必须为绝对路径".to_string());
    }
    let toolchain_dir = rustup_home.join("toolchains").join(&tc_name);
    let meta = fs::symlink_metadata(&toolchain_dir).map_err(|_| {
        format!(
            "固定工具链 {} 未在 {} 中找到；扫描不会安装或切换工具链",
            tc_name,
            rustup_home.display()
        )
    })?;
    if !meta.file_type().is_dir() && !meta.file_type().is_symlink() {
        return Err(format!("固定工具链 {} 路径类型异常", tc_name));
    }
    let real_dir = fs::canonicalize(&toolchain_dir).unwrap_or(toolchain_dir);
    let cargo = real_dir.join("bin").join("cargo");
    if !cargo.is_file() {
        return Err(format!("固定工具链 {} 缺少 cargo 可执行文件", tc_name));
    }
    Ok(cargo.into_os_string())
}

/// Sanitized environment for cargo probes: inherited `CARGO_*` overrides are
/// dropped; `--offline` + `--no-deps` prevent network work. The active rustup
/// toolchain is pinned via `RUSTUP_TOOLCHAIN` and `RUSTUP_AUTO_INSTALL=0`, and
/// the actual probe executes that toolchain's `bin/cargo` directly, so project
/// `rust-toolchain(.toml)` files can never trigger a switch/download.
pub fn sanitized_env() -> Vec<(OsString, OsString)> {
    sanitized_env_from(|key| std::env::var_os(key), active_toolchain_static())
}

/// Build the cargo probe environment from an explicit source so tests can
/// substitute isolated `HOME`/`CARGO_HOME`/`RUSTUP_HOME` directories.
pub fn sanitized_env_from<F: Fn(&str) -> Option<OsString>>(
    get: F,
    pinned_toolchain: Option<String>,
) -> Vec<(OsString, OsString)> {
    let mut env = Vec::new();
    for key in [
        "PATH",
        "HOME",
        "TMPDIR",
        "USER",
        "LOGNAME",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "LANG",
        "TERM",
    ] {
        if let Some(value) = get(key) {
            env.push((OsString::from(key), value));
        }
    }
    env.push((OsString::from("CARGO_NET_OFFLINE"), OsString::from("true")));
    env.push((OsString::from("CARGO_TERM_COLOR"), OsString::from("never")));
    env.push((OsString::from("RUSTUP_AUTO_INSTALL"), OsString::from("0")));
    env.push((
        OsString::from("RUSTUP_NO_UPDATE_CHECK"),
        OsString::from("1"),
    ));
    if let Some(toolchain) = pinned_toolchain {
        env.push((
            OsString::from("RUSTUP_TOOLCHAIN"),
            OsString::from(toolchain),
        ));
    }
    env
}

pub fn run_cargo(args: &[&str], cwd: Option<&Path>, timeout_ms: u64) -> CmdOutput {
    run_cargo_cancellable(args, cwd, timeout_ms, None)
}

pub fn run_cargo_cancellable(
    args: &[&str],
    cwd: Option<&Path>,
    timeout_ms: u64,
    cancel: Option<&dyn Fn() -> bool>,
) -> CmdOutput {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let env = sanitized_env();
    let program = match resolve_cargo_program(&env) {
        Ok(p) => p,
        Err(msg) => {
            return CmdOutput {
                spawn_error: Some(msg),
                ..Default::default()
            }
        }
    };
    run_command_cancellable(
        std::ffi::OsStr::new(&program),
        &args,
        cwd,
        &env,
        Duration::from_millis(timeout_ms),
        4 * 1024 * 1024,
        cancel,
    )
}

/// Parse `cargo --version` output into a bare version string (e.g. `1.95.0`).
pub fn parse_cargo_version(output: &str) -> Option<String> {
    let first_line = output.lines().next()?.trim();
    let mut parts = first_line.split_whitespace();
    if parts.next()? != "cargo" {
        return None;
    }
    let version = parts.next()?;
    if version.chars().next()?.is_ascii_digit() {
        Some(version.to_string())
    } else {
        None
    }
}

pub fn cargo_version() -> Option<String> {
    cargo_version_cancellable(None)
}

pub fn cargo_version_cancellable(cancel: Option<&dyn Fn() -> bool>) -> Option<String> {
    let out = run_cargo_cancellable(&["--version"], None, 5_000, cancel);
    if out.ok() {
        parse_cargo_version(&out.stdout_lossy())
    } else {
        None
    }
}

/// Run `cargo --version` with an already-sanitized explicit environment (used
/// by the global cache environment probe so it never goes through the rustup
/// proxy either).
pub fn cargo_version_with_env(
    env: &[(OsString, OsString)],
    cancel: Option<&dyn Fn() -> bool>,
) -> Option<String> {
    let program = resolve_cargo_program(env).ok()?;
    let home = env
        .iter()
        .find(|(k, _)| k == std::ffi::OsStr::new("HOME"))
        .map(|(_, v)| PathBuf::from(v));
    let out = run_command_cancellable(
        std::ffi::OsStr::new(&program),
        &[OsString::from("--version")],
        home.as_deref(),
        env,
        Duration::from_millis(5_000),
        64 * 1024,
        cancel,
    );
    if out.ok() {
        parse_cargo_version(&out.stdout_lossy())
    } else {
        None
    }
}

pub fn is_verified_cargo_version(version: &str) -> bool {
    cargo_capability(version).cleanup_enabled
}

#[derive(Debug, Clone)]
pub struct RustBase {
    pub manifest_path: PathBuf,
    pub project_dir: PathBuf,
    pub workspace_root: PathBuf,
    pub target_dir: Option<PathBuf>,
    pub build_dir: Option<PathBuf>,
    pub bin_names: Vec<String>,
    pub is_workspace: bool,
    /// Project contains rust-toolchain(.toml): it may build with another
    /// toolchain; probes stay pinned to active rustup and cleanup is read-only.
    pub toolchain_pinned: bool,
    pub error: Option<String>,
}

fn metadata_error(out: &CmdOutput) -> String {
    if out.spawn_error.is_some() {
        return format!(
            "无法启动 cargo metadata: {}",
            out.spawn_error.as_deref().unwrap_or("")
        );
    }
    if out.cancelled {
        return "cargo metadata 已取消".to_string();
    }
    if out.timed_out {
        return "cargo metadata 超时（10 秒）".to_string();
    }
    let stderr = out.stderr_lossy();
    let trimmed: String = stderr
        .chars()
        .rev()
        .take(400)
        .collect::<String>()
        .chars()
        .rev()
        .collect();
    format!(
        "cargo metadata 失败（退出码 {:?}）：{}",
        out.status,
        trimmed.trim()
    )
}

pub fn probe_project(project_dir: &Path, manifest_path: &Path) -> RustBase {
    probe_project_cancellable(project_dir, manifest_path, None)
}

pub fn probe_project_cancellable(
    project_dir: &Path,
    manifest_path: &Path,
    cancel: Option<&dyn Fn() -> bool>,
) -> RustBase {
    let mut base = RustBase {
        manifest_path: manifest_path.to_path_buf(),
        project_dir: project_dir.to_path_buf(),
        workspace_root: project_dir.to_path_buf(),
        target_dir: None,
        build_dir: None,
        bin_names: Vec::new(),
        is_workspace: false,
        toolchain_pinned: fs::symlink_metadata(project_dir.join("rust-toolchain")).is_ok()
            || fs::symlink_metadata(project_dir.join("rust-toolchain.toml")).is_ok(),
        error: None,
    };
    let env = sanitized_env();
    probe_project_into(&mut base, project_dir, manifest_path, &env, cancel);
    base
}

/// Probe with an explicit environment (used by tests and for isolated
/// verification). Never invokes a project `rust-toolchain` channel: the cargo
/// probe is always pinned to the explicit environment's active toolchain.
pub fn probe_project_with_env(
    project_dir: &Path,
    manifest_path: &Path,
    env: &[(OsString, OsString)],
    cancel: Option<&dyn Fn() -> bool>,
) -> RustBase {
    let mut base = RustBase {
        manifest_path: manifest_path.to_path_buf(),
        project_dir: project_dir.to_path_buf(),
        workspace_root: project_dir.to_path_buf(),
        target_dir: None,
        build_dir: None,
        bin_names: Vec::new(),
        is_workspace: false,
        toolchain_pinned: fs::symlink_metadata(project_dir.join("rust-toolchain")).is_ok()
            || fs::symlink_metadata(project_dir.join("rust-toolchain.toml")).is_ok(),
        error: None,
    };
    probe_project_into(&mut base, project_dir, manifest_path, env, cancel);
    base
}

fn probe_project_into(
    base: &mut RustBase,
    project_dir: &Path,
    manifest_path: &Path,
    env: &[(OsString, OsString)],
    cancel: Option<&dyn Fn() -> bool>,
) {
    if base.toolchain_pinned
        && !env
            .iter()
            .any(|(k, _)| k == std::ffi::OsStr::new("RUSTUP_TOOLCHAIN"))
    {
        base.error = Some(
            "项目包含 rust-toolchain 配置，但无法确认当前固定工具链；为避免触发工具链切换/安装，跳过探测"
                .to_string(),
        );
        return;
    }
    let args = vec![
        OsString::from("metadata"),
        OsString::from("--format-version"),
        OsString::from("1"),
        OsString::from("--no-deps"),
        OsString::from("--offline"),
        OsString::from("--manifest-path"),
        manifest_path.as_os_str().to_os_string(),
    ];
    let program = match resolve_cargo_program(env) {
        Ok(p) => p,
        Err(msg) => {
            base.error = Some(format!("无法启动 cargo metadata: {msg}"));
            return;
        }
    };
    let out = run_command_cancellable(
        std::ffi::OsStr::new(&program),
        &args,
        Some(project_dir),
        env,
        Duration::from_millis(METADATA_TIMEOUT_MS),
        4 * 1024 * 1024,
        cancel,
    );
    if !out.ok() {
        base.error = Some(metadata_error(&out));
        return;
    }
    let json: serde_json::Value = match serde_json::from_slice(&out.stdout) {
        Ok(v) => v,
        Err(e) => {
            base.error = Some(format!("cargo metadata 输出无法解析: {e}"));
            return;
        }
    };
    let workspace_root = json.get("workspace_root").and_then(|v| v.as_str());
    let target_directory = json.get("target_directory").and_then(|v| v.as_str());
    let build_directory = json.get("build_directory").and_then(|v| v.as_str());
    let (Some(workspace_root), Some(target_directory), Some(build_directory)) =
        (workspace_root, target_directory, build_directory)
    else {
        base.error = Some(
            "cargo metadata 未提供 workspace_root / target_directory / build_directory".to_string(),
        );
        return;
    };
    base.workspace_root = canon_path(Path::new(workspace_root));
    base.target_dir = Some(canon_path(Path::new(target_directory)));
    base.build_dir = Some(canon_path(Path::new(build_directory)));
    if let Some(packages) = json.get("packages").and_then(|v| v.as_array()) {
        let mut bins = HashSet::new();
        for pkg in packages {
            if let Some(targets) = pkg.get("targets").and_then(|v| v.as_array()) {
                for target in targets {
                    let is_bin = target
                        .get("kind")
                        .and_then(|v| v.as_array())
                        .map(|kinds| kinds.iter().any(|k| k.as_str() == Some("bin")))
                        .unwrap_or(false);
                    if is_bin {
                        if let Some(name) = target.get("name").and_then(|v| v.as_str()) {
                            bins.insert(name.to_string());
                        }
                    }
                }
            }
        }
        let mut bins: Vec<String> = bins.into_iter().collect();
        bins.sort();
        base.bin_names = bins;
    }
    base.is_workspace = json
        .get("packages")
        .and_then(|v| v.as_array())
        .map(|p| p.len() > 1)
        .unwrap_or(false)
        || fs::read_to_string(base.workspace_root.join("Cargo.toml"))
            .map(|text| text.lines().any(|l| l.trim().starts_with("[workspace")))
            .unwrap_or(false);
}
pub struct AnalyzeContext<'a> {
    pub project_id: &'a str,
    pub project_name: &'a str,
    pub root: &'a Path,
    pub policy: &'a ProtectionPolicy,
    pub authorized_roots: &'a [PathBuf],
    pub shared: bool,
    pub keep_days: u32,
    pub now_ms: Millis,
    pub cargo_version: &'a str,
    pub cargo_verified: bool,
}

fn dir_stats(path: &Path) -> (u64, u64, u64, Option<i64>, Option<String>) {
    let summary = summarize_dir(path, &|_| false);
    (
        summary.size.allocated_bytes,
        summary.size.logical_bytes,
        summary.size.files,
        summary.newest_mtime_ms,
        summary.error,
    )
}

fn file_stats(path: &Path) -> Option<(u64, u64, u64, Option<i64>)> {
    let s: SizeSummary = stat_file(path)?;
    let meta = fs::symlink_metadata(path).ok()?;
    let ms = meta
        .mtime()
        .saturating_mul(1000)
        .saturating_add(meta.mtime_nsec() / 1_000_000);
    Some((s.allocated_bytes, s.logical_bytes, s.files, Some(ms)))
}

#[derive(Debug, Clone)]
struct ProfileDir {
    build_profile: PathBuf,
    target_profile: PathBuf,
    relative: String,
    label: String,
    triple: Option<String>,
}

fn has_lock(dir: &Path) -> bool {
    match fs::symlink_metadata(dir.join(".cargo-lock")) {
        Ok(meta) => meta.file_type().is_file(),
        Err(_) => false,
    }
}

fn has_markers(dir: &Path) -> bool {
    ["incremental", ".fingerprint", "deps", "build"]
        .iter()
        .any(|name| fs::symlink_metadata(dir.join(name)).is_ok())
}

fn discover_profile_dirs(build_dir: &Path, target_dir: &Path) -> (Vec<ProfileDir>, Option<String>) {
    let mut found = Vec::new();
    let entries = match fs::read_dir(build_dir) {
        Ok(entries) => entries,
        Err(e) => {
            return (
                found,
                Some(format!("无法读取构建目录（{}），占用统计可能不完整", e)),
            )
        }
    };
    for entry in entries.flatten() {
        let Ok(file_type) = entry.file_type() else {
            continue;
        };
        if !file_type.is_dir() {
            continue;
        }
        let dir = entry.path();
        if has_lock(&dir) && has_markers(&dir) {
            let name = entry.file_name().to_string_lossy().to_string();
            let target_profile = if build_dir == target_dir {
                dir.clone()
            } else {
                target_dir.join(&name)
            };
            found.push(ProfileDir {
                build_profile: dir,
                target_profile,
                relative: name.clone(),
                label: name,
                triple: None,
            });
            continue;
        }
        let Ok(children) = fs::read_dir(&dir) else {
            continue;
        };
        for child in children.flatten() {
            let Ok(ct) = child.file_type() else {
                continue;
            };
            if !ct.is_dir() {
                continue;
            }
            let grand = child.path();
            if has_lock(&grand) && has_markers(&grand) {
                let triple = entry.file_name().to_string_lossy().to_string();
                let label = child.file_name().to_string_lossy().to_string();
                let relative = format!("{triple}/{label}");
                let target_profile = if build_dir == target_dir {
                    grand.clone()
                } else {
                    target_dir.join(&triple).join(&label)
                };
                found.push(ProfileDir {
                    build_profile: grand,
                    target_profile,
                    relative,
                    label,
                    triple: Some(triple),
                });
            }
        }
    }
    found.sort_by(|a, b| a.relative.cmp(&b.relative));
    (found, None)
}

fn row_id(seed: &str) -> String {
    stable_id("r", seed.as_bytes())
}

#[allow(clippy::too_many_arguments)]
fn row(
    kind: RowKind,
    name: impl Into<String>,
    path: &Path,
    profile: &str,
    triple: &Option<String>,
    status: RowStatus,
    allocated: u64,
    logical: u64,
    files: u64,
    newest: Option<i64>,
    reasons: Vec<String>,
) -> RustRow {
    let path_string = display_path(path);
    let name_string: String = name.into();
    let kind_debug = format!("{kind:?}");
    let id = row_id(&format!(
        "{profile}|{kind_debug}|{name_string}|{path_string}"
    ));
    RustRow {
        id,
        candidate_id: None,
        kind,
        name: name_string,
        path: path_string,
        profile: profile.to_string(),
        triple: triple.clone(),
        status,
        allocated_bytes: allocated,
        reclaimable_bytes: 0,
        shared_hardlink_bytes: 0,
        logical_bytes: logical,
        files,
        newest_mtime_ms: newest,
        reasons,
        default_selected: false,
        cleanup_mode: String::new(),
        requires_rebuild: false,
    }
}

fn stat_row_for_dir(
    dir: &Path,
    kind: RowKind,
    name: &str,
    profile: &str,
    triple: &Option<String>,
) -> Option<RustRow> {
    let meta = fs::symlink_metadata(dir).ok()?;
    if !meta.file_type().is_dir() {
        return None;
    }
    let (alloc, logical, files, newest, error) = dir_stats(dir);
    let (status, reasons) = if let Some(err) = error {
        (
            RowStatus::Unknown,
            vec![format!("部分内容无法访问，统计可能不完整：{err}")],
        )
    } else {
        (RowStatus::Stat, vec!["仅统计，当前版本不清理".to_string()])
    };
    Some(row(
        kind,
        name.to_string(),
        dir,
        profile,
        triple,
        status,
        alloc,
        logical,
        files,
        newest,
        reasons,
    ))
}

/// Analyze a probed Rust project. Returns the analysis model plus candidate
/// objects (stored by the scanner in the scan snapshot).
pub fn analyze_rust(
    base: &RustBase,
    ctx: &AnalyzeContext<'_>,
) -> (RustAnalysis, Vec<Candidate>, Vec<AssetCandidate>) {
    let mut analysis = RustAnalysis {
        manifest_path: display_path(&base.manifest_path),
        workspace_root: display_path(&base.workspace_root),
        target_dir: base.target_dir.as_ref().map(|p| display_path(p)),
        build_dir: base.build_dir.as_ref().map(|p| display_path(p)),
        same_dir: true,
        shared: ctx.shared,
        outside_authorized: false,
        build_state: BuildState::Unknown,
        build_state_reasons: Vec::new(),
        cargo_version: ctx.cargo_version.to_string(),
        cargo_version_verified: ctx.cargo_verified,
        error: base.error.clone(),
        profiles: Vec::new(),
        cleanable_bytes: 0,
        cleanable_count: 0,
        profile_cleanable_bytes: 0,
        profile_cleanable_count: 0,
        standard_cleanable_bytes: 0,
        standard_cleanable_count: 0,
        custom_dir: false,
    };
    let (Some(target_dir), Some(build_dir)) = (&base.target_dir, &base.build_dir) else {
        if base.error.is_none() {
            analysis
                .build_state_reasons
                .push("无法确认构建目录，暂不清理".to_string());
        }
        return (analysis, Vec::new(), Vec::new());
    };
    let same_dir = target_dir == build_dir;
    analysis.same_dir = same_dir;
    analysis.custom_dir = target_dir != &base.workspace_root.join("target") || !same_dir;
    let authorized = path_within_roots(target_dir, ctx.authorized_roots)
        && path_within_roots(build_dir, ctx.authorized_roots);
    if !authorized {
        analysis.outside_authorized = true;
        analysis.build_state = BuildState::Unknown;
        analysis
            .build_state_reasons
            .push("构建目录位于授权扫描范围之外，不自动扩大扫描范围".to_string());
        return (analysis, Vec::new(), Vec::new());
    }
    if base.toolchain_pinned {
        analysis.build_state_reasons.push(
            "项目包含 rust-toolchain 配置，可能使用其他工具链；已固定使用当前工具链只读分析，不自动切换/安装工具链，也不开放清理".to_string(),
        );
    }
    let cleanup_cargo_verified = ctx.cargo_verified && !base.toolchain_pinned;
    if !ctx.cargo_verified {
        analysis.build_state_reasons.push(format!(
            "未验证的 Cargo 版本（{}），仅支持已验证的能力组合（Cargo 1.94.x / 1.95.x / 1.98.x）；暂不开放清理",
            if ctx.cargo_version.is_empty() {
                "未知"
            } else {
                ctx.cargo_version
            }
        ));
    }
    if ctx.shared {
        analysis
            .build_state_reasons
            .push("共享构建目录（被多个项目共用），默认保护".to_string());
    }

    let (profiles, discovery_error) = discover_profile_dirs(build_dir, target_dir);
    if profiles.is_empty() {
        if let Some(err) = discovery_error {
            analysis.build_state = BuildState::Unknown;
            analysis.build_state_reasons.push(err);
        } else {
            analysis.build_state = BuildState::Idle;
            analysis
                .build_state_reasons
                .push("未发现可识别的 Cargo profile 目录".to_string());
        }
    }

    let mut candidates = Vec::new();
    let mut profile_assets = Vec::new();
    let mut any_building = false;
    let mut any_idle = false;
    let mut any_unknown = false;
    for p in &profiles {
        let build_probe = probe_lock(&p.build_profile);
        let (build_state, build_identity) = match &build_probe {
            LockState::Idle(id) => (BuildState::Idle, Some(id.clone())),
            LockState::Building => (BuildState::Building, None),
            LockState::Unknown(_) => (BuildState::Unknown, None),
        };
        let (target_state, target_identity) = if same_dir {
            (build_state, None)
        } else {
            match probe_lock(&p.target_profile) {
                LockState::Idle(id) => (BuildState::Idle, Some(id)),
                LockState::Building => (BuildState::Building, None),
                LockState::Unknown(_) => (BuildState::Unknown, None),
            }
        };
        let profile_state =
            if build_state == BuildState::Building || target_state == BuildState::Building {
                BuildState::Building
            } else if build_state == BuildState::Unknown || target_state == BuildState::Unknown {
                BuildState::Unknown
            } else {
                BuildState::Idle
            };
        let mut profile_reasons = Vec::new();
        if build_state == BuildState::Building {
            profile_reasons.push("正在编译（Cargo 构建锁被占用）".to_string());
        } else if build_state == BuildState::Unknown {
            profile_reasons.push("构建锁缺失或不可读取（状态未知，保守跳过）".to_string());
        }
        if !same_dir {
            if target_state == BuildState::Building {
                profile_reasons.push("目标目录构建锁被占用（正在编译）".to_string());
            } else if target_state == BuildState::Unknown {
                profile_reasons.push("目标目录构建锁缺失或不可读取（状态未知）".to_string());
            }
        }
        match profile_state {
            BuildState::Building => any_building = true,
            BuildState::Idle => any_idle = true,
            _ => any_unknown = true,
        }

        let mut prof = RustProfile {
            dir: display_path(&p.build_profile),
            label: p.label.clone(),
            triple: p.triple.clone(),
            lock_path: display_path(&p.build_profile.join(".cargo-lock")),
            target_lock_path: if same_dir {
                None
            } else {
                Some(display_path(&p.target_profile.join(".cargo-lock")))
            },
            build_state: profile_state,
            build_state_reasons: profile_reasons.clone(),
            incremental_bytes: 0,
            fingerprint_bytes: 0,
            deps_bytes: 0,
            build_bytes: 0,
            doc_bytes: 0,
            examples_bytes: 0,
            binary_bytes: 0,
            unknown_bytes: 0,
            cleanable_bytes: 0,
            cleanable_count: 0,
            rows: Vec::new(),
        };

        // ---- incremental dir (verified session units only) ----
        let incremental = p.build_profile.join("incremental");
        match fs::symlink_metadata(&incremental) {
            Ok(meta) if meta.file_type().is_dir() => {
                let mut cleanable_rows = Vec::new();
                let mut unknown_rows = Vec::new();
                let mut lock_bytes = 0u64;
                match fs::read_dir(&incremental) {
                    Err(e) => {
                        let (a, l, f, newest, _) = dir_stats(&incremental);
                        let reason = format!(
                            "无法读取 incremental 目录（{}），占用统计可能不完整，保留",
                            e
                        );
                        profile_reasons.push(reason.clone());
                        unknown_rows.push(row(
                            RowKind::IncrementalUnit,
                            "incremental",
                            &incremental,
                            &p.relative,
                            &p.triple,
                            RowStatus::Unknown,
                            a,
                            l,
                            f,
                            newest,
                            vec![reason],
                        ));
                    }
                    Ok(entries) => {
                        for entry in entries.flatten() {
                            let crate_path = entry.path();
                            let crate_name = entry.file_name().to_string_lossy().to_string();
                            let Ok(ft) = entry.file_type() else {
                                continue;
                            };
                            if !ft.is_dir() {
                                let (a, l, f, newest) =
                                    file_stats(&crate_path).unwrap_or((0, 0, 0, None));
                                if ft.is_file() && crate_name == "CACHEDIR.TAG" {
                                    lock_bytes = lock_bytes.saturating_add(a);
                                    continue;
                                }
                                unknown_rows.push(row(
                                    RowKind::IncrementalUnit,
                                    crate_name.clone(),
                                    &crate_path,
                                    &p.relative,
                                    &p.triple,
                                    RowStatus::Protected,
                                    a,
                                    l,
                                    f,
                                    newest,
                                    vec!["incremental 下的未知文件，保留".to_string()],
                                ));
                                continue;
                            }
                            if !is_valid_crate_unit_name(&crate_name) {
                                let (a, l, f, newest, _) = dir_stats(&crate_path);
                                unknown_rows.push(row(
                                    RowKind::IncrementalUnit,
                                    crate_name.clone(),
                                    &crate_path,
                                    &p.relative,
                                    &p.triple,
                                    RowStatus::Protected,
                                    a,
                                    l,
                                    f,
                                    newest,
                                    vec!["未知的增量缓存目录结构，保留".to_string()],
                                ));
                                continue;
                            }
                            let Ok(children) = fs::read_dir(&crate_path) else {
                                unknown_rows.push(row(
                                    RowKind::IncrementalUnit,
                                    crate_name.clone(),
                                    &crate_path,
                                    &p.relative,
                                    &p.triple,
                                    RowStatus::Unknown,
                                    0,
                                    0,
                                    0,
                                    None,
                                    vec!["无法读取增量缓存目录，保留".to_string()],
                                ));
                                continue;
                            };
                            for child in children.flatten() {
                                let unit_path = child.path();
                                let unit_name = child.file_name().to_string_lossy().to_string();
                                let Ok(cft) = child.file_type() else {
                                    continue;
                                };
                                if cft.is_file()
                                    && unit_name.ends_with(".lock")
                                    && is_valid_session_name(unit_name.trim_end_matches(".lock"))
                                {
                                    if let Some((a, _, _, _)) = file_stats(&unit_path) {
                                        lock_bytes = lock_bytes.saturating_add(a);
                                    }
                                    continue;
                                }
                                let full_name = format!("{crate_name}/{unit_name}");
                                if !cft.is_dir() || !is_valid_session_name(&unit_name) {
                                    let (a, l, f, newest, _) = if cft.is_dir() {
                                        dir_stats(&unit_path)
                                    } else {
                                        let (a, l, f, newest) =
                                            file_stats(&unit_path).unwrap_or((0, 0, 0, None));
                                        (a, l, f, newest, None)
                                    };
                                    unknown_rows.push(row(
                                        RowKind::IncrementalUnit,
                                        full_name,
                                        &unit_path,
                                        &p.relative,
                                        &p.triple,
                                        RowStatus::Protected,
                                        a,
                                        l,
                                        f,
                                        newest,
                                        vec!["未知的增量缓存内容，保留".to_string()],
                                    ));
                                    continue;
                                }
                                match unit_snapshot(&unit_path) {
                                    Err(e) => {
                                        let (a, l, f, newest, _) = dir_stats(&unit_path);
                                        unknown_rows.push(row(
                                            RowKind::IncrementalUnit,
                                            full_name,
                                            &unit_path,
                                            &p.relative,
                                            &p.triple,
                                            RowStatus::Unknown,
                                            a,
                                            l,
                                            f,
                                            newest,
                                            vec![format!(
                                                "未识别的增量缓存内容，保留：{}",
                                                e.message
                                            )],
                                        ));
                                    }
                                    Ok(snapshot) => {
                                        let mut blockers: Vec<String> = Vec::new();
                                        let mut status = RowStatus::Cleanable;
                                        if ctx.shared {
                                            status = RowStatus::Protected;
                                            blockers.push("共享构建目录，默认保护".to_string());
                                        }
                                        if let Some(reason) = ctx
                                            .policy
                                            .candidate_block_reason(&p.build_profile, &unit_path)
                                        {
                                            status = RowStatus::Protected;
                                            blockers.push(reason);
                                        }
                                        if status == RowStatus::Cleanable {
                                            if let Some(reason) =
                                                ctx.policy.is_protected(&base.project_dir)
                                            {
                                                status = RowStatus::Protected;
                                                blockers
                                                    .push(format!("项目命中保护规则：{reason}"));
                                            }
                                        }
                                        if status == RowStatus::Cleanable && !cleanup_cargo_verified
                                        {
                                            status = RowStatus::Unknown;
                                            blockers.push(
                                                "未验证的 Cargo 版本，暂不开放清理".to_string(),
                                            );
                                        }
                                        if status == RowStatus::Cleanable {
                                            match profile_state {
                                                BuildState::Idle => {}
                                                BuildState::Building => {
                                                    status = RowStatus::Blocked;
                                                    blockers.extend(profile_reasons.clone());
                                                }
                                                BuildState::Unknown => {
                                                    status = RowStatus::Unknown;
                                                    blockers.extend(profile_reasons.clone());
                                                }
                                                BuildState::NotApplicable => {}
                                            }
                                        }
                                        let newest_ms = snapshot.newest_mtime_ms;
                                        let keep_cutoff =
                                            ctx.now_ms - i64::from(ctx.keep_days) * 86_400_000;
                                        let default_selected = status == RowStatus::Cleanable
                                            && (ctx.keep_days == 0 || newest_ms <= keep_cutoff);
                                        let mut r = row(
                                            RowKind::IncrementalUnit,
                                            full_name,
                                            &unit_path,
                                            &p.relative,
                                            &p.triple,
                                            status,
                                            snapshot.allocated_bytes,
                                            snapshot.logical_bytes,
                                            snapshot.files.len() as u64,
                                            Some(newest_ms),
                                            blockers,
                                        );
                                        r.default_selected = default_selected;
                                        let reclaimable = snapshot
                                            .files
                                            .iter()
                                            .filter(|f| f.nlink <= 1)
                                            .map(|f| f.blocks.saturating_mul(512))
                                            .sum::<u64>();
                                        r.reclaimable_bytes = reclaimable;
                                        r.shared_hardlink_bytes =
                                            snapshot.allocated_bytes.saturating_sub(reclaimable);
                                        if status == RowStatus::Cleanable {
                                            if let Some(build_id) = build_identity.clone() {
                                                let target_lock_snapshot = if same_dir {
                                                    None
                                                } else {
                                                    target_identity.clone().map(|tid| {
                                                        LockSnapshot {
                                                            path: display_path(
                                                                &p.target_profile
                                                                    .join(".cargo-lock"),
                                                            ),
                                                            identity: tid,
                                                        }
                                                    })
                                                };
                                                if !same_dir && target_lock_snapshot.is_none() {
                                                    r.status = RowStatus::Unknown;
                                                    r.reasons.push(
                                                        "目标目录构建锁缺失，状态未知".to_string(),
                                                    );
                                                    r.default_selected = false;
                                                    cleanable_rows.push(r);
                                                    continue;
                                                }
                                                let mut id_ok = true;
                                                let unit_str = match unit_path.to_str() {
                                                    Some(s) => s,
                                                    None => {
                                                        id_ok = false;
                                                        ""
                                                    }
                                                };
                                                let workspace_str =
                                                    base.workspace_root.to_str().unwrap_or("");
                                                let target_str = target_dir.to_str().unwrap_or("");
                                                let build_str = build_dir.to_str().unwrap_or("");
                                                let manifest_str =
                                                    base.manifest_path.to_str().unwrap_or("");
                                                if !id_ok
                                                    || workspace_str.is_empty()
                                                    || target_str.is_empty()
                                                    || build_str.is_empty()
                                                    || manifest_str.is_empty()
                                                {
                                                    r.status = RowStatus::Unknown;
                                                    r.reasons.push(
                                                        "路径不是有效 UTF-8，暂不清理".to_string(),
                                                    );
                                                    r.default_selected = false;
                                                    cleanable_rows.push(r);
                                                    continue;
                                                }
                                                let cid = candidate_id_for(&unit_path);
                                                let candidate = Candidate {
                                                    id: cid.clone(),
                                                    project_id: ctx.project_id.to_string(),
                                                    project_name: ctx.project_name.to_string(),
                                                    root: display_path(ctx.root),
                                                    manifest_path: manifest_str.to_string(),
                                                    workspace_root: workspace_str.to_string(),
                                                    target_dir: target_str.to_string(),
                                                    build_dir: build_str.to_string(),
                                                    profile_dir: display_path(&p.build_profile),
                                                    profile_label: p.relative.clone(),
                                                    triple: p.triple.clone(),
                                                    unit_path: unit_str.to_string(),
                                                    unit_name: unit_name.clone(),
                                                    crate_unit_name: crate_name.clone(),
                                                    snapshot: snapshot.clone(),
                                                    lock: LockSnapshot {
                                                        path: display_path(
                                                            &p.build_profile.join(".cargo-lock"),
                                                        ),
                                                        identity: build_id.clone(),
                                                    },
                                                    target_lock: target_lock_snapshot,
                                                    allocated_bytes: snapshot.allocated_bytes,
                                                    reclaimable_bytes: reclaimable,
                                                    shared_hardlink_bytes: snapshot
                                                        .allocated_bytes
                                                        .saturating_sub(reclaimable),
                                                    logical_bytes: snapshot.logical_bytes,
                                                    files: snapshot.files.len() as u64,
                                                    newest_mtime_ms: snapshot.newest_mtime_ms,
                                                    default_selected,
                                                    evidence_level: "RUNTIME_VERIFIED".to_string(),
                                                    cargo_version: ctx.cargo_version.to_string(),
                                                };
                                                r.candidate_id = Some(cid.clone());
                                                cleanable_rows.push(r);
                                                candidates.push(candidate);
                                                continue;
                                            }
                                        }
                                        cleanable_rows.push(r);
                                    }
                                }
                            }
                        }
                    }
                }
                // deterministic ordering: cleanable first by name, then protected/unknown
                cleanable_rows.sort_by(|a, b| a.name.cmp(&b.name));
                unknown_rows.sort_by(|a, b| a.name.cmp(&b.name));
                prof.cleanable_count = cleanable_rows
                    .iter()
                    .filter(|r| r.status == RowStatus::Cleanable)
                    .count();
                prof.cleanable_bytes = cleanable_rows
                    .iter()
                    .filter(|r| r.status == RowStatus::Cleanable)
                    .map(|r| r.reclaimable_bytes)
                    .sum();
                prof.incremental_bytes = lock_bytes.saturating_add(
                    cleanable_rows
                        .iter()
                        .chain(unknown_rows.iter())
                        .map(|r| r.allocated_bytes)
                        .sum::<u64>(),
                );
                // Only rows of Cleanable status count into incremental_bytes? total incremental
                // dir size includes every entry (cleanable + protected + unknown).
                prof.rows.extend(cleanable_rows);
                prof.rows.extend(unknown_rows);
            }
            Ok(_) => {
                let (a, l, f, newest, _) = dir_stats(&incremental);
                prof.rows.push(row(
                    RowKind::IncrementalUnit,
                    "incremental",
                    &incremental,
                    &p.relative,
                    &p.triple,
                    RowStatus::Protected,
                    a,
                    l,
                    f,
                    newest,
                    vec!["incremental 不是普通目录（符号链接等），保留".to_string()],
                ));
                prof.incremental_bytes = a;
            }
            Err(_) => {}
        }

        // ---- stat-only known artifact dirs ----
        for (dir_name, kind, label) in [
            (".fingerprint", RowKind::Fingerprint, "fingerprint"),
            ("deps", RowKind::Deps, "deps"),
            ("build", RowKind::Build, "build"),
            ("doc", RowKind::Doc, "doc"),
            ("examples", RowKind::Examples, "examples"),
        ] {
            let dir = p.build_profile.join(dir_name);
            if let Some(r) = stat_row_for_dir(&dir, kind, label, &p.relative, &p.triple) {
                match kind {
                    RowKind::Fingerprint => prof.fingerprint_bytes = r.allocated_bytes,
                    RowKind::Deps => prof.deps_bytes = r.allocated_bytes,
                    RowKind::Build => prof.build_bytes = r.allocated_bytes,
                    RowKind::Doc => prof.doc_bytes = r.allocated_bytes,
                    RowKind::Examples => prof.examples_bytes = r.allocated_bytes,
                    _ => {}
                }
                prof.rows.push(r);
            }
        }

        // ---- profile-level generated artifact bundle (R2) ----
        // Excludes root binaries, root .d files, unknown entries, doc/examples
        // and incremental sessions (which have their own R1 candidates).
        {
            let mut bundle_paths: Vec<PathBuf> = Vec::new();
            let mut bundle_blockers: Vec<String> = Vec::new();
            let mut bundle_targets: Vec<TreeTarget> = Vec::new();
            let mut bundle_alloc = 0u64;
            let mut bundle_reclaim = 0u64;
            let mut bundle_shared = 0u64;
            let mut bundle_files = 0u64;
            let mut bundle_newest: Option<i64> = None;
            for (dir_name, kind) in [
                ("deps", "deps"),
                (".fingerprint", "fingerprint"),
                ("build", "build"),
            ] {
                let dir = p.build_profile.join(dir_name);
                let Ok(meta) = fs::symlink_metadata(&dir) else {
                    continue;
                };
                if !meta.file_type().is_dir() {
                    bundle_blockers.push(format!("{} 不是普通目录，保留", dir_name));
                    continue;
                }
                if let Some(reason) = ctx.policy.is_protected(&dir) {
                    bundle_blockers.push(format!("{} 命中保护规则：{}", dir_name, reason));
                    continue;
                }
                if ctx.policy.is_excluded(&dir) {
                    bundle_blockers.push(format!("{} 已被排除", dir_name));
                    continue;
                }
                // Cargo creates empty build/ examples/ dirs for packages without
                // build scripts. An empty directory has nothing to delete and
                // must not block the rest of the profile bundle.
                let is_empty = fs::read_dir(&dir)
                    .map(|mut it| it.next().is_none())
                    .unwrap_or(false);
                if is_empty {
                    continue;
                }
                if let Err(reason) = validate_profile_artifact_dir(&dir, kind) {
                    bundle_blockers.push(format!("{} 结构无法确认：{}", dir_name, reason));
                    continue;
                }
                match tree_snapshot(&dir) {
                    Ok(snap) => {
                        // Protected files inside generated dirs always block the bundle.
                        if let Some(hit) = protected_tree_entry(&dir, &snap, ctx.policy) {
                            bundle_blockers.push(format!("{} 包含受保护内容：{}", dir_name, hit));
                            continue;
                        }
                        bundle_alloc = bundle_alloc.saturating_add(snap.allocated_bytes);
                        bundle_reclaim = bundle_reclaim.saturating_add(snap.reclaimable_bytes);
                        bundle_shared = bundle_shared.saturating_add(snap.shared_hardlink_bytes);
                        bundle_files = bundle_files.saturating_add(snap.files + snap.symlinks);
                        if snap.newest_mtime_ms > 0 {
                            bundle_newest = Some(
                                bundle_newest
                                    .map_or(snap.newest_mtime_ms, |n| n.max(snap.newest_mtime_ms)),
                            );
                        }
                        bundle_paths.push(dir.clone());
                        bundle_targets.push(TreeTarget {
                            path: display_path(&dir),
                            snapshot: snap,
                        });
                    }
                    Err(e) => bundle_blockers.push(format!("{} 无法验证：{}", dir_name, e.message)),
                }
            }
            let profile_has_blocks = !bundle_blockers.is_empty();
            let mut blockers = bundle_blockers;
            if ctx.shared {
                blockers.push("共享构建目录，默认保护".to_string());
            }
            if let Some(reason) = ctx.policy.is_protected(&p.build_profile) {
                blockers.push(format!("Profile 目录命中保护规则：{}", reason));
            }
            if !cleanup_cargo_verified {
                blockers.push(
                    "未验证的 Cargo 版本或项目工具链配置，暂不开放 Profile 构建产物清理"
                        .to_string(),
                );
            }
            match profile_state {
                BuildState::Idle => {}
                BuildState::Building => blockers.extend(profile_reasons.clone()),
                BuildState::Unknown => blockers.extend(profile_reasons.clone()),
                BuildState::NotApplicable => {}
            }
            if let Some(reason) = ctx.policy.is_protected(&base.project_dir) {
                blockers.push(format!("项目命中保护规则：{}", reason));
            }
            if !bundle_targets.is_empty() {
                let newest_ms = bundle_newest.unwrap_or(0);
                let keep_cutoff = ctx.now_ms - i64::from(ctx.keep_days) * 86_400_000;
                let stale = ctx.keep_days > 0 && newest_ms > 0 && newest_ms <= keep_cutoff;
                let cleanable = blockers.is_empty() && !profile_has_blocks;
                let mut r = row(
                    RowKind::ProfileArtifacts,
                    "deps + fingerprint + build",
                    &p.build_profile,
                    &p.relative,
                    &p.triple,
                    if cleanable {
                        RowStatus::Cleanable
                    } else if blockers
                        .iter()
                        .any(|b| b.contains("正在编译") || b.contains("构建锁"))
                    {
                        RowStatus::Blocked
                    } else {
                        RowStatus::Protected
                    },
                    bundle_alloc,
                    bundle_alloc,
                    bundle_files,
                    Some(newest_ms),
                    blockers.clone(),
                );
                r.reclaimable_bytes = if cleanable { bundle_reclaim } else { 0 };
                r.shared_hardlink_bytes = bundle_shared;
                r.cleanup_mode = "full".to_string();
                r.requires_rebuild = true;
                if cleanable {
                    let id =
                        asset_stable_id("rust_profile_artifacts", &display_path(&p.build_profile));
                    let mut evidence = vec![
                        "Cargo Profile 生成的 deps/.fingerprint/build 目录".to_string(),
                        format!("构建目录：{}", display_path(&p.build_profile)),
                    ];
                    if ctx.keep_days > 0 {
                        evidence.push(format!(
                            "最近写入时间{}超过保留天数 {}",
                            if stale { "已" } else { "未" },
                            ctx.keep_days
                        ));
                    }
                    let asset = AssetCandidate {
                        id: id.clone(),
                        project_id: Some(ctx.project_id.to_string()),
                        project_name: ctx.project_name.to_string(),
                        root: display_path(ctx.root),
                        ecosystem: "rust".to_string(),
                        kind: "rust_profile_artifacts".to_string(),
                        scope: "project".to_string(),
                        display_name: format!("Rust {} build artifacts", p.relative),
                        path: display_path(&p.build_profile),
                        targets: bundle_targets,
                        allocated_bytes: bundle_alloc,
                        reclaimable_bytes: bundle_reclaim,
                        shared_hardlink_bytes: bundle_shared,
                        logical_bytes: bundle_alloc,
                        files: bundle_files,
                        newest_mtime_ms: (newest_ms > 0).then_some(newest_ms),
                        cleanable: true,
                        reasons: Vec::new(),
                        default_selected: false,
                        requires_rebuild: true,
                        requires_reinstall: false,
                        requires_network: false,
                        risk: "medium".to_string(),
                        recovery: "下一次 Cargo 构建将重新编译依赖与构建脚本（耗时取决于依赖规模）"
                            .to_string(),
                        evidence,
                        lock: build_identity.clone().map(|id| LockSnapshot {
                            path: display_path(&p.build_profile.join(".cargo-lock")),
                            identity: id,
                        }),
                        target_lock: if same_dir {
                            None
                        } else {
                            target_identity.clone().map(|id| LockSnapshot {
                                path: display_path(&p.target_profile.join(".cargo-lock")),
                                identity: id,
                            })
                        },
                        cargo_version: Some(ctx.cargo_version.to_string()),
                        manifest_path: Some(display_path(&base.manifest_path)),
                        workspace_root: Some(display_path(&base.workspace_root)),
                        target_dir: Some(display_path(target_dir)),
                        build_dir: Some(display_path(build_dir)),
                        command_action: None,
                        command_cache_path: None,
                    };
                    if !same_dir && asset.target_lock.is_none() {
                        r.status = RowStatus::Unknown;
                        r.reasons.push("目标目录构建锁缺失，状态未知".to_string());
                        r.candidate_id = None;
                    } else {
                        r.candidate_id = Some(id.clone());
                        if stale {
                            r.default_selected = true;
                        }
                        profile_assets.push(asset);
                    }
                }
                prof.rows.push(r);
            } else if profile_has_blocks {
                let r = row(
                    RowKind::ProfileArtifacts,
                    "deps + fingerprint + build",
                    &p.build_profile,
                    &p.relative,
                    &p.triple,
                    RowStatus::Protected,
                    0,
                    0,
                    0,
                    None,
                    blockers,
                );
                prof.rows.push(r);
            }
        }

        // ---- root-level files: final binaries, dep-info, unknown -> protected ----
        let add_root_files = |dir: &Path, prof: &mut RustProfile, is_target_root: bool| {
            let Ok(entries) = fs::read_dir(dir) else {
                return;
            };
            let mut file_rows = Vec::new();
            let mut dir_rows = Vec::new();
            for entry in entries.flatten() {
                let path = entry.path();
                let name = entry.file_name().to_string_lossy().to_string();
                if name == ".cargo-lock" || name == "CACHEDIR.TAG" {
                    continue;
                }
                let Ok(ft) = entry.file_type() else {
                    continue;
                };
                if ft.is_file() {
                    if !is_target_root && base.bin_names.contains(&name) {
                        let (a, l, f, newest) = file_stats(&path).unwrap_or((0, 0, 0, None));
                        let r = row(
                            RowKind::Binary,
                            name.clone(),
                            &path,
                            &p.relative,
                            &p.triple,
                            RowStatus::Protected,
                            a,
                            l,
                            f,
                            newest,
                            vec!["最终二进制，保留（不清理候选二进制）".to_string()],
                        );
                        prof.binary_bytes = prof.binary_bytes.saturating_add(a);
                        file_rows.push(r);
                    } else if name.ends_with(".d") {
                        let (a, l, f, newest) = file_stats(&path).unwrap_or((0, 0, 0, None));
                        let r = row(
                            RowKind::Binary,
                            name.clone(),
                            &path,
                            &p.relative,
                            &p.triple,
                            RowStatus::Protected,
                            a,
                            l,
                            f,
                            newest,
                            vec!["构建产物附随文件，保留（不清理根目录 .d 文件）".to_string()],
                        );
                        prof.binary_bytes = prof.binary_bytes.saturating_add(a);
                        file_rows.push(r);
                    } else {
                        let (a, l, f, newest) = file_stats(&path).unwrap_or((0, 0, 0, None));
                        let r = row(
                            RowKind::Unknown,
                            name.clone(),
                            &path,
                            &p.relative,
                            &p.triple,
                            RowStatus::Protected,
                            a,
                            l,
                            f,
                            newest,
                            vec!["未知文件，保留".to_string()],
                        );
                        prof.unknown_bytes = prof.unknown_bytes.saturating_add(a);
                        file_rows.push(r);
                    }
                } else if ft.is_dir() {
                    if matches!(
                        name.as_str(),
                        "incremental" | ".fingerprint" | "deps" | "build" | "doc" | "examples"
                    ) {
                        continue;
                    }
                    let (a, l, f, newest, _) = dir_stats(&path);
                    let r = row(
                        RowKind::Unknown,
                        name.clone(),
                        &path,
                        &p.relative,
                        &p.triple,
                        RowStatus::Protected,
                        a,
                        l,
                        f,
                        newest,
                        vec!["未知目录，保留".to_string()],
                    );
                    prof.unknown_bytes = prof.unknown_bytes.saturating_add(a);
                    dir_rows.push(r);
                } else {
                    let r = row(
                        RowKind::Unknown,
                        name.clone(),
                        &path,
                        &p.relative,
                        &p.triple,
                        RowStatus::Protected,
                        0,
                        0,
                        0,
                        None,
                        vec!["符号链接或特殊文件，保留".to_string()],
                    );
                    dir_rows.push(r);
                }
            }
            file_rows.sort_by(|a, b| a.name.cmp(&b.name));
            dir_rows.sort_by(|a, b| a.name.cmp(&b.name));
            prof.rows.extend(file_rows);
            prof.rows.extend(dir_rows);
        };
        add_root_files(&p.build_profile, &mut prof, false);
        if !same_dir {
            add_root_files(&p.target_profile, &mut prof, true);
        }

        analysis.cleanable_bytes = analysis
            .cleanable_bytes
            .saturating_add(prof.cleanable_bytes);
        analysis.cleanable_count += prof.cleanable_count;
        analysis.profiles.push(prof);
    }

    // Sum profile-level bundle candidates and stale (standard-mode) subset.
    {
        let keep_cutoff = ctx.now_ms - i64::from(ctx.keep_days) * 86_400_000;
        for prof in &analysis.profiles {
            for r in &prof.rows {
                if r.kind == RowKind::ProfileArtifacts && r.status == RowStatus::Cleanable {
                    analysis.profile_cleanable_count += 1;
                    analysis.profile_cleanable_bytes = analysis
                        .profile_cleanable_bytes
                        .saturating_add(r.reclaimable_bytes);
                    let stale = ctx.keep_days > 0
                        && r.newest_mtime_ms
                            .map(|ms| ms > 0 && ms <= keep_cutoff)
                            .unwrap_or(false);
                    if stale {
                        analysis.standard_cleanable_count += 1;
                        analysis.standard_cleanable_bytes = analysis
                            .standard_cleanable_bytes
                            .saturating_add(r.reclaimable_bytes);
                    }
                }
            }
        }
    }
    if !profiles.is_empty() {
        analysis.build_state = if any_building {
            BuildState::Building
        } else if any_idle {
            BuildState::Idle
        } else if any_unknown {
            BuildState::Unknown
        } else {
            BuildState::Idle
        };
        if analysis.build_state == BuildState::Building {
            analysis
                .build_state_reasons
                .push("正在编译（Cargo 构建锁被占用），暂不可清理".to_string());
        }
    }
    if ctx.shared {
        // shared dirs are protected regardless of lock state; keep project status accurate
    }
    (analysis, candidates, profile_assets)
}

fn is_cargo_artifact_suffix(name: &str) -> bool {
    // Cargo artifact names are `<crate>-<16 lower hex>` before the first dot
    // (crate names may themselves contain hyphens).
    let stem = name.split('.').next().unwrap_or(name);
    let Some((_, hash)) = stem.rsplit_once('-') else {
        return false;
    };
    hash.len() == 16
        && hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

/// Cargo 1.95 macOS incremental CGU objects hardlinked into deps/ use
/// `<crate>.<opaque-hash>.<cgu>.rcgu.o` (no hyphen before the first hash).
fn is_dot_rcgu_object(name: &str) -> bool {
    let Some(rest) = name.strip_suffix(".rcgu.o") else {
        return false;
    };
    let parts: Vec<&str> = rest.split('.').collect();
    if parts.len() != 3 {
        return false;
    }
    let valid = |s: &str, min: usize, max: usize| {
        (min..=max).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    !parts[0].is_empty()
        && parts[0]
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && valid(parts[1], 8, 64)
        && valid(parts[2], 4, 16)
}

/// Cargo places root library outputs in deps/ as `lib<crate>.{rlib,dylib,so,a,d}`.
fn is_cargo_library_output(name: &str) -> bool {
    let Some(rest) = name.strip_prefix("lib") else {
        return false;
    };
    let Some((stem, ext)) = rest.rsplit_once('.') else {
        return false;
    };
    !stem.is_empty()
        && stem.len() <= 200
        && stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
        && matches!(ext, "rlib" | "dylib" | "so" | "a" | "d")
}

/// Cargo dependency-info sidecar (`<crate>.d`) in deps/.
fn is_cargo_dep_info(name: &str) -> bool {
    let Some(stem) = name.strip_suffix(".d") else {
        return false;
    };
    !stem.is_empty()
        && stem.len() <= 200
        && stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

fn is_cargo_dsym_dir(name: &str) -> bool {
    name.strip_suffix(".dSYM")
        .map(is_cargo_artifact_suffix)
        .unwrap_or(false)
}

fn validate_profile_artifact_dir(dir: &Path, kind: &str) -> Result<(), String> {
    let entries = fs::read_dir(dir).map_err(|e| e.to_string())?;
    let mut top = 0usize;
    for entry in entries.flatten() {
        top += 1;
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        let Ok(ft) = entry.file_type() else {
            return Err(format!("无法读取 {}", path.display()));
        };
        if ft.is_symlink() {
            return Err(format!("包含符号链接 {}", name));
        }
        match kind {
            "deps" => {
                if ft.is_dir() {
                    if !is_cargo_dsym_dir(&name) {
                        return Err(format!("deps 中出现无法归属的目录 {}", name));
                    }
                    for child in walkdir::WalkDir::new(&path).follow_links(false) {
                        let child = child.map_err(|e| e.to_string())?;
                        let cft = child.file_type();
                        if cft.is_symlink() {
                            return Err(format!("dSYM 包含符号链接 {}", child.path().display()));
                        }
                        if !cft.is_file() && !cft.is_dir() {
                            return Err(format!("dSYM 包含特殊文件 {}", child.path().display()));
                        }
                    }
                    continue;
                }
                if !ft.is_file() {
                    return Err(format!("deps 中出现非常规条目 {}", name));
                }
                if name == "CACHEDIR.TAG" {
                    continue;
                }
                if !is_cargo_artifact_suffix(&name)
                    && !is_dot_rcgu_object(&name)
                    && !is_cargo_library_output(&name)
                    && !is_cargo_dep_info(&name)
                {
                    return Err(format!("deps 中出现无法归属的文件 {}", name));
                }
            }
            "fingerprint" => {
                if !ft.is_dir() || !is_cargo_artifact_suffix(&name) {
                    return Err(format!("fingerprint 中出现无法归属的条目 {}", name));
                }
                let inner = fs::read_dir(&path).map_err(|e| e.to_string())?;
                for child in inner.flatten() {
                    let cft = match child.file_type() {
                        Ok(t) => t,
                        Err(_) => return Err("无法读取 fingerprint 子条目".to_string()),
                    };
                    let cname = child.file_name().to_string_lossy().to_string();
                    if cft.is_dir() || cft.is_symlink() {
                        return Err(format!("fingerprint 子条目类型异常 {}", cname));
                    }
                    let allowed = cname == "invoked.timestamp"
                        || cname.ends_with(".json")
                        || [
                            "lib-",
                            "bin-",
                            "test-",
                            "example-",
                            "build-script-",
                            "run-build-script-",
                            "output-",
                            "dep-",
                        ]
                        .iter()
                        .any(|p| cname.starts_with(p));
                    if !allowed {
                        return Err(format!("fingerprint 中出现未知文件 {}", cname));
                    }
                }
            }
            "build" => {
                if !ft.is_dir() || !is_cargo_artifact_suffix(&name) {
                    return Err(format!("build 中出现无法归属的条目 {}", name));
                }
                // Files inside build/<crate>-<hash>/ are outputs of that package's
                // build script; reject symlinks/special files but allow arbitrary
                // generated file names. Protected names still block via policy.
                for entry in walkdir::WalkDir::new(&path).follow_links(false) {
                    let entry = entry.map_err(|e| e.to_string())?;
                    let ft = entry.file_type();
                    if ft.is_symlink() {
                        return Err(format!("build 包含符号链接 {}", entry.path().display()));
                    }
                    if !ft.is_file() && !ft.is_dir() {
                        return Err(format!("build 包含特殊文件 {}", entry.path().display()));
                    }
                }
            }
            _ => return Err("未知构建产物类别".to_string()),
        }
    }
    if top == 0 {
        return Err("目录为空，无法确认构建产物归属".to_string());
    }
    Ok(())
}

fn protected_tree_entry(
    root: &Path,
    snapshot: &crate::tree::TreeSnapshot,
    policy: &ProtectionPolicy,
) -> Option<String> {
    if let Some(r) = policy.is_protected(root) {
        return Some(r);
    }
    for e in &snapshot.entries {
        let p = root.join(&e.rel_path);
        if let Some(r) = policy.is_protected(&p) {
            return Some(format!("{}（{}）", r, e.rel_path));
        }
        if policy.is_excluded(&p) {
            return Some(format!("已排除（{}）", e.rel_path));
        }
    }
    None
}

/// Swift/Node/etc. project status is display-only in R1.
pub fn non_rust_kind_hint(kind: ProjectKind) -> &'static str {
    match kind {
        ProjectKind::Rust => "Rust",
        ProjectKind::Node => "Node",
        ProjectKind::Go => "Go",
        ProjectKind::Python => "Python",
        ProjectKind::Swift => "Swift",
        ProjectKind::Git => "Git",
        ProjectKind::Other => "Other",
    }
}

#[allow(dead_code)]
fn _unused_unit_snapshot_type(_: UnitSnapshot, _: FileIdentity) {}

#[cfg(test)]
mod capability_tests {
    use super::*;

    #[test]
    fn sanitized_env_pins_active_toolchain_and_disables_auto_install() {
        let env = sanitized_env();
        let map: std::collections::HashMap<String, String> = env
            .iter()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().to_string(),
                    v.to_string_lossy().to_string(),
                )
            })
            .collect();
        assert_eq!(
            map.get("RUSTUP_AUTO_INSTALL").map(String::as_str),
            Some("0")
        );
        let has_rustup = std::process::Command::new("rustup")
            .arg("--version")
            .output()
            .map(|o| o.status.success())
            .unwrap_or(false);
        if has_rustup {
            let pinned = map.get("RUSTUP_TOOLCHAIN").cloned().unwrap_or_default();
            assert!(
                !pinned.is_empty(),
                "cargo probes must pin RUSTUP_TOOLCHAIN so project rust-toolchain files cannot switch/install toolchains"
            );
        }
    }

    #[test]
    fn cargo_capability_matrix_never_assumes_future_versions() {
        for v in ["1.94.0", "1.95.0", "1.95.7", "1.98.0"] {
            let c = cargo_capability(v);
            assert!(c.cleanup_enabled, "{v}: {c:?}");
            assert!(c.profile_artifacts_enabled && c.incremental_enabled);
            assert_eq!(c.profile, CAPABILITY_PROFILE_TARGET_BUILD_DIR);
        }
        for v in [
            "1.90.0",
            "1.96.0",
            "1.99.0",
            "1.100.0",
            "2.0.0",
            "",
            "cargo 1.95",
        ] {
            let c = cargo_capability(v);
            assert!(!c.cleanup_enabled, "{v}: {c:?}");
            assert!(!c.incremental_enabled && !c.profile_artifacts_enabled);
        }
        assert_eq!(
            cargo_capability("1.90.0").profile,
            "cargo_legacy_no_build_dir"
        );
    }
}
