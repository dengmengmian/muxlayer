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
use std::path::{Component, Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use crate::ecosystem::asset_stable_id;
use crate::fs_safety::{
    cargo_lock_path, is_valid_crate_unit_name, is_valid_session_name, probe_cargo_locks,
    unit_snapshot, CargoLockState,
};
use crate::inventory_source::{FsInventorySource, InventorySource};
use crate::platform::{meta_dev, meta_ino, os_bytes};
use crate::proc::{run_command_cancellable, CmdOutput};
use crate::protection::lexical_normalize;
use crate::protection::ProtectionPolicy;
use crate::tree::{TreeEntry, TreeSnapshot};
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

pub const CAPABILITY_PROFILE_LEGACY_TARGET: &str = "cargo_legacy_target_layout_v1";

/// Capability matrix from real isolated builds (2026-12-28, verified on this
/// machine with toolchains 1.90.0 / 1.94.0 / 1.95.0 / 1.98.0):
/// - 1.90: metadata lacks `build_directory` (build-dir was unstable), but the
///   default target layout, `.cargo-lock`, incremental dirs, fingerprint dirs,
///   `deps` artifacts and dot rcgu objects are identical to 1.94+. Cleanup is
///   only allowed when build_dir == target_dir (no unsupported build-dir split
///   configured).
/// - 1.94 / 1.95 / 1.98: metadata exposes identical `build_directory`, lock
///   files, fingerprint/deps naming and incremental sessions.
/// - Other versions remain read-only until re-verified.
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
            profile: CAPABILITY_PROFILE_LEGACY_TARGET,
            cleanup_enabled: true,
            profile_artifacts_enabled: true,
            incremental_enabled: true,
            reason: "已验证 Cargo 1.90 默认 target 布局/构建锁/产物结构（不支持拆分 build-dir）"
                .to_string(),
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
    format!("u{:016x}", fnv1a(os_bytes(unit_path.as_os_str())))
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
    if p.is_empty() {
        // The filesystem root "/" has no normal components but still covers
        // every absolute path (used by whole-disk worktree discovery).
        return parent.is_absolute();
    }
    c.len() >= p.len() && c[..p.len()] == p[..]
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

fn cargo_version_cache(
) -> &'static std::sync::Mutex<std::collections::HashMap<String, String>> {
    static CACHE: OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, String>>,
    > = OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn version_cache_key(program: &std::ffi::OsStr) -> String {
    format!(
        "{}|{}",
        program.to_string_lossy(),
        file_evidence_signature(Path::new(program))
    )
}

pub fn cargo_version_cancellable(cancel: Option<&dyn Fn() -> bool>) -> Option<String> {
    let env = sanitized_env();
    let program = resolve_cargo_program(&env).unwrap_or_else(|_| OsString::from("cargo"));
    let key = version_cache_key(&program);
    if let Ok(cache) = cargo_version_cache().lock() {
        if let Some(v) = cache.get(&key) {
            return Some(v.clone());
        }
    }
    let out = crate::proc::with_reason("cargo_version", || {
        run_cargo_cancellable(&["--version"], None, 5_000, cancel)
    });
    let version = if out.ok() {
        parse_cargo_version(&out.stdout_lossy())
    } else {
        None
    };
    if let Some(v) = &version {
        if let Ok(mut cache) = cargo_version_cache().lock() {
            cache.insert(key, v.clone());
        }
    }
    version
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
    let key = version_cache_key(&program);
    if let Ok(cache) = cargo_version_cache().lock() {
        if let Some(v) = cache.get(&key) {
            return Some(v.clone());
        }
    }
    let out = crate::proc::with_reason("cargo_version_env", || {
        run_command_cancellable(
            std::ffi::OsStr::new(&program),
            &[OsString::from("--version")],
            home.as_deref(),
            env,
            Duration::from_millis(5_000),
            64 * 1024,
            cancel,
        )
    });
    let version = if out.ok() {
        parse_cargo_version(&out.stdout_lossy())
    } else {
        None
    };
    if let Some(v) = &version {
        if let Ok(mut cache) = cargo_version_cache().lock() {
            cache.insert(key, v.clone());
        }
    }
    version
}

pub fn is_verified_cargo_version(version: &str) -> bool {
    cargo_capability(version).cleanup_enabled
}

/// Statically parsed `rust-toolchain(.toml)` declaration. The file is never
/// handed to rustup for implicit installation; resolution only matches an
/// already-installed toolchain directory under `RUSTUP_HOME/toolchains`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PinnedToolchain {
    pub file: String,
    /// Directory containing the toolchain file (project dir or an ancestor).
    pub source_dir: PathBuf,
    /// Raw channel string (e.g. `1.90.0`, `stable`) or custom path.
    pub channel: Option<String>,
    pub custom_path: Option<String>,
    /// Name of the matched installed toolchain directory.
    pub resolved_name: Option<String>,
    /// Version parsed from the installed toolchain directory (e.g. `1.95.0`).
    pub resolved_version: Option<String>,
    pub installed: bool,
    /// Parse / resolution failure reason (read-only in that case).
    pub error: Option<String>,
}

impl PinnedToolchain {
    /// Canonical descriptor for change detection during plan revalidation.
    pub fn pin_key(&self) -> String {
        format!(
            "file={};source={};channel={};path={};resolved={};version={}",
            self.file,
            self.source_dir.display(),
            self.channel.as_deref().unwrap_or(""),
            self.custom_path.as_deref().unwrap_or(""),
            self.resolved_name.as_deref().unwrap_or(""),
            self.resolved_version.as_deref().unwrap_or("")
        )
    }
    pub fn is_usable(&self) -> Option<&str> {
        if self.error.is_some() || self.custom_path.is_some() || !self.installed {
            None
        } else {
            self.resolved_version.as_deref()
        }
    }
}

#[derive(Debug, Clone)]
pub struct RustBase {
    pub manifest_path: PathBuf,
    pub project_dir: PathBuf,
    pub workspace_root: PathBuf,
    pub target_dir: Option<PathBuf>,
    pub build_dir: Option<PathBuf>,
    /// Metadata had no `build_directory` field (Cargo <= 1.90 legacy layout):
    /// build_dir was derived as target_dir.
    pub build_dir_from_legacy_default: bool,
    pub bin_names: Vec<String>,
    pub is_workspace: bool,
    /// Project contains rust-toolchain(.toml): cleanup requires the declared
    /// toolchain to be installed & verified; scanning never switches/installs.
    pub toolchain_pinned: bool,
    pub pinned: Option<PinnedToolchain>,
    pub pin_key: Option<String>,
    /// Actual `cargo --version` of the pinned toolchain binary that produced
    /// the metadata probe (None when no usable pin or the probe was skipped).
    pub pinned_probe_version: Option<String>,
    /// Workspace member manifests reported by this probe (canonical paths);
    /// reused to avoid one `cargo metadata` per workspace member.
    pub member_manifests: Vec<PathBuf>,
    pub error: Option<String>,
}

fn strip_toml_comment(line: &str) -> &str {
    let mut in_double = false;
    let mut in_single = false;
    let mut prev_backslash = false;
    for (i, ch) in line.char_indices() {
        match ch {
            '"' if !in_single && !prev_backslash => in_double = !in_double,
            '\'' if !in_double => in_single = !in_single,
            '#' if !in_double && !in_single => return &line[..i],
            _ => {}
        }
        prev_backslash = ch == '\\' && !prev_backslash;
    }
    line
}

fn parse_toml_string_value(raw: &str) -> Option<String> {
    let v = raw.trim();
    if v.len() >= 2 && v.starts_with('"') && v.ends_with('"') {
        let inner = &v[1..v.len() - 1];
        let mut out = String::new();
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c == '\\' {
                match chars.next() {
                    Some('n') => out.push('\n'),
                    Some('t') => out.push('\t'),
                    Some(other) => out.push(other),
                    None => return None,
                }
            } else {
                out.push(c);
            }
        }
        Some(out)
    } else if v.len() >= 2 && v.starts_with('\'') && v.ends_with('\'') {
        Some(v[1..v.len() - 1].to_string())
    } else if !v.is_empty()
        && v.len() <= 128
        && v.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'/'))
    {
        Some(v.to_string())
    } else {
        None
    }
}

fn valid_channel_token(token: &str) -> bool {
    !token.is_empty()
        && token.len() <= 64
        && token
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
}

fn parse_toolchain_content(
    text: &str,
    is_toml_file: bool,
) -> Result<(Option<String>, Option<String>), String> {
    let looks_toml = is_toml_file || text.contains("[toolchain]");
    if !looks_toml {
        let mut lines = text
            .lines()
            .map(|l| strip_toml_comment(l).trim())
            .filter(|l| !l.is_empty());
        let first = lines
            .next()
            .ok_or_else(|| "rust-toolchain 文件为空".to_string())?;
        if first.contains('=') {
            return Err("rust-toolchain 格式无法解析".to_string());
        }
        if lines.next().is_some() {
            return Err("rust-toolchain 包含多行非标准内容".to_string());
        }
        if !valid_channel_token(first) {
            return Err("rust-toolchain 指定的通道名无效".to_string());
        }
        return Ok((Some(first.to_string()), None));
    }
    let mut section = String::new();
    let mut channel: Option<String> = None;
    let mut path: Option<String> = None;
    for raw in text.lines() {
        let line = strip_toml_comment(raw).trim();
        if line.is_empty() {
            continue;
        }
        if line.starts_with('[') {
            if !line.ends_with(']') {
                return Err("rust-toolchain.toml 段落格式无效".to_string());
            }
            section = line[1..line.len() - 1].trim().to_string();
            continue;
        }
        if section != "toolchain" {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            return Err("rust-toolchain.toml 存在无法解析的行".to_string());
        };
        let key = key.trim();
        if key != "channel" && key != "path" {
            // components / targets / profile / other keys are irrelevant for
            // layout resolution and may use array syntax.
            continue;
        }
        let Some(parsed) = parse_toml_string_value(value) else {
            return Err(format!("rust-toolchain.toml 字段 {key} 的值无法解析"));
        };
        match key {
            "channel" => channel = Some(parsed),
            "path" => path = Some(parsed),
            _ => {}
        }
    }
    if channel.is_none() && path.is_none() {
        return Err("rust-toolchain.toml 未声明 channel 或 path".to_string());
    }
    if let Some(ch) = &channel {
        if !valid_channel_token(ch) {
            return Err("rust-toolchain.toml 的 channel 无效".to_string());
        }
    }
    if let Some(p) = &path {
        if p.is_empty() || p.contains('\0') || p.len() > 1024 {
            return Err("rust-toolchain.toml 的 path 无效".to_string());
        }
    }
    Ok((channel, path))
}

