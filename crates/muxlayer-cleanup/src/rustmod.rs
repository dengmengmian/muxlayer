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
use std::time::Duration;

use crate::accounting::{stat_file, summarize_dir, SizeSummary};
use crate::fs_safety::{
    is_valid_crate_unit_name, is_valid_session_name, probe_lock, unit_snapshot, LockState,
};
use crate::proc::{run_command, CmdOutput};
use crate::protection::lexical_normalize;
use crate::protection::ProtectionPolicy;
use crate::types::{
    BuildState, Candidate, FileIdentity, LockSnapshot, Millis, ProjectKind, RowKind, RowStatus,
    RustAnalysis, RustProfile, RustRow, UnitSnapshot,
};

/// Cargo minor version whose lock protocol was verified end-to-end (T1–T4).
pub const VERIFIED_CARGO_MINOR: u32 = 95;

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

/// Sanitized environment for cargo probes: inherited `CARGO_*` overrides are
/// dropped; `--offline` + `--no-deps` prevent network work.
pub fn sanitized_env() -> Vec<(OsString, OsString)> {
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
        if let Some(value) = std::env::var_os(key) {
            env.push((OsString::from(key), value));
        }
    }
    env.push((OsString::from("CARGO_NET_OFFLINE"), OsString::from("true")));
    env
}

pub fn run_cargo(args: &[&str], cwd: Option<&Path>, timeout_ms: u64) -> CmdOutput {
    let args: Vec<OsString> = args.iter().map(OsString::from).collect();
    run_command(
        std::ffi::OsStr::new("cargo"),
        &args,
        cwd,
        &sanitized_env(),
        Duration::from_millis(timeout_ms),
        4 * 1024 * 1024,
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
    let out = run_cargo(&["--version"], None, 5_000);
    if out.ok() {
        parse_cargo_version(&out.stdout_lossy())
    } else {
        None
    }
}

pub fn is_verified_cargo_version(version: &str) -> bool {
    let mut parts = version.split('.');
    let major = parts.next().and_then(|s| s.parse::<u32>().ok());
    let minor = parts.next().and_then(|s| s.parse::<u32>().ok());
    matches!((major, minor), (Some(1), Some(minor)) if minor == VERIFIED_CARGO_MINOR)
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
    pub error: Option<String>,
}

fn metadata_error(out: &CmdOutput) -> String {
    if out.spawn_error.is_some() {
        return format!(
            "无法启动 cargo metadata: {}",
            out.spawn_error.as_deref().unwrap_or("")
        );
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
    let mut base = RustBase {
        manifest_path: manifest_path.to_path_buf(),
        project_dir: project_dir.to_path_buf(),
        workspace_root: project_dir.to_path_buf(),
        target_dir: None,
        build_dir: None,
        bin_names: Vec::new(),
        is_workspace: false,
        error: None,
    };
    let args = vec![
        OsString::from("metadata"),
        OsString::from("--format-version"),
        OsString::from("1"),
        OsString::from("--no-deps"),
        OsString::from("--offline"),
        OsString::from("--manifest-path"),
        manifest_path.as_os_str().to_os_string(),
    ];
    let out = run_command(
        std::ffi::OsStr::new("cargo"),
        &args,
        Some(project_dir),
        &sanitized_env(),
        Duration::from_millis(METADATA_TIMEOUT_MS),
        4 * 1024 * 1024,
    );
    if !out.ok() {
        base.error = Some(metadata_error(&out));
        return base;
    }
    let json: serde_json::Value = match serde_json::from_slice(&out.stdout) {
        Ok(v) => v,
        Err(e) => {
            base.error = Some(format!("cargo metadata 输出无法解析: {e}"));
            return base;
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
        return base;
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
    base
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
        (RowStatus::Stat, vec!["仅统计，R1 不清理".to_string()])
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
pub fn analyze_rust(base: &RustBase, ctx: &AnalyzeContext<'_>) -> (RustAnalysis, Vec<Candidate>) {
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
        custom_dir: false,
    };
    let (Some(target_dir), Some(build_dir)) = (&base.target_dir, &base.build_dir) else {
        if base.error.is_none() {
            analysis
                .build_state_reasons
                .push("无法确认构建目录，暂不清理".to_string());
        }
        return (analysis, Vec::new());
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
        return (analysis, Vec::new());
    }
    if !ctx.cargo_verified {
        analysis.build_state_reasons.push(format!(
            "未验证的 Cargo 版本（{}），仅支持已验证的 1.95.x；暂不开放清理",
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
                                        if status == RowStatus::Cleanable && !ctx.cargo_verified {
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
                            vec!["最终二进制，保留（R1 不清理候选二进制）".to_string()],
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
                            vec!["构建产物附随文件，保留（R1 仅清理增量缓存）".to_string()],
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
    (analysis, candidates)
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