fn version_from_toolchain_dir(name: &str) -> Option<String> {
    let first = name.split('-').next()?;
    let parts: Vec<&str> = first.split('.').collect();
    if parts.len() == 3
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        Some(first.to_string())
    } else {
        None
    }
}

fn installed_toolchain_entries(rustup_home: &Path) -> Vec<(String, Option<String>)> {
    let mut out = Vec::new();
    let Ok(entries) = fs::read_dir(rustup_home.join("toolchains")) else {
        return out;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().to_string();
        let real = fs::canonicalize(entry.path()).unwrap_or_else(|_| entry.path());
        let canonical_name = real
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        out.push((name, version_from_toolchain_dir(&canonical_name)));
    }
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn rustup_home_dir() -> Option<PathBuf> {
    std::env::var_os("RUSTUP_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".rustup")))
}

/// Parse and resolve a project `rust-toolchain(.toml)` declaration statically
/// against already-installed toolchains. Never calls rustup and never installs.
pub fn resolve_pinned_toolchain(
    project_dir: &Path,
    rustup_home: Option<&Path>,
) -> Option<PinnedToolchain> {
    // Match rustup lookup: walk from the project dir upwards; within a
    // directory `rust-toolchain` is the legacy format. If both files coexist
    // in the same directory we conservatively refuse to guess.
    let mut found: Option<(PathBuf, &'static str, bool)> = None;
    let mut dir_opt = Some(project_dir.to_path_buf());
    for _ in 0..64 {
        let Some(dir) = dir_opt else { break };
        let has_legacy = fs::symlink_metadata(dir.join("rust-toolchain")).is_ok();
        let has_toml = fs::symlink_metadata(dir.join("rust-toolchain.toml")).is_ok();
        if has_legacy && has_toml {
            found = Some((dir, "", true));
            break;
        }
        if has_legacy {
            found = Some((dir, "rust-toolchain", false));
            break;
        }
        if has_toml {
            found = Some((dir, "rust-toolchain.toml", false));
            break;
        }
        dir_opt = dir.parent().map(|p| p.to_path_buf());
    }
    let (source_dir, file, ambiguous) = found?;
    let mut pin = PinnedToolchain {
        file: file.to_string(),
        source_dir: source_dir.clone(),
        channel: None,
        custom_path: None,
        resolved_name: None,
        resolved_version: None,
        installed: false,
        error: None,
    };
    if ambiguous {
        pin.file = "rust-toolchain(+rust-toolchain.toml)".to_string();
        pin.error = Some(
            "同一目录同时存在 rust-toolchain 与 rust-toolchain.toml，无法安全判定实际生效工具链，仅只读"
                .to_string(),
        );
        return Some(pin);
    }
    let path = source_dir.join(file);
    let Ok(meta) = fs::symlink_metadata(&path) else {
        pin.error = Some("无法读取工具链配置文件".to_string());
        return Some(pin);
    };
    if !meta.file_type().is_file() {
        pin.error = Some("工具链配置不是普通文件（符号链接等），仅为只读".to_string());
        return Some(pin);
    }
    if meta.len() > 64 * 1024 {
        pin.error = Some("工具链配置文件过大".to_string());
        return Some(pin);
    }
    let text = match fs::read_to_string(&path) {
        Ok(t) => {
            crate::access::record_manifest_read(
                crate::access::current_consumer(),
                t.len() as u64,
            );
            t
        }
        Err(_) => {
            pin.error = Some("工具链配置文件无法读取".to_string());
            return Some(pin);
        }
    };
    let (channel, custom_path) = match parse_toolchain_content(&text, file == "rust-toolchain.toml")
    {
        Ok(v) => v,
        Err(e) => {
            pin.error = Some(e);
            return Some(pin);
        }
    };
    pin.channel = channel.clone();
    pin.custom_path = custom_path.clone();
    if custom_path.is_some() {
        pin.error =
            Some("项目声明了自定义路径工具链（path），无法安全确认构建布局，仅只读".to_string());
        return Some(pin);
    }
    let Some(channel) = channel else {
        pin.error = Some("未声明工具链通道".to_string());
        return Some(pin);
    };
    let home = match rustup_home
        .map(|p| p.to_path_buf())
        .or_else(rustup_home_dir)
    {
        Some(h) => h,
        None => {
            pin.error = Some("无法确定 RUSTUP_HOME，仅只读".to_string());
            return Some(pin);
        }
    };
    let entries = installed_toolchain_entries(&home);
    let version_like = channel
        .bytes()
        .next()
        .map(|b| b.is_ascii_digit())
        .unwrap_or(false);
    let mut matched: Option<(String, Option<String>)> = None;
    for exact in [true, false] {
        for (name, version) in &entries {
            let hit = if exact {
                name == &channel
            } else if version_like {
                name.starts_with(&format!("{channel}-")) || name.starts_with(&format!("{channel}."))
            } else {
                name.starts_with(&format!("{channel}-"))
            };
            if hit && version.is_some() {
                matched = Some((name.clone(), version.clone()));
                break;
            }
        }
        if matched.is_some() {
            break;
        }
    }
    match matched {
        Some((name, version)) => {
            pin.installed = true;
            pin.resolved_name = Some(name);
            pin.resolved_version = version;
        }
        None => {
            pin.error = Some(format!(
                "项目指定的工具链 {channel} 未在本机已安装工具链中找到；扫描不会安装或切换工具链，仅只读分析"
            ));
        }
    }
    Some(pin)
}

fn resolve_pin_for_base(base: &mut RustBase, env: &[(OsString, OsString)]) {
    let rustup_home = env
        .iter()
        .find(|(k, _)| k == std::ffi::OsStr::new("RUSTUP_HOME"))
        .map(|(_, v)| PathBuf::from(v))
        .or_else(|| {
            env.iter()
                .find(|(k, _)| k == std::ffi::OsStr::new("HOME"))
                .map(|(_, v)| PathBuf::from(v).join(".rustup"))
        });
    let pin = resolve_pinned_toolchain(&base.project_dir, rustup_home.as_deref());
    match pin {
        Some(p) => {
            base.toolchain_pinned = true;
            base.pin_key = Some(p.pin_key());
            base.pinned = Some(p);
        }
        None => {
            base.toolchain_pinned = false;
            base.pin_key = None;
            base.pinned = None;
        }
    }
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

fn file_evidence_signature(path: &Path) -> String {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                format!(
                    "{}:{}:{}:{}.{}:{}.{}",
                    m.dev(),
                    m.ino(),
                    m.len(),
                    m.mtime(),
                    m.mtime_nsec(),
                    m.ctime(),
                    m.ctime_nsec()
                )
            }
            #[cfg(not(unix))]
            {
                format!("{}:{:?}", m.len(), m.modified().ok())
            }
        }
        Err(_) => "missing".to_string(),
    }
}

/// Content-independent, metadata-based signature of every input that can
/// change `cargo metadata` output for a project: manifests, lockfiles, pin
/// files and ancestor `.cargo/config(.toml)` files, plus the pinned toolchain
/// environment. Ordinary source edits never change it.
fn probe_input_signature(
    project_dir: &Path,
    manifest_path: &Path,
    env: &[(OsString, OsString)],
) -> String {
    let mut parts: Vec<String> = Vec::new();
    parts.push(format!("manifest:{}", file_evidence_signature(manifest_path)));
    parts.push(format!("dir:{}", project_dir.to_string_lossy()));
    let names = [
        "Cargo.toml",
        "Cargo.lock",
        "rust-toolchain",
        "rust-toolchain.toml",
        ".cargo/config.toml",
        ".cargo/config",
    ];
    let mut cur = Some(project_dir);
    for _ in 0..16 {
        let Some(dir) = cur else { break };
        for name in names {
            let p = dir.join(name);
            parts.push(format!("{}={}", p.to_string_lossy(), file_evidence_signature(&p)));
        }
        cur = dir.parent();
    }
    for key in [
        "RUSTUP_TOOLCHAIN",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "CARGO_BUILD_RUSTC_WRAPPER",
        "RUSTC",
        "CARGO_NET_OFFLINE",
    ] {
        if let Some((_, v)) = env.iter().find(|(k, _)| k == std::ffi::OsStr::new(key)) {
            parts.push(format!("env:{key}={}", v.to_string_lossy()));
        }
    }
    if let Ok(program) = resolve_cargo_program(env) {
        parts.push(format!("cargo:{}", program.to_string_lossy()));
    }
    fnv1a_hex_parts(&parts)
}

fn fnv1a_hex_parts(parts: &[String]) -> String {
    let mut hash: u64 = 0xcbf29ce484222325;
    for part in parts {
        for b in part.as_bytes() {
            hash ^= u64::from(*b);
            hash = hash.wrapping_mul(0x100000001b3);
        }
        hash ^= 0xff;
        hash = hash.wrapping_mul(0x100000001b3);
    }
    format!("{hash:016x}")
}

fn rust_probe_cache() -> &'static std::sync::Mutex<std::collections::HashMap<String, RustBase>> {
    static CACHE: OnceLock<std::sync::Mutex<std::collections::HashMap<String, RustBase>>> =
        OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

fn probe_cache_get(key: &str) -> Option<RustBase> {
    let cache = rust_probe_cache().lock().ok()?;
    cache.get(key).cloned()
}

fn probe_cache_put(key: String, base: &RustBase) {
    if let Ok(mut cache) = rust_probe_cache().lock() {
        if cache.len() >= 2048 && !cache.contains_key(&key) {
            cache.clear();
        }
        cache.insert(key, base.clone());
    }
}

/// Cached wrapper around `probe_project_into`: hit only when every metadata
/// input (manifest/lock/pin/config/toolchain env) is unchanged.
fn probe_with_cache(
    mut base: RustBase,
    project_dir: &Path,
    manifest_path: &Path,
    env: &[(OsString, OsString)],
    cancel: Option<&dyn Fn() -> bool>,
) -> RustBase {
    let key = probe_input_signature(project_dir, manifest_path, env);
    if let Some(mut cached) = probe_cache_get(&key) {
        // Keep caller identity paths fresh while reusing measured metadata.
        cached.manifest_path = manifest_path.to_path_buf();
        cached.project_dir = project_dir.to_path_buf();
        return cached;
    }
    probe_project_into(&mut base, project_dir, manifest_path, env, cancel);
    let cancelled = cancel.map(|f| f()).unwrap_or(false);
    if base.error.is_none() && !cancelled {
        probe_cache_put(key, &base);
    }
    base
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
        build_dir_from_legacy_default: false,
        bin_names: Vec::new(),
        is_workspace: false,
        toolchain_pinned: fs::symlink_metadata(project_dir.join("rust-toolchain")).is_ok()
            || fs::symlink_metadata(project_dir.join("rust-toolchain.toml")).is_ok(),
        error: None,
        pinned: None,
        pin_key: None,
        pinned_probe_version: None,
        member_manifests: Vec::new(),
    };
    let env = sanitized_env();
    resolve_pin_for_base(&mut base, &env);
    probe_with_cache(base, project_dir, manifest_path, &env, cancel)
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
        build_dir_from_legacy_default: false,
        bin_names: Vec::new(),
        is_workspace: false,
        toolchain_pinned: fs::symlink_metadata(project_dir.join("rust-toolchain")).is_ok()
            || fs::symlink_metadata(project_dir.join("rust-toolchain.toml")).is_ok(),
        error: None,
        pinned: None,
        pin_key: None,
        pinned_probe_version: None,
        member_manifests: Vec::new(),
    };
    resolve_pin_for_base(&mut base, env);
    probe_with_cache(base, project_dir, manifest_path, env, cancel)
}

fn probe_project_into(
    base: &mut RustBase,
    project_dir: &Path,
    manifest_path: &Path,
    env: &[(OsString, OsString)],
    cancel: Option<&dyn Fn() -> bool>,
) {
    let mut owned_env: Option<Vec<(OsString, OsString)>> = None;
    if let Some(pin) = &base.pinned {
        if pin.is_usable().is_some() {
            if let Some(name) = pin.resolved_name.clone() {
                let mut env_override: Vec<(OsString, OsString)> = env
                    .iter()
                    .filter(|(k, _)| k != std::ffi::OsStr::new("RUSTUP_TOOLCHAIN"))
                    .cloned()
                    .collect();
                env_override.push((OsString::from("RUSTUP_TOOLCHAIN"), OsString::from(name)));
                owned_env = Some(env_override);
            }
        }
    }
    let env: &[(OsString, OsString)] = match &owned_env {
        Some(e) => e,
        None => env,
    };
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
    if let Some(pin) = &base.pinned {
        if pin.is_usable().is_some() {
            base.pinned_probe_version = cargo_version_with_env(env, cancel);
        }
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
    let project_id = crate::proc::anonymous_id("proj", &project_dir.to_string_lossy());
    let out = crate::proc::with_process_fields(
        "cargo_metadata",
        Some(project_id),
        None,
        None,
        || {
            run_command_cancellable(
                std::ffi::OsStr::new(&program),
                &args,
                Some(project_dir),
                env,
                Duration::from_millis(METADATA_TIMEOUT_MS),
                4 * 1024 * 1024,
                cancel,
            )
        },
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
    let (Some(workspace_root), Some(target_directory)) = (workspace_root, target_directory) else {
        base.error = Some("cargo metadata 未提供 workspace_root / target_directory".to_string());
        return;
    };
    base.workspace_root = canon_path(Path::new(workspace_root));
    base.target_dir = Some(canon_path(Path::new(target_directory)));
    match build_directory {
        Some(build) => {
            base.build_dir = Some(canon_path(Path::new(build)));
        }
        None => {
            // Cargo 1.90 and earlier: no build_directory field; the legacy
            // layout builds directly inside target_directory.
            base.build_dir = base.target_dir.clone();
            base.build_dir_from_legacy_default = true;
        }
    }
    base.member_manifests.clear();
    if let Some(packages) = json.get("packages").and_then(|v| v.as_array()) {
        let mut bins = HashSet::new();
        for pkg in packages {
            if let Some(mp) = pkg.get("manifest_path").and_then(|v| v.as_str()) {
                base.member_manifests.push(canon_path(Path::new(mp)));
            }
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
            .map(|text| {
                crate::access::record_manifest_read(
                    crate::access::current_consumer(),
                    text.len() as u64,
                );
                text.lines().any(|l| l.trim().starts_with("[workspace"))
            })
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
    /// Optional cancellation check threaded into tree snapshots.
    pub cancel: Option<&'a dyn Fn() -> bool>,
    /// Shared inventory source; when present all target/profile listing and
    /// directory summaries come from the published index (no WalkDir).
    pub source: Option<&'a dyn InventorySource>,
}

static FS_SOURCE: FsInventorySource = FsInventorySource;

fn source_of<'a>(source: Option<&'a dyn InventorySource>) -> &'a dyn InventorySource {
    source.unwrap_or(&FS_SOURCE)
}

fn dir_stats(
    source: &dyn InventorySource,
    path: &Path,
) -> (u64, u64, u64, Option<i64>, Option<String>) {
    let facts = source.summary(path);
    let err = if facts.accessible && facts.size_known {
        None
    } else {
        facts.error.or_else(|| Some("inventory_incomplete".to_string()))
    };
    (
        facts.allocated_bytes,
        facts.logical_bytes,
        facts.files,
        facts.mtime_ms,
        err,
    )
}

fn file_stats(
    source: &dyn InventorySource,
    path: &Path,
) -> Option<(u64, u64, u64, Option<i64>)> {
    let facts = source.summary(path);
    if facts.kind != "file" {
        return None;
    }
    Some((
        facts.allocated_bytes,
        facts.logical_bytes,
        facts.files,
        facts.mtime_ms,
    ))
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
    cargo_lock_path(dir).is_some()
}

/// Path of the Cargo lock file for a profile dir. Falls back to `.cargo-lock`
/// only for display; callers already failed the state check when no lock
/// exists.
fn lock_path_for(dir: &Path) -> PathBuf {
    cargo_lock_path(dir).unwrap_or_else(|| dir.join(".cargo-lock"))
}

fn has_markers(source: &dyn InventorySource, dir: &Path) -> bool {
    ["incremental", ".fingerprint", "deps", "build"]
        .iter()
        .any(|name| !source.summary(&dir.join(name)).kind.is_empty())
}

fn discover_profile_dirs(
    source: &dyn InventorySource,
    build_dir: &Path,
    target_dir: &Path,
) -> (Vec<ProfileDir>, Option<String>) {
    let mut found = Vec::new();
    let entries = match source.list_dir(build_dir) {
        Ok(entries) => entries,
        // Never built (target dir absent) is a normal idle project, not a
        // metadata/read failure.
        Err(e) if e.contains("not found") || e.contains("No such file") || e.contains("not_found_in_inventory") || e.contains("not_in_inventory") => {
            return (found, None)
        }
        Err(e) => {
            return (
                found,
                Some(format!("无法读取构建目录（{}），占用统计可能不完整", e)),
            )
        }
    };
    for entry in entries {
        if !entry.is_dir() {
            continue;
        }
        let dir = entry.path.clone();
        if has_lock(&dir) && has_markers(source, &dir) {
            let name = entry.name.clone();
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
        let Ok(children) = source.list_dir(&dir) else {
            continue;
        };
        for child in children {
            if !child.is_dir() {
                continue;
            }
            let grand = child.path.clone();
            if has_lock(&grand) && has_markers(source, &grand) {
                let triple = entry.name.clone();
                let label = child.name.clone();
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
        unit_count: 0,
    }
}

fn stat_row_for_dir(
    source: &dyn InventorySource,
    dir: &Path,
    kind: RowKind,
    name: &str,
    profile: &str,
    triple: &Option<String>,
) -> Option<RustRow> {
    let facts = source.summary(dir);
    if facts.kind != "dir" {
        return None;
    }
    let (alloc, logical, files, newest, error) = dir_stats(source, dir);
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
    let source = source_of(ctx.source);
    let pin_key = base.pin_key.clone();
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
        cargo_version_verified: false,
        error: base.error.clone(),
        profiles: Vec::new(),
        cleanable_bytes: 0,
        cleanable_count: 0,
        profile_cleanable_bytes: 0,
        profile_cleanable_count: 0,
        standard_cleanable_bytes: 0,
        standard_cleanable_count: 0,
        custom_dir: false,
        effective_cargo_version: String::new(),
        toolchain_pin: pin_key.clone(),
        fully_regenerable_dirs: Vec::new(),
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

    // ---- effective capability (active vs statically resolved pinned toolchain) ----
    let active_cap = cargo_capability(ctx.cargo_version);
    let active_ok = ctx.cargo_verified && active_cap.cleanup_enabled;
    let mut effective_version = ctx.cargo_version.to_string();
    let mut capability_ok = active_ok;
    let mut capability_profile = active_cap.profile;
    if let Some(pin) = &base.pinned {
        analysis
            .build_state_reasons
            .push(format!("项目通过 {} 固定工具链", pin.file));
        match pin.is_usable() {
            Some(version) => {
                effective_version = version.to_string();
                let cap = cargo_capability(version);
                capability_profile = cap.profile;
                let actual_ok = base.pinned_probe_version.as_deref() == Some(version);
                if !actual_ok {
                    capability_ok = false;
                    analysis.build_state_reasons.push(format!(
                        "Cargo 版本可用性：项目固定工具链 {} 的实际 cargo --version 为 {}，无法确认构建布局与清理能力，仅只读分析",
                        version,
                        base.pinned_probe_version.as_deref().unwrap_or("未知")
                    ));
                } else if !cap.cleanup_enabled {
                    capability_ok = false;
                    analysis.build_state_reasons.push(format!(
                        "Cargo 版本可用性：项目固定工具链 {version} 未列入已验证清理能力，仅只读分析"
                    ));
                } else if cap.profile == CAPABILITY_PROFILE_LEGACY_TARGET && !same_dir {
                    capability_ok = false;
                    analysis.build_state_reasons.push(format!(
                        "Cargo 版本可用性：项目固定工具链 {version} 不支持拆分 build-dir 布局，无法安全确认产物归属，仅只读分析"
                    ));
                } else {
                    capability_ok = true;
                }
            }
            None => {
                capability_ok = false;
                analysis.build_state_reasons.push(format!(
                    "Cargo 版本可用性：{}",
                    pin.error
                        .clone()
                        .unwrap_or_else(|| "项目固定工具链不可用，仅只读分析".to_string())
                ));
            }
        }
    } else if !ctx.cargo_verified {
        analysis.build_state_reasons.push(format!(
            "Cargo 版本可用性：未验证的 Cargo 版本（{}），仅支持已验证的能力组合（Cargo 1.90.x / 1.94.x / 1.95.x / 1.98.x）；暂不开放清理",
            if ctx.cargo_version.is_empty() {
                "未知"
            } else {
                ctx.cargo_version
            }
        ));
    }
    analysis.effective_cargo_version = effective_version.clone();
    let cleanup_cargo_verified = capability_ok && base.error.is_none();
    analysis.cargo_version_verified = cleanup_cargo_verified;
    let _ = capability_profile;
    if ctx.shared {
        analysis
            .build_state_reasons
            .push("共享构建目录（被多个项目共用），默认保护".to_string());
    }

    let (profiles, discovery_error) = discover_profile_dirs(source, build_dir, target_dir);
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
        if ctx.cancel.map(|f| f()).unwrap_or(false) {
            break;
        }
        let build_probe = probe_cargo_locks(&p.build_profile);
        let (build_state, build_lock_snapshots) = match &build_probe {
            CargoLockState::Idle(locks) => (
                BuildState::Idle,
                locks
                    .iter()
                    .map(|(path, id)| LockSnapshot {
                        path: display_path(path),
                        identity: id.clone(),
                    })
                    .collect::<Vec<_>>(),
            ),
            CargoLockState::Building => (BuildState::Building, Vec::new()),
            CargoLockState::Unknown(_) => (BuildState::Unknown, Vec::new()),
        };
        let build_identity = build_lock_snapshots.first().map(|l| l.identity.clone());
        let (target_state, target_lock_snapshots) = if same_dir {
            (build_state, Vec::new())
        } else {
            match probe_cargo_locks(&p.target_profile) {
                CargoLockState::Idle(locks) => (
                    BuildState::Idle,
                    locks
                        .iter()
                        .map(|(path, id)| LockSnapshot {
                            path: display_path(path),
                            identity: id.clone(),
                        })
                        .collect::<Vec<_>>(),
                ),
                CargoLockState::Building => (BuildState::Building, Vec::new()),
                CargoLockState::Unknown(_) => (BuildState::Unknown, Vec::new()),
            }
        };
        let target_identity = target_lock_snapshots.first().map(|l| l.identity.clone());
        let all_lock_snapshots: Vec<LockSnapshot> = build_lock_snapshots
            .iter()
            .chain(target_lock_snapshots.iter())
            .cloned()
            .collect();
        let profile_state =
            if build_state == BuildState::Building || target_state == BuildState::Building {
                BuildState::Building
            } else if build_state == BuildState::Unknown || target_state == BuildState::Unknown {
                BuildState::Unknown
            } else {
                BuildState::Idle
            };
        let mut profile_reasons = Vec::new();
        let profile_general_safe;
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
            lock_path: display_path(&lock_path_for(&p.build_profile)),
            target_lock_path: if same_dir {
                None
            } else {
                Some(display_path(&lock_path_for(&p.target_profile)))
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
        // Inodes of every verified session file; used by the profile bundle
        // validator to prove that deps/*.rcgu.o objects are Cargo hardlinks.
        let mut inc_inodes: HashSet<(u64, u64)> = HashSet::new();
        let mut incremental_all_cleanable = true;
        let incremental = p.build_profile.join("incremental");
        let inc_facts = source.summary(&incremental);
        if inc_facts.kind == "dir" {
            {
                let mut cleanable_rows = Vec::new();
                let mut unknown_rows = Vec::new();
                let mut lock_bytes = 0u64;
                match source.list_dir(&incremental) {
                    Err(e) => {
                        incremental_all_cleanable = false;
                        let (a, l, f, newest, _) = dir_stats(source, &incremental);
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
                        for entry in entries {
                            if ctx.cancel.map(|f| f()).unwrap_or(false) {
                                incremental_all_cleanable = false;
                                break;
                            }
                            let crate_path = entry.path.clone();
                            let crate_name = entry.name.clone();
                            if !entry.is_dir() {
                                let (a, l, f, newest) =
                                    file_stats(source, &crate_path).unwrap_or((0, 0, 0, None));
                                if entry.is_file() && crate_name == "CACHEDIR.TAG" {
                                    lock_bytes = lock_bytes.saturating_add(a);
                                    continue;
                                }
                                incremental_all_cleanable = false;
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
                                incremental_all_cleanable = false;
                                let (a, l, f, newest, _) = dir_stats(source, &crate_path);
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
                            let Ok(children) = source.list_dir(&crate_path) else {
                                incremental_all_cleanable = false;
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
                            for child in children {
                                let unit_path = child.path.clone();
                                let unit_name = child.name.clone();
                                if child.is_file()
                                    && unit_name.ends_with(".lock")
                                    && is_valid_session_name(unit_name.trim_end_matches(".lock"))
                                {
                                    if let Some((a, _, _, _)) = file_stats(source, &unit_path) {
                                        lock_bytes = lock_bytes.saturating_add(a);
                                    }
                                    continue;
                                }
                                let full_name = format!("{crate_name}/{unit_name}");
                                if !child.is_dir() || !is_valid_session_name(&unit_name) {
                                    incremental_all_cleanable = false;
                                    let (a, l, f, newest, _) = if child.is_dir() {
                                        dir_stats(source, &unit_path)
                                    } else {
                                        let (a, l, f, newest) =
                                            file_stats(source, &unit_path).unwrap_or((0, 0, 0, None));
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
                                        incremental_all_cleanable = false;
                                        let (a, l, f, newest, _) = dir_stats(source, &unit_path);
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
                                        for f in &snapshot.files {
                                            inc_inodes.insert((f.dev, f.ino));
                                        }
                                        let mut blockers: Vec<String> = Vec::new();
                                        let mut status = RowStatus::Cleanable;
                                        if ctx.shared {
                                            status = RowStatus::Protected;
                                            blockers.push("共享构建目录，默认保护".to_string());
                                        }
                                        if let Some(reason) =
                                            ctx.policy.candidate_block_reason_lexical(
                                                &p.build_profile,
                                                &unit_path,
                                            )
                                        {
                                            status = RowStatus::Protected;
                                            blockers.push(reason);
                                        }
                                        if status == RowStatus::Cleanable {
                                            if let Some(reason) =
                                                ctx.policy.is_protected_lexical(&base.project_dir)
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
                                        if status != RowStatus::Cleanable {
                                            incremental_all_cleanable = false;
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
                                                            path: display_path(&lock_path_for(
                                                                &p.target_profile,
                                                            )),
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
                                                    incremental_all_cleanable = false;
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
                                                    incremental_all_cleanable = false;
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
                                                            &lock_path_for(&p.build_profile),
                                                        ),
                                                        identity: build_id.clone(),
                                                    },
                                                    target_lock: target_lock_snapshot,
                                                    locks: all_lock_snapshots.clone(),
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
                                                    cargo_version: effective_version.clone(),
                                                    toolchain_pin: pin_key.clone(),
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
                prof.rows.extend(cleanable_rows);
                prof.rows.extend(unknown_rows);
            }
        } else if !inc_facts.kind.is_empty() {
            incremental_all_cleanable = false;
            let (a, l, f, newest, _) = dir_stats(source, &incremental);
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

        // ---- profile-level generated artifact bundle (single snapshot pass) ----
        // deps/.fingerprint/build are snapshotted exactly once; the same
        // snapshot serves display statistics, structural validation and the
        // deletion evidence (no second traversal).
        let mut root_unknown_count = 0u64;
        let mut bundle_has_valid = false;
        let mut bundle_blockers: Vec<String> = Vec::new();
        let mut bundle_alloc = 0u64;
        let mut bundle_reclaim = 0u64;
        let mut bundle_shared = 0u64;
        let mut bundle_files = 0u64;
        let mut bundle_newest: Option<i64> = None;
        let mut bundle_snapshots: Vec<(String, PathBuf, TreeSnapshot)> = Vec::new();
        // 1) fingerprint first (provides the authoritative hash set), then deps
        //    and build; each directory is traversed once.
        let mut stat_dir_rows: Vec<RustRow> = Vec::new();
        for (dir_name, kind, label) in [
            ("deps", RowKind::Deps, "deps"),
            (".fingerprint", RowKind::Fingerprint, "fingerprint"),
            ("build", RowKind::Build, "build"),
        ] {
            let dir = p.build_profile.join(dir_name);
            let dir_facts = source.summary(&dir);
            if dir_facts.kind.is_empty() {
                continue;
            }
            if dir_facts.kind != "dir" || dir_facts.error.as_deref() == Some("symlink") {
                bundle_blockers.push(format!("{dir_name} 不是普通目录，保留"));
                if let Some(r) = stat_row_for_dir(source, &dir, kind, label, &p.relative, &p.triple) {
                    match kind {
                        RowKind::Fingerprint => prof.fingerprint_bytes = r.allocated_bytes,
                        RowKind::Deps => prof.deps_bytes = r.allocated_bytes,
                        RowKind::Build => prof.build_bytes = r.allocated_bytes,
                        _ => {}
                    }
                    stat_dir_rows.push(r);
                }
                continue;
            }
            let is_empty = source
                .list_dir(&dir)
                .map(|entries| entries.is_empty())
                .unwrap_or(false);
            if let Some(reason) = ctx.policy.is_protected(&dir) {
                bundle_blockers.push(format!("{dir_name} 命中保护规则：{reason}"));
            } else if ctx.policy.is_excluded(&dir) {
                bundle_blockers.push(format!("{dir_name} 已被排除"));
            }
            if is_empty {
                // Cargo creates empty build/ examples/ dirs for packages without
                // build scripts. An empty directory has nothing to delete and
                // must not block the rest of the profile bundle.
                if let Some(r) = stat_row_for_dir(source, &dir, kind, label, &p.relative, &p.triple) {
                    match kind {
                        RowKind::Fingerprint => prof.fingerprint_bytes = r.allocated_bytes,
                        RowKind::Deps => prof.deps_bytes = r.allocated_bytes,
                        RowKind::Build => prof.build_bytes = r.allocated_bytes,
                        _ => {}
                    }
                    stat_dir_rows.push(r);
                }
                continue;
            }
            match source.asset_tree(&dir, ctx.cancel).map_err(|msg| crate::fs_safety::FsError::new("tree_snapshot", msg)) {
                Ok(snap) => {
                    let r = row(
                        kind,
                        label,
                        &dir,
                        &p.relative,
                        &p.triple,
                        RowStatus::Stat,
                        snap.allocated_bytes,
                        snap.logical_bytes,
                        snap.files + snap.symlinks,
                        (snap.newest_mtime_ms > 0).then_some(snap.newest_mtime_ms),
                        vec!["仅统计，当前版本不清理".to_string()],
                    );
                    match kind {
                        RowKind::Fingerprint => prof.fingerprint_bytes = snap.allocated_bytes,
                        RowKind::Deps => prof.deps_bytes = snap.allocated_bytes,
                        RowKind::Build => prof.build_bytes = snap.allocated_bytes,
                        _ => {}
                    }
                    stat_dir_rows.push(r);
                    bundle_snapshots.push((kind_profile_name(kind).to_string(), dir.clone(), snap));
                }
                Err(e) => {
                    bundle_blockers.push(format!("{dir_name} 无法验证：{}", e.message));
                    if let Some(r) = stat_row_for_dir(source, &dir, kind, label, &p.relative, &p.triple) {
                        match kind {
                            RowKind::Fingerprint => prof.fingerprint_bytes = r.allocated_bytes,
                            RowKind::Deps => prof.deps_bytes = r.allocated_bytes,
                            RowKind::Build => prof.build_bytes = r.allocated_bytes,
                            _ => {}
                        }
                        stat_dir_rows.push(r);
                    }
                }
            }
        }
        // Authoritative fingerprint hash set for this profile.
        let fp_hashes: HashSet<String> = bundle_snapshots
            .iter()
            .filter(|(kind, _, _)| kind == "fingerprint")
            .flat_map(|(_, _, snap)| {
                snap.entries.iter().filter_map(|e| {
                    if e.rel_path.contains('/') {
                        None
                    } else {
                        let stem = e.rel_path.split('.').next().unwrap_or(&e.rel_path);
                        stem.rsplit_once('-')
                            .filter(|(name, hash)| {
                                !name.is_empty()
                                    && hash.len() == 16
                                    && hash
                                        .bytes()
                                        .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
                            })
                            .map(|(_, h)| h.to_string())
                    }
                })
            })
            .collect();
        for (kind, dir, snap) in &bundle_snapshots {
            if let Err(reason) =
                validate_profile_artifact_snapshot(kind, dir, snap, &fp_hashes, &inc_inodes)
            {
                bundle_blockers.push(format!("{} 结构无法确认：{}", dir_name_of(dir), reason));
                continue;
            }
            if let Some(hit) = protected_tree_entry(dir, snap, ctx.policy) {
                bundle_blockers.push(format!("{} 包含受保护内容：{}", dir_name_of(dir), hit));
                continue;
            }
            bundle_has_valid = true;
            bundle_alloc = bundle_alloc.saturating_add(snap.allocated_bytes);
            bundle_reclaim = bundle_reclaim.saturating_add(snap.reclaimable_bytes);
            bundle_shared = bundle_shared.saturating_add(snap.shared_hardlink_bytes);
            bundle_files = bundle_files
                .saturating_add(snap.files)
                .saturating_add(snap.symlinks);
            if snap.newest_mtime_ms > 0 {
                bundle_newest = Some(
                    bundle_newest.map_or(snap.newest_mtime_ms, |n| n.max(snap.newest_mtime_ms)),
                );
            }
        }
        for r in stat_dir_rows {
            prof.rows.push(r);
        }
        // doc / examples remain stat-only (not part of the verified bundle).
        for (dir_name, kind, label) in [
            ("doc", RowKind::Doc, "doc"),
            ("examples", RowKind::Examples, "examples"),
        ] {
            let dir = p.build_profile.join(dir_name);
            if let Some(r) = stat_row_for_dir(source, &dir, kind, label, &p.relative, &p.triple) {
                match kind {
                    RowKind::Doc => prof.doc_bytes = r.allocated_bytes,
                    RowKind::Examples => prof.examples_bytes = r.allocated_bytes,
                    _ => {}
                }
                prof.rows.push(r);
            }
        }
        {
            let profile_has_blocks = !bundle_blockers.is_empty();
            let mut raw_bundle_blockers = bundle_blockers;
            let mut blockers: Vec<String> = raw_bundle_blockers.clone();
            let mut general_blockers: Vec<String> = Vec::new();
            if ctx.shared {
                let s = "共享构建目录，默认保护".to_string();
                general_blockers.push(s.clone());
                blockers.push(s);
            }
            if let Some(reason) = ctx.policy.is_protected_lexical(&p.build_profile) {
                let s = format!("Profile 目录命中保护规则：{reason}");
                general_blockers.push(s.clone());
                blockers.push(s);
            }
            if !cleanup_cargo_verified {
                let s = "未验证的 Cargo 版本或项目工具链配置，暂不开放 Profile 构建产物清理"
                    .to_string();
                general_blockers.push(s.clone());
                blockers.push(s);
            }
            match profile_state {
                BuildState::Idle => {}
                BuildState::Building => {
                    general_blockers.extend(profile_reasons.clone());
                    blockers.extend(profile_reasons.clone());
                }
                BuildState::Unknown => {
                    general_blockers.extend(profile_reasons.clone());
                    blockers.extend(profile_reasons.clone());
                }
                BuildState::NotApplicable => {}
            }
            if let Some(reason) = ctx.policy.is_protected_lexical(&base.project_dir) {
                let s = format!("项目命中保护规则：{reason}");
                general_blockers.push(s.clone());
                blockers.push(s);
            }
            profile_general_safe = general_blockers.is_empty();
            if bundle_has_valid {
                let newest_ms = bundle_newest.unwrap_or(0);
                let keep_cutoff = ctx.now_ms - i64::from(ctx.keep_days) * 86_400_000;
                let stale = ctx.keep_days > 0 && newest_ms > 0 && newest_ms <= keep_cutoff;
                let mut cleanable = blockers.is_empty() && !profile_has_blocks;
                let mut ub_opt: Option<crate::rustunits::ProfileUnitBuild> = None;
                let mut full_covered_targets: Option<Vec<TreeTarget>> = None;

                // Build-unit evidence is computed once per profile whenever no
                // general blocker applies. A whole-profile bundle is only
                // reported cleanable when EVERY entry in deps/.fingerprint/
                // build is owned by a verified unit (zero residual entries,
                // files or protected content); otherwise only the verified
                // units are offered and every unattributed entry is preserved.
                if general_blockers.is_empty()
                    && (same_dir || target_identity.is_some())
                    && !ctx.cancel.map(|f| f()).unwrap_or(false)
                {
                    // Consume the snapshot values directly: the verified unit
                    // evidence owns them (no deep clone of every TreeEntry).
                    let roots: Vec<(String, PathBuf, TreeSnapshot)> =
                        std::mem::take(&mut bundle_snapshots)
                            .into_iter()
                            .filter_map(|(kind, dir, snap)| match kind.as_str() {
                                "deps" => Some(("deps".to_string(), dir, snap)),
                                "fingerprint" => Some((".fingerprint".to_string(), dir, snap)),
                                "build" => Some(("build".to_string(), dir, snap)),
                                _ => None,
                            })
                            .collect();
                    let ub = crate::rustunits::build_profile_units(
                        &p.build_profile,
                        roots,
                        &base.workspace_root,
                        ctx.policy,
                        ctx.cancel,
                        Some(&inc_inodes),
                    );
                    if cleanable {
                        let fully_covered = !ub.units.is_empty()
                            && ub.residual_unknown_files == 0
                            && ub.residual_protected_files == 0
                            && ub.residual_entries == 0;
                        if fully_covered {
                            full_covered_targets = Some(ub.roots);
                        } else {
                            let msg =
                                "存在未归属内容或无法完整验证的条目，无法整组清理".to_string();
                            raw_bundle_blockers.push(msg.clone());
                            blockers.push(msg);
                            cleanable = false;
                            ub_opt = Some(ub);
                        }
                    } else {
                        ub_opt = Some(ub);
                    }
                }
                let mut unit_outcome: Option<(RustRow, AssetCandidate)> = None;
                if !cleanable
                    && general_blockers.is_empty()
                    && (same_dir || target_identity.is_some())
                    && !ctx.cancel.map(|f| f()).unwrap_or(false)
                {
                    if let Some(ub) = ub_opt.take() {
                        if !ub.units.is_empty() {
                            let unit_alloc: u64 = ub
                                .units
                                .iter()
                                .map(|u| u.allocated_bytes)
                                .fold(0u64, |a, b| a.saturating_add(b));
                            let unit_reclaim: u64 = ub
                                .units
                                .iter()
                                .map(|u| u.reclaimable_bytes)
                                .fold(0u64, |a, b| a.saturating_add(b));
                            let unit_shared: u64 = ub
                                .units
                                .iter()
                                .map(|u| u.shared_hardlink_bytes)
                                .fold(0u64, |a, b| a.saturating_add(b));
                            let unit_files: u64 = ub
                                .units
                                .iter()
                                .map(|u| u.files)
                                .fold(0u64, |a, b| a.saturating_add(b));
                            let unit_newest: Option<i64> =
                                ub.units.iter().filter_map(|u| u.newest_mtime_ms).max();
                            let unit_newest_ms = unit_newest.unwrap_or(0);
                            let unit_stale = ctx.keep_days > 0
                                && unit_newest_ms > 0
                                && unit_newest_ms <= keep_cutoff;
                            let id = asset_stable_id(
                                crate::rustunits::KIND_RUST_BUILD_ARTIFACTS,
                                &display_path(&p.build_profile),
                            );
                            let mut unit_reasons = ub.reasons.clone();
                            for b in &raw_bundle_blockers {
                                unit_reasons.push(format!("无法整体清理：{b}"));
                            }
                            let mut r = row(
                                RowKind::UnitArtifacts,
                                "verified build artifacts",
                                &p.build_profile,
                                &p.relative,
                                &p.triple,
                                RowStatus::Cleanable,
                                unit_alloc,
                                unit_alloc,
                                unit_files,
                                unit_newest,
                                unit_reasons.clone(),
                            );
                            r.candidate_id = Some(id.clone());
                            r.reclaimable_bytes = unit_reclaim;
                            r.shared_hardlink_bytes = unit_shared;
                            r.cleanup_mode = "full".to_string();
                            r.requires_rebuild = true;
                            r.default_selected = unit_stale;
                            r.unit_count = ub.units.len();
                            let mut evidence = vec![
                            "Cargo .fingerprint 构建单元：哈希与目标名和 deps 产物交叉校验"
                                .to_string(),
                            "deps 产物按指纹哈希与目标名校验；.rcgu.o 校验目标文件头，dSYM 校验目录结构；未归属文件逐个保留"
                                .to_string(),
                            "cdylib/staticlib 增量对象须为有效目标文件且包含与文件名一致的内置 CGU 路径标识及项目工作区路径"
                                .to_string(),
                        ];
                            evidence.extend(unit_reasons.clone());
                            let asset = AssetCandidate {
                            id: id.clone(),
                            project_id: Some(ctx.project_id.to_string()),
                            project_name: ctx.project_name.to_string(),
                            root: display_path(ctx.root),
                            ecosystem: "rust".to_string(),
                            kind: crate::rustunits::KIND_RUST_BUILD_ARTIFACTS.to_string(),
                            scope: "project".to_string(),
                            display_name: format!("Rust {} verified build units", p.relative),
                            path: display_path(&p.build_profile),
                            targets: Vec::new(),
                            allocated_bytes: unit_alloc,
                            reclaimable_bytes: unit_reclaim,
                            shared_hardlink_bytes: unit_shared,
                            logical_bytes: bundle_alloc.max(unit_alloc),
                            files: unit_files,
                            newest_mtime_ms: unit_newest,
                            cleanable: true,
                            reasons: unit_reasons.clone(),
                            default_selected: unit_stale,
                            requires_rebuild: true,
                            requires_reinstall: false,
                            requires_network: false,
                            risk: "medium".to_string(),
                            recovery: "下一次 Cargo 构建将重新编译已验证构建单元；未归属文件与受保护内容保持不动"
                                .to_string(),
                            evidence,
                            lock: build_identity.clone().map(|id| LockSnapshot {
                                path: display_path(&lock_path_for(&p.build_profile)),
                                identity: id,
                            }),
                            target_lock: if same_dir {
                                None
                            } else {
                                target_identity.clone().map(|id| LockSnapshot {
                                    path: display_path(&lock_path_for(&p.target_profile)),
                                    identity: id,
                                })
                            },
                            locks: all_lock_snapshots.clone(),
                            cargo_version: Some(effective_version.clone()),
                            manifest_path: Some(display_path(&base.manifest_path)),
                            workspace_root: Some(display_path(&base.workspace_root)),
                            target_dir: Some(display_path(target_dir)),
                            build_dir: Some(display_path(build_dir)),
                            command_action: None,
                            command_cache_path: None,
                            toolchain_pin: pin_key.clone(),
                            unit_roots: ub.roots,
                            units: ub.units,
                            residual_unknown_bytes: ub.residual_unknown_bytes,
                            residual_unknown_files: ub.residual_unknown_files,
                            residual_protected_bytes: ub.residual_protected_bytes,
                            residual_protected_files: ub.residual_protected_files,
                        };
                            unit_outcome = Some((r, asset));
                        }
                    }
                }
                if let Some((r, asset)) = unit_outcome {
                    profile_assets.push(asset);
                    prof.rows.push(r);
                } else {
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
                        let id = asset_stable_id(
                            "rust_profile_artifacts",
                            &display_path(&p.build_profile),
                        );
                        let mut evidence = vec![
                            "Cargo Profile 生成的 deps/.fingerprint/build 目录".to_string(),
                            "全部顶层与嵌套条目均经指纹 JSON、哈希/目标名、产物内容格式与构建单元交叉校验，无未归属内容".to_string(),
                            format!("构建目录：{}", display_path(&p.build_profile)),
                        ];
                        if ctx.keep_days > 0 {
                            evidence.push(format!(
                                "最近写入时间{}超过保留天数 {}",
                                if stale { "已" } else { "未" },
                                ctx.keep_days
                            ));
                        }
                        let bundle_targets: Vec<TreeTarget> =
                            full_covered_targets.take().unwrap_or_default();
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
                            recovery:
                                "下一次 Cargo 构建将重新编译依赖与构建脚本（耗时取决于依赖规模）"
                                    .to_string(),
                            evidence,
                            lock: build_identity.clone().map(|id| LockSnapshot {
                                path: display_path(&lock_path_for(&p.build_profile)),
                                identity: id,
                            }),
                            target_lock: if same_dir {
                                None
                            } else {
                                target_identity.clone().map(|id| LockSnapshot {
                                    path: display_path(&lock_path_for(&p.target_profile)),
                                    identity: id,
                                })
                            },
                            locks: all_lock_snapshots.clone(),
                            cargo_version: Some(effective_version.clone()),
                            manifest_path: Some(display_path(&base.manifest_path)),
                            workspace_root: Some(display_path(&base.workspace_root)),
                            target_dir: Some(display_path(target_dir)),
                            build_dir: Some(display_path(build_dir)),
                            command_action: None,
                            command_cache_path: None,
                            toolchain_pin: pin_key.clone(),
                            unit_roots: Vec::new(),
                            units: Vec::new(),
                            residual_unknown_bytes: 0,
                            residual_unknown_files: 0,
                            residual_protected_bytes: 0,
                            residual_protected_files: 0,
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
                }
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
        let add_root_files = |dir: &Path,
                              prof: &mut RustProfile,
                              is_target_root: bool,
                              root_unknown_count: &mut u64| {
            let Ok(entries) = source.list_dir(dir) else {
                *root_unknown_count += 1;
                return;
            };
            let mut file_rows = Vec::new();
            let mut dir_rows = Vec::new();
            for entry in entries {
                let path = entry.path.clone();
                let name = entry.name.clone();
                if matches!(
                    name.as_str(),
                    ".cargo-lock" | ".cargo-artifact-lock" | ".cargo-build-lock" | "CACHEDIR.TAG"
                ) {
                    continue;
                }
                let protected_reason = ctx.policy.is_protected_lexical(&path);
                if entry.is_file() {
                    if let Some(reason) = protected_reason {
                        let (a, l, f, newest) = file_stats(source, &path).unwrap_or((0, 0, 0, None));
                        *root_unknown_count += 1;
                        prof.unknown_bytes = prof.unknown_bytes.saturating_add(a);
                        file_rows.push(row(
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
                            vec![format!("命中保护规则：{reason}")],
                        ));
                    } else if !is_target_root && base.bin_names.contains(&name) {
                        let (a, l, f, newest) = file_stats(source, &path).unwrap_or((0, 0, 0, None));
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
                    } else if is_cargo_root_output(&name) {
                        let (a, l, f, newest) = file_stats(source, &path).unwrap_or((0, 0, 0, None));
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
                            vec!["Cargo 根输出（库/依赖信息），保留、可由源码重新构建".to_string()],
                        );
                        prof.binary_bytes = prof.binary_bytes.saturating_add(a);
                        file_rows.push(r);
                    } else {
                        let (a, l, f, newest) = file_stats(source, &path).unwrap_or((0, 0, 0, None));
                        *root_unknown_count += 1;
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
                } else if entry.is_dir() {
                    if matches!(
                        name.as_str(),
                        "incremental" | ".fingerprint" | "deps" | "build" | "doc" | "examples"
                    ) {
                        continue;
                    }
                    let (a, l, f, newest, _) = dir_stats(source, &path);
                    *root_unknown_count += 1;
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
                    *root_unknown_count += 1;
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
        add_root_files(&p.build_profile, &mut prof, false, &mut root_unknown_count);
        if !same_dir {
            add_root_files(&p.target_profile, &mut prof, true, &mut root_unknown_count);
        }

        // ---- full-regenerability verdict for ignored worktree classification ----
        {
            let bundle_cleanable = prof
                .rows
                .iter()
                .any(|r| r.kind == RowKind::ProfileArtifacts && r.status == RowStatus::Cleanable);
            let incremental_cleanable = incremental_all_cleanable
                && prof.rows.iter().all(|r| {
                    r.kind != RowKind::IncrementalUnit || r.status == RowStatus::Cleanable
                });
            let doc_examples_empty = prof.doc_bytes == 0 && prof.examples_bytes == 0;
            // After a pre-clean the bundle dirs are gone; only recognized Cargo
            // root outputs (final binary, dep-info / metadata) may remain. They
            // are verified generated outputs, never unknown user files.
            // Only verified Cargo root binaries/dep-infos may remain after a
            // successful pre-clean. Non-empty doc/examples directories are
            // NOT provably regenerable (they are stat-only) and block the
            // worktree regenerable verdict until emptied by the user.
            let empty_doc_examples_row = |r: &RustRow| {
                matches!(r.kind, RowKind::Doc | RowKind::Examples | RowKind::Build)
                    && r.status == RowStatus::Stat
                    && r.files == 0
                    && r.allocated_bytes == 0
                    && r.logical_bytes == 0
            };
            let known_root_output = |r: &RustRow| {
                (r.kind == RowKind::Binary && r.status == RowStatus::Protected)
                    || empty_doc_examples_row(r)
            };
            let only_known_root_outputs = !prof.rows.is_empty()
                && !prof
                    .rows
                    .iter()
                    .any(|r| r.kind == RowKind::Unknown || r.status == RowStatus::Unknown)
                && prof.rows.iter().all(known_root_output);
            let general_safe = profile_general_safe
                && profile_state == BuildState::Idle
                && cleanup_cargo_verified
                && !ctx.shared
                && !ctx.cancel.map(|f| f()).unwrap_or(false);
            let fully_cleanable_now = general_safe
                && bundle_cleanable
                && incremental_cleanable
                && doc_examples_empty
                && root_unknown_count == 0;
            if fully_cleanable_now
                || (general_safe
                    && only_known_root_outputs
                    && doc_examples_empty
                    && root_unknown_count == 0)
            {
                analysis
                    .fully_regenerable_dirs
                    .push(display_path(&p.build_profile));
            }
        }

        analysis.cleanable_bytes = analysis
            .cleanable_bytes
            .saturating_add(prof.cleanable_bytes);
        analysis.cleanable_count += prof.cleanable_count;
        analysis.profiles.push(prof);
    }

    // Whole target dir is fully regenerable when every top-level entry is a
    // verified profile dir (or CACHEDIR.TAG) and the build dir is the target dir.
    if same_dir && !analysis.fully_regenerable_dirs.is_empty() {
        let regen_set: HashSet<&str> = analysis
            .fully_regenerable_dirs
            .iter()
            .map(|s| s.as_str())
            .collect();
        let all_ok = match source.list_dir(build_dir) {
            Ok(entries) => {
                let mut any = false;
                let mut ok = true;
                for entry in entries {
                    any = true;
                    if entry.is_file() {
                        let name = entry.name.as_str();
                        let meta_ok = entry.facts.logical_bytes <= 65_536;
                        // Cargo writes CACHEDIR.TAG and .rustc_info.json at the
                        // target root; both are regenerable metadata.
                        if (name == "CACHEDIR.TAG" || name == ".rustc_info.json") && meta_ok {
                            continue;
                        }
                    }
                    if entry.is_dir() {
                        let path = display_path(&entry.path);
                        if regen_set.contains(path.as_str()) {
                            continue;
                        }
                    }
                    ok = false;
                    break;
                }
                any && ok
            }
            Err(_) => false,
        };
        if all_ok {
            analysis
                .fully_regenerable_dirs
                .push(display_path(build_dir));
        }
    }

    // Sum profile-level bundle candidates and stale (standard-mode) subset.
    {
        let keep_cutoff = ctx.now_ms - i64::from(ctx.keep_days) * 86_400_000;
        for prof in &analysis.profiles {
            for r in &prof.rows {
                if matches!(r.kind, RowKind::ProfileArtifacts | RowKind::UnitArtifacts)
                    && r.status == RowStatus::Cleanable
                {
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
    (analysis, candidates, profile_assets)
}

fn kind_profile_name(kind: RowKind) -> &'static str {
    match kind {
        RowKind::Deps => "deps",
        RowKind::Fingerprint => "fingerprint",
        RowKind::Build => "build",
        _ => "unknown",
    }
}

fn dir_name_of(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| display_path(path))
}

/// `<name>-<16 lower hex>` prefix used by Cargo for deps/fingerprint/build
/// artifact directories and files.
fn artifact_hash(name: &str) -> Option<&str> {
    let stem = name.split('.').next().unwrap_or(name);
    let (front, hash) = stem.rsplit_once('-')?;
    if front.is_empty()
        || !front
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        || hash.len() != 16
        || !hash
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return None;
    }
    Some(hash)
}

fn is_cargo_artifact_suffix(name: &str) -> bool {
    artifact_hash(name).is_some()
}

/// Cargo 1.90 / 1.94 / 1.95 / 1.98 incremental CGU objects hardlinked into
/// deps/ are named `<crate>-<16hex>.<opaque-hash>.<cgu>.rcgu.o`.
fn dot_rcgu_hash(name: &str) -> Option<(String, String)> {
    let rest = name.strip_suffix(".rcgu.o")?;
    let parts: Vec<&str> = rest.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let (crate_name, hash16) = parts[0].rsplit_once('-')?;
    if crate_name.is_empty()
        || !crate_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    let hex_ok = hash16.len() == 16
        && hash16
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase());
    let valid = |s: &str, min: usize, max: usize| {
        (min..=max).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    };
    if !hex_ok || !valid(parts[1], 8, 64) || !valid(parts[2], 4, 16) {
        return None;
    }
    Some((crate_name.to_string(), hash16.to_string()))
}

/// Current Cargo incremental CGU objects emitted into `deps`:
/// `<crate>.<cgu-hash>.<tag>.rcgu.o` (no hyphen/SVH). These are only owned
/// when the file is hardlinked to a verified incremental session object.
fn active_rcgu_hash(name: &str) -> Option<(String, String)> {
    let rest = name.strip_suffix(".rcgu.o")?;
    let parts: Vec<&str> = rest.split('.').collect();
    if parts.len() != 3 {
        return None;
    }
    let valid = |s: &str, min: usize, max: usize| {
        (min..=max).contains(&s.len())
            && s.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
    };
    if !valid(parts[0], 1, 128) || !valid(parts[1], 8, 64) || !valid(parts[2], 4, 16) {
        return None;
    }
    Some((parts[0].to_string(), parts[1].to_string()))
}

/// Legacy Cargo incremental CGU objects found in real build trees:
/// `<crate>-<16hex>.<crate>.<opaque>-cgu.<n>.rcgu.o`. Ownership requires the
/// 16-hex hash to match a `.fingerprint` unit and the internal crate name to
/// match the artifact name (normalized for `-`/`_`).
fn legacy_rcgu_hash(name: &str) -> Option<String> {
    let rest = name.strip_suffix(".rcgu.o")?;
    let parts: Vec<&str> = rest.split('.').collect();
    if parts.len() != 4 {
        return None;
    }
    let (crate_name, hash16) = parts[0].rsplit_once('-')?;
    if crate_name.is_empty()
        || !crate_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        || hash16.len() != 16
        || !hash16
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    {
        return None;
    }
    let inner_crate = parts[1];
    if inner_crate.is_empty()
        || !inner_crate
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        return None;
    }
    if crate_name.replace('-', "_") != inner_crate.replace('-', "_") {
        return None;
    }
    let cgu_hash = parts[2].strip_suffix("-cgu")?;
    if !(8..=64).contains(&cgu_hash.len())
        || !cgu_hash
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
    {
        return None;
    }
    if parts[3].is_empty() || !parts[3].bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    Some(hash16.to_string())
}

fn is_cargo_dsym_dir(name: &str) -> bool {
    name.strip_suffix(".dSYM")
        .map(is_cargo_artifact_suffix)
        .unwrap_or(false)
}

/// Root-level Cargo outputs that are recognized and protected (never deleted),
/// but do not make a target directory unrecognizable for worktree analysis:
/// `.d` dep-info sidecars and root library outputs (`lib<name>.<ext>`).
fn is_cargo_root_output(name: &str) -> bool {
    if let Some(stem) = name.strip_suffix(".d") {
        return !stem.is_empty()
            && stem.len() <= 200
            && stem
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    }
    if let Some(rest) = name.strip_prefix("lib") {
        if let Some((stem, ext)) = rest.rsplit_once('.') {
            return !stem.is_empty()
                && stem.len() <= 200
                && stem.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
                && matches!(ext, "rlib" | "rmeta" | "dylib" | "so" | "a");
        }
    }
    false
}

/// Read-only object file header check used as ownership evidence for stale
/// Cargo CGU objects that are no longer hardlinked into an incremental
/// session. Requires file identity to still match the snapshot entry and a
/// recognized Mach-O / ELF / COFF / wasm object header.
fn is_valid_object_file(path: &Path, entry: &TreeEntry) -> bool {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return false;
    };
    if !meta.file_type().is_file()
        || meta_dev(&meta) != entry.dev
        || meta_ino(&meta) != entry.ino
        || meta.len() != entry.size
    {
        return false;
    }
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut head = [0u8; 8];
    use std::io::Read;
    let mut read = 0usize;
    while read < head.len() {
        match file.read(&mut head[read..]) {
            Ok(0) => break,
            Ok(n) => read += n,
            Err(_) => return false,
        }
    }
    let h = &head[..read];
    if h.len() >= 4 {
        let magic = [h[0], h[1], h[2], h[3]];
        // Mach-O 64/32 little/big, fat universal, ELF, wasm.
        if matches!(
            magic,
            [0xcf, 0xfa, 0xed, 0xfe]
                | [0xce, 0xfa, 0xed, 0xfe]
                | [0xfe, 0xed, 0xfa, 0xcf]
                | [0xfe, 0xed, 0xfa, 0xce]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0x7f, 0x45, 0x4c, 0x46]
                | [0x00, 0x61, 0x73, 0x6d]
        ) {
            return true;
        }
    }
    if h.len() >= 2 {
        // COFF object machine types (x86_64 / arm64 / i386).
        let machine = [h[0], h[1]];
        if matches!(machine, [0x64, 0x86] | [0x64, 0xaa] | [0x4c, 0x01]) {
            return true;
        }
    }
    false
}

/// Validate a profile artifact directory from its exact snapshot.
///
/// `deps` artifacts must carry a 16-hex hash that exists in the profile's
/// `.fingerprint` directory set; dot rcgu objects must in addition share an
/// inode with a verified incremental session file in the same profile. This
/// replaces the R2 name-only whitelist with cross-unit ownership evidence.
fn validate_profile_artifact_snapshot(
    kind: &str,
    dir: &Path,
    snap: &TreeSnapshot,
    fp_hashes: &HashSet<String>,
    inc_inodes: &HashSet<(u64, u64)>,
) -> Result<(), String> {
    if snap.entries.is_empty() {
        return Err("目录为空，无法确认构建产物归属".to_string());
    }
    for e in &snap.entries {
        if e.kind == "symlink" {
            return Err(format!("包含符号链接 {}", e.rel_path));
        }
        if e.kind != "file" && e.kind != "dir" {
            return Err(format!("包含特殊文件 {}", e.rel_path));
        }
    }
    match kind {
        "deps" => {
            let mut saw_owned = false;
            for e in &snap.entries {
                if let Some((top, _rest)) = e.rel_path.split_once('/') {
                    if !is_cargo_dsym_dir(top) {
                        return Err(format!("deps 中出现无法归属的目录 {}", top));
                    }
                    continue;
                }
                let name = e.rel_path.as_str();
                if e.kind == "dir" {
                    if !is_cargo_dsym_dir(name) {
                        return Err(format!("deps 中出现无法归属的目录 {}", name));
                    }
                    continue;
                }
                if name == "CACHEDIR.TAG" {
                    continue;
                }
                if name.ends_with(".rcgu.o") {
                    if let Some((_, hash)) = dot_rcgu_hash(name) {
                        if !fp_hashes.contains(&hash) {
                            return Err(format!(
                                "deps 对象 {} 的哈希无法与 .fingerprint 对应",
                                name
                            ));
                        }
                        let linked = inc_inodes.contains(&(e.dev, e.ino));
                        if !linked && !is_valid_object_file(&dir.join(name), e) {
                            return Err(format!(
                                "deps 对象 {} 未与已验证增量会话硬链接且不是有效目标文件，无法确认归属",
                                name
                            ));
                        }
                        saw_owned = true;
                    } else if let Some(hash) = legacy_rcgu_hash(name) {
                        if !fp_hashes.contains(&hash) {
                            return Err(format!(
                                "deps 对象 {} 的哈希无法与 .fingerprint 对应",
                                name
                            ));
                        }
                        if !is_valid_object_file(&dir.join(name), e) {
                            return Err(format!(
                                "deps 对象 {} 不是有效目标文件，无法确认归属",
                                name
                            ));
                        }
                        saw_owned = true;
                    } else if active_rcgu_hash(name).is_some() {
                        if !inc_inodes.contains(&(e.dev, e.ino)) {
                            return Err(format!(
                                "deps 对象 {} 未与已验证增量会话硬链接，无法确认归属",
                                name
                            ));
                        }
                        saw_owned = true;
                    } else {
                        return Err(format!("deps 中出现无法归属的对象 {}", name));
                    }
                } else if let Some(hash) = artifact_hash(name) {
                    if !fp_hashes.contains(hash) {
                        return Err(format!(
                            "deps 条目 {} 的哈希无法与 .fingerprint 构建单元对应",
                            name
                        ));
                    }
                    saw_owned = true;
                } else {
                    return Err(format!("deps 中出现无法归属的文件 {}", name));
                }
            }
            if !saw_owned {
                return Err("deps 中没有可归属的 Cargo 产物".to_string());
            }
        }
        "fingerprint" => {
            for e in &snap.entries {
                if let Some((top, rest)) = e.rel_path.split_once('/') {
                    if !is_cargo_artifact_suffix(top) {
                        return Err(format!("fingerprint 中出现无法归属的目录 {}", top));
                    }
                    if e.kind != "file" || rest.contains('/') {
                        return Err(format!("fingerprint 子条目类型异常 {}", rest));
                    }
                    let allowed = rest == "invoked.timestamp"
                        || rest.ends_with(".json")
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
                        .any(|p| rest.starts_with(p));
                    if !allowed {
                        return Err(format!("fingerprint 中出现未知文件 {}", rest));
                    }
                } else if e.kind != "dir" || !is_cargo_artifact_suffix(&e.rel_path) {
                    return Err(format!("fingerprint 中出现无法归属的条目 {}", e.rel_path));
                }
            }
        }
        "build" => {
            for e in &snap.entries {
                if let Some((top, _rest)) = e.rel_path.split_once('/') {
                    if !is_cargo_artifact_suffix(top) {
                        return Err(format!("build 中出现无法归属的目录 {}", top));
                    }
                } else if e.kind != "dir" || !is_cargo_artifact_suffix(&e.rel_path) {
                    return Err(format!("build 中出现无法归属的条目 {}", e.rel_path));
                }
            }
        }
        _ => return Err("未知构建产物类别".to_string()),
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
        // Snapshot entries were enumerated with O_NOFOLLOW and never traverse a
        // symlink component; lexical matching is equivalent for them.
        let p = root.join(&e.rel_path);
        if let Some(r) = policy.is_protected_lexical(&p) {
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
        // Cargo 1.90 was verified with real isolated builds (legacy target
        // layout, no build_directory metadata) — enabled for default layout.
        let legacy = cargo_capability("1.90.0");
        assert!(legacy.cleanup_enabled);
        assert!(legacy.profile_artifacts_enabled && legacy.incremental_enabled);
        assert_eq!(legacy.profile, CAPABILITY_PROFILE_LEGACY_TARGET);
        for v in [
            "1.91.0",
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
    }

    #[test]
    fn toolchain_file_parser_handles_toml_legacy_and_malformed_inputs() {
        let (ch, path) = parse_toolchain_content(
            "[toolchain]\nchannel = \"1.90.0\"\ncomponents=[\"rustfmt\"]\n",
            true,
        )
        .unwrap();
        assert_eq!(ch.as_deref(), Some("1.90.0"));
        assert!(path.is_none());
        let (ch, path) =
            parse_toolchain_content("[toolchain]\n# comment\npath = \"../custom\"\n", true)
                .unwrap();
        assert!(ch.is_none());
        assert_eq!(path.as_deref(), Some("../custom"));
        let (ch, _) = parse_toolchain_content("1.95.0\n", false).unwrap();
        assert_eq!(ch.as_deref(), Some("1.95.0"));
        let (ch, _) = parse_toolchain_content("stable\n", false).unwrap();
        assert_eq!(ch.as_deref(), Some("stable"));
        assert!(parse_toolchain_content("", true).is_err());
        assert!(
            parse_toolchain_content("[toolchain]\nchannel = \"bad channel!\"\n", true).is_err()
        );
        assert!(parse_toolchain_content("[toolchain]\nprofile = \"minimal\"\n", true).is_err());
        assert!(parse_toolchain_content("1.95.0\nnightly\n", false).is_err());
    }

    #[test]
    fn pinned_toolchain_resolution_matches_installed_dirs_only() {
        let tmp = tempfile::TempDir::new().unwrap();
        let root = tmp.path();
        let proj = root.join("proj");
        std::fs::create_dir_all(&proj).unwrap();
        let rustup = root.join("rustup-home");
        let tc = rustup.join("toolchains");
        std::fs::create_dir_all(tc.join("1.90.0-aarch64-apple-darwin/bin")).unwrap();
        std::fs::write(tc.join("1.90.0-aarch64-apple-darwin/bin/cargo"), "x").unwrap();
        std::fs::create_dir_all(tc.join("1.95.0-aarch64-apple-darwin/bin")).unwrap();
        let link = tc.join("stable-aarch64-apple-darwin");
        std::os::unix::fs::symlink("1.95.0-aarch64-apple-darwin", &link).unwrap();
        std::fs::write(
            proj.join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.90\"\n",
        )
        .unwrap();
        let pin = resolve_pinned_toolchain(&proj, Some(&rustup)).unwrap();
        assert!(pin.installed, "{pin:?}");
        assert_eq!(pin.resolved_version.as_deref(), Some("1.90.0"));
        assert_eq!(pin.is_usable(), Some("1.90.0"));
        std::fs::write(
            proj.join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"stable\"\n",
        )
        .unwrap();
        let pin = resolve_pinned_toolchain(&proj, Some(&rustup)).unwrap();
        assert_eq!(pin.resolved_version.as_deref(), Some("1.95.0"));
        std::fs::write(
            proj.join("rust-toolchain.toml"),
            "[toolchain]\nchannel = \"1.99.0\"\n",
        )
        .unwrap();
        let pin = resolve_pinned_toolchain(&proj, Some(&rustup)).unwrap();
        assert!(!pin.installed);
        assert!(pin.is_usable().is_none());
        std::fs::write(
            proj.join("rust-toolchain.toml"),
            "[toolchain]\npath = \"../tc\"\n",
        )
        .unwrap();
        let pin = resolve_pinned_toolchain(&proj, Some(&rustup)).unwrap();
        assert!(pin.custom_path.is_some());
        assert!(pin.is_usable().is_none());
    }

    #[test]
    fn regex_style_artifact_names_are_owned_only_with_matching_evidence() {
        assert_eq!(
            artifact_hash("hello-958c5ebbce688271"),
            Some("958c5ebbce688271")
        );
        assert_eq!(
            artifact_hash("libhello_lib-d4aaf63bd60d43fd.rlib"),
            Some("d4aaf63bd60d43fd")
        );
        assert_eq!(
            artifact_hash("hello-a32a19c94229ec1d.d"),
            Some("a32a19c94229ec1d")
        );
        assert!(artifact_hash("hello-ZZZZ19c94229ec1d.rlib").is_none());
        assert!(artifact_hash("my-notes.rlib").is_none());
        let (crate_name, hash) =
            dot_rcgu_hash("hello-a32a19c94229ec1d.336ezshhbyscrz4s9jrvygcqv.1jam0uk.rcgu.o")
                .unwrap();
        assert_eq!(crate_name, "hello");
        assert_eq!(
            active_rcgu_hash("agentgate_lib.00mfbn7jke8epu6ru0fdey7p6.06nz61v.rcgu.o")
                .unwrap()
                .0,
            "agentgate_lib"
        );
        assert!(active_rcgu_hash("evil.00mfbn7jke8epu6ru0fdey7p6.06nz61v.rcgu.o").is_some());
        assert!(active_rcgu_hash("foo.bar.06nz61v.rcgu.o").is_none());
        assert!(active_rcgu_hash("libfoo.rlib").is_none());
        assert_eq!(hash, "a32a19c94229ec1d");
        assert!(dot_rcgu_hash("hello-a32a19c94229ec1d.336ezshhbyscrz4s9jrvygcqv.rcgu.o").is_none());
        assert!(dot_rcgu_hash("random.rcgu.o").is_none());
    }
}
