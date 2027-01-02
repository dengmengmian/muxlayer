//! Multi-ecosystem asset discovery and verification (R2-C).
//!
//! All project-level artifacts are recognized from static markers and exact
//! tree snapshots; nothing executes project scripts, package-manager hooks,
//! installers or toolchain selection. Symlinks are recorded and unlinked as
//! links only — shared stores and linked projects are never followed.
//!
//! Global caches are restricted to well-known user cache locations or official
//! read-only path probes. Cleanup is limited to official prune/clean commands
//! on explicitly resolved cache paths, or exact tree snapshots for allow-listed
//! regenerable download caches (Electron). Cargo registry/git caches, npm
//! content caches, module download caches and toolchain stores are read-only.

use std::collections::HashMap;
use std::ffi::{OsStr, OsString};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

use serde::{Deserialize, Serialize};

use crate::inventory_source::{FsInventorySource, InventorySource};
use crate::proc::run_command_cancellable;
use crate::protection::ProtectionPolicy;
use crate::rustmod::{display_path, path_within_roots};
use crate::tree::{tree_snapshot, tree_snapshots_match, TreeSnapshot};
use crate::types::{AssetCandidate, GlobalCacheInfo, ProjectKind, TreeTarget};

const PROBE_TIMEOUT_MS: u64 = 5_000;
const MAX_PROJECT_ASSETS: usize = 200;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GlobalCacheEnv {
    pub home: PathBuf,
    pub cargo_home: Option<PathBuf>,
    pub npm_cache: Option<PathBuf>,
    pub pnpm_store: Option<PathBuf>,
    pub yarn_cache: Option<PathBuf>,
    pub go_cache: Option<PathBuf>,
    pub go_mod_cache: Option<PathBuf>,
    pub go_path: Option<PathBuf>,
    pub pip_cache: Option<PathBuf>,
    pub uv_cache: Option<PathBuf>,
    pub electron_cache: Option<PathBuf>,
    pub electron_builder_cache: Option<PathBuf>,
    pub xcode_derived_data: Option<PathBuf>,
    pub cargo_version: Option<String>,
    pub npm_version: Option<String>,
    pub pnpm_version: Option<String>,
    pub yarn_version: Option<String>,
    pub go_version: Option<String>,
    pub pip_version: Option<String>,
    pub uv_version: Option<String>,
    /// Sanitized environment retained for re-running verified official tools.
    #[serde(default)]
    pub tool_env: Vec<(String, String)>,
}

fn env_map(env: &[(OsString, OsString)]) -> HashMap<String, String> {
    env.iter()
        .map(|(k, v)| {
            (
                k.to_string_lossy().to_string(),
                v.to_string_lossy().to_string(),
            )
        })
        .collect()
}

fn run_probe(
    program: &str,
    args: &[&str],
    cwd: Option<&Path>,
    env: &[(OsString, OsString)],
    cancel: &dyn Fn() -> bool,
) -> Option<String> {
    let cmd_args: Vec<OsString> = args.iter().map(OsString::from).collect();
    let base = std::path::Path::new(program)
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_else(|| program.to_ascii_lowercase());
    let sub = args.first().copied().unwrap_or("");
    let reason = format!("ecosystem_probe:{base}:{sub}");
    let repository_id = cwd.map(|c| crate::proc::anonymous_id("repo", &c.to_string_lossy()));
    let out = crate::proc::with_process_fields(&reason, None, repository_id, None, || {
        run_command_cancellable(
            OsStr::new(program),
            &cmd_args,
            cwd,
            env,
            Duration::from_millis(PROBE_TIMEOUT_MS),
            64 * 1024,
            Some(cancel),
        )
    });
    if out.ok() {
        Some(out.stdout_lossy().trim().to_string())
    } else {
        None
    }
}

fn first_line_version(text: &str) -> Option<String> {
    let first = text.lines().next()?.trim();
    if first.is_empty() {
        None
    } else {
        Some(first.chars().take(80).collect())
    }
}

fn sanitized_tool_env(env: &HashMap<String, String>) -> Vec<(OsString, OsString)> {
    let mut out = Vec::new();
    for key in [
        "PATH",
        "HOME",
        "TMPDIR",
        "USER",
        "LOGNAME",
        "LANG",
        "TERM",
        "XDG_DATA_HOME",
        "XDG_CACHE_HOME",
        "XDG_CONFIG_HOME",
        "PNPM_HOME",
        "PNPM_STORE_DIR",
        "PIP_CACHE_DIR",
        "UV_CACHE_DIR",
        "GOCACHE",
        "GOMODCACHE",
        "GOPATH",
        "GOENV",
        "CARGO_HOME",
        "RUSTUP_HOME",
        "RUSTUP_TOOLCHAIN",
        "NPM_CONFIG_CACHE",
        "YARN_CACHE_FOLDER",
    ] {
        if let Some(value) = env.get(key) {
            if key == "RUSTUP_TOOLCHAIN"
                && (value.is_empty()
                    || value.len() > 128
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')))
            {
                continue;
            }
            // Path-like variables must be absolute; relative values would
            // otherwise resolve against the probe/command working directory.
            let path_like = matches!(
                key,
                "HOME"
                    | "TMPDIR"
                    | "XDG_DATA_HOME"
                    | "XDG_CACHE_HOME"
                    | "XDG_CONFIG_HOME"
                    | "PNPM_HOME"
                    | "PNPM_STORE_DIR"
                    | "PIP_CACHE_DIR"
                    | "UV_CACHE_DIR"
                    | "GOCACHE"
                    | "GOMODCACHE"
                    | "GOPATH"
                    | "GOENV"
                    | "CARGO_HOME"
                    | "RUSTUP_HOME"
                    | "NPM_CONFIG_CACHE"
                    | "YARN_CACHE_FOLDER"
            );
            if !path_like || Path::new(value.as_str()).is_absolute() {
                out.push((OsString::from(key), OsString::from(value)));
            }
        }
    }
    out.push((OsString::from("GOTOOLCHAIN"), OsString::from("local")));
    // Go telemetry defaults to local counter writes; probes must stay read-only.
    out.push((OsString::from("GOTELEMETRY"), OsString::from("off")));
    out.push((
        OsString::from("PIP_DISABLE_PIP_VERSION_CHECK"),
        OsString::from("1"),
    ));
    // Never let a probe start pip with the working directory on sys.path.
    out.push((OsString::from("PYTHONSAFEPATH"), OsString::from("1")));
    // Never auto-install/update toolchains while probing.
    out.push((OsString::from("RUSTUP_AUTO_INSTALL"), OsString::from("0")));
    out.push((
        OsString::from("RUSTUP_NO_UPDATE_CHECK"),
        OsString::from("1"),
    ));
    // Node package managers: no update notifier, no telemetry, no corepack
    // download or automatic package-manager version switching.
    out.push((OsString::from("NO_UPDATE_NOTIFIER"), OsString::from("1")));
    out.push((
        OsString::from("npm_config_update_notifier"),
        OsString::from("false"),
    ));
    out.push((
        OsString::from("npm_config_manage_package_manager_versions"),
        OsString::from("false"),
    ));
    out.push((
        OsString::from("COREPACK_ENABLE_NETWORK"),
        OsString::from("0"),
    ));
    out.push((
        OsString::from("COREPACK_ENABLE_DOWNLOAD_PROMPT"),
        OsString::from("0"),
    ));
    out.push((
        OsString::from("COREPACK_ENABLE_AUTO_PIN"),
        OsString::from("0"),
    ));
    out.push((
        OsString::from("COREPACK_ENABLE_STRICT"),
        OsString::from("0"),
    ));
    out.push((OsString::from("YARN_ENABLE_NETWORK"), OsString::from("0")));
    out.push((OsString::from("YARN_ENABLE_TELEMETRY"), OsString::from("0")));
    out.push((OsString::from("UV_OFFLINE"), OsString::from("1")));
    out.push((OsString::from("UV_NO_PROGRESS"), OsString::from("1")));
    if !out
        .iter()
        .any(|(k, _)| k == std::ffi::OsStr::new("RUSTUP_TOOLCHAIN"))
    {
        if let Some(toolchain) = crate::rustmod::active_rustup_toolchain() {
            out.push((
                OsString::from("RUSTUP_TOOLCHAIN"),
                OsString::from(toolchain),
            ));
        }
    }
    out
}

fn abs_map_path(map: &HashMap<String, String>, key: &str) -> Option<PathBuf> {
    map.get(key).map(PathBuf::from).filter(|p| p.is_absolute())
}

/// Resolve installed tool versions and user cache paths from an explicit
/// environment. No project directory is used as cwd; no network or installs.
pub fn resolve_global_cache_env(
    env: &[(OsString, OsString)],
    cancel: &dyn Fn() -> bool,
) -> GlobalCacheEnv {
    let map = env_map(env);
    let home = map
        .get("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/"));
    let tool_env = sanitized_tool_env(&map);
    let mut resolved = GlobalCacheEnv {
        home: home.clone(),
        tool_env: tool_env
            .iter()
            .map(|(k, v)| {
                (
                    k.to_string_lossy().to_string(),
                    v.to_string_lossy().to_string(),
                )
            })
            .collect(),
        ..Default::default()
    };
    resolved.cargo_home = abs_map_path(&map, "CARGO_HOME").or_else(|| Some(home.join(".cargo")));
    resolved.npm_cache = abs_map_path(&map, "NPM_CONFIG_CACHE").or_else(|| Some(home.join(".npm")));

    // Run the resolved toolchain's cargo directly (never the rustup proxy).
    resolved.cargo_version = crate::rustmod::cargo_version_with_env(&tool_env, Some(cancel));
    resolved.npm_version = run_probe(
        "npm",
        &["--version", "--offline"],
        Some(home.as_path()),
        &tool_env,
        cancel,
    )
    .and_then(|s| first_line_version(&s));

    if let Some(ver) = run_probe(
        "pnpm",
        &["--version"],
        Some(home.as_path()),
        &tool_env,
        cancel,
    )
    .and_then(|s| first_line_version(&s))
    {
        resolved.pnpm_version = Some(ver);
        resolved.pnpm_store = run_probe(
            "pnpm",
            &["store", "path"],
            Some(home.as_path()),
            &tool_env,
            cancel,
        )
        .and_then(|s| {
            let p = PathBuf::from(s.lines().next()?.trim());
            p.is_absolute().then_some(p)
        })
        .and_then(|p| valid_pnpm_store(&p, &home));
    }
    if let Some(ver) = run_probe(
        "yarn",
        &["--version"],
        Some(home.as_path()),
        &tool_env,
        cancel,
    )
    .and_then(|s| first_line_version(&s))
    {
        resolved.yarn_version = Some(ver);
    }
    resolved.yarn_cache = abs_map_path(&map, "YARN_CACHE_FOLDER").or_else(|| {
        let mac = home.join("Library/Caches/Yarn");
        if mac.exists() {
            Some(mac)
        } else {
            let linux = home.join(".cache/yarn");
            linux.exists().then_some(linux)
        }
    });

    // Go writes telemetry counters under $HOME/Library/Application
    // Support/go/telemetry even for read-only probes. Probe with an isolated
    // temporary HOME and explicit cache paths so user configuration is never
    // modified. GOTELEMETRYDIR/GOTELEMETRY are not honored by current Go.
    let go_probe = {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let dir = std::env::temp_dir().join(format!(
            "muxlayer-go-probe-{}-{nanos}",
            std::process::id()
        ));
        let _ = fs::create_dir_all(&dir);
        let mut env = tool_env.clone();
        env.retain(|(k, _)| {
            !matches!(
                k.to_str(),
                Some("HOME" | "GOCACHE" | "GOMODCACHE" | "GOPATH" | "GOENV" | "GOTELEMETRYDIR")
            )
        });
        env.push((OsString::from("HOME"), dir.as_os_str().to_os_string()));
        env.push((OsString::from("GOTELEMETRY"), OsString::from("off")));
        let real_home = home.to_string_lossy().to_string();
        let set_or = |env: &mut Vec<(OsString, OsString)>, key: &str, default: String| {
            if let Some(v) = map.get(key) {
                if Path::new(v).is_absolute() {
                    env.push((OsString::from(key), OsString::from(v)));
                    return;
                }
            }
            env.push((OsString::from(key), OsString::from(default)));
        };
        set_or(&mut env, "GOCACHE", format!("{real_home}/Library/Caches/go-build"));
        set_or(&mut env, "GOPATH", format!("{real_home}/go"));
        set_or(&mut env, "GOMODCACHE", format!("{real_home}/go/pkg/mod"));
        // Preserve reading the user's Go env config without writing to HOME.
        if let Some(v) = map.get("GOENV") {
            if Path::new(v).is_absolute() {
                env.push((OsString::from("GOENV"), OsString::from(v)));
            }
        } else {
            env.push((
                OsString::from("GOENV"),
                OsString::from(format!("{real_home}/Library/Application Support/go/env")),
            ));
        }
        (env, dir)
    };
    let go_result = {
        let (ref go_env, ref go_dir) = go_probe;
        let _ = go_dir;
        let ver = run_probe("go", &["version"], Some(home.as_path()), go_env, cancel)
            .and_then(|s| first_line_version(&s));
        let out = ver.as_ref().map(|_| {
            run_probe(
                "go",
                &["env", "GOCACHE", "GOMODCACHE", "GOPATH"],
                Some(home.as_path()),
                go_env,
                cancel,
            )
        });
        (ver, out.flatten())
    };
    let _ = fs::remove_dir_all(&go_probe.1);
    if let Some(ver) = go_result.0 {
        resolved.go_version = Some(ver);
        let out = go_result.1;
        if let Some(text) = out {
            let lines: Vec<&str> = text
                .lines()
                .map(|l| l.trim())
                .filter(|l| !l.is_empty())
                .collect();
            if lines.len() >= 3 {
                resolved.go_cache = lines[0].starts_with('/').then(|| PathBuf::from(lines[0]));
                resolved.go_mod_cache = lines[1].starts_with('/').then(|| PathBuf::from(lines[1]));
                resolved.go_path = lines[2].starts_with('/').then(|| PathBuf::from(lines[2]));
            }
        }
        if resolved.go_cache.is_none() {
            resolved.go_cache = abs_map_path(&map, "GOCACHE")
                .or_else(|| Some(home.join("Library/Caches/go-build")));
        }
        resolved.go_cache = resolved
            .go_cache
            .take()
            .and_then(|p| valid_go_build_cache(&p, &home));
        if resolved.go_mod_cache.is_none() {
            resolved.go_mod_cache =
                abs_map_path(&map, "GOMODCACHE").or_else(|| Some(home.join("go/pkg/mod")));
        }
    }
    if let Some(ver) = run_probe(
        "python3",
        &["-I", "-m", "pip", "--version"],
        Some(home.as_path()),
        &tool_env,
        cancel,
    )
    .and_then(|s| first_line_version(&s))
    {
        resolved.pip_version = Some(ver);
        resolved.pip_cache = run_probe(
            "python3",
            &["-I", "-m", "pip", "cache", "dir"],
            Some(home.as_path()),
            &tool_env,
            cancel,
        )
        .and_then(|s| {
            let p = PathBuf::from(s.lines().next()?.trim());
            p.is_absolute().then_some(p)
        })
        .or_else(|| abs_map_path(&map, "PIP_CACHE_DIR"))
        .or_else(|| Some(home.join("Library/Caches/pip")));
        resolved.pip_cache = resolved
            .pip_cache
            .take()
            .and_then(|p| valid_pip_cache(&p, &home));
    }
    if let Some(ver) = run_probe(
        "uv",
        &["--version"],
        Some(home.as_path()),
        &tool_env,
        cancel,
    )
    .and_then(|s| first_line_version(&s))
    {
        resolved.uv_version = Some(ver);
        resolved.uv_cache = run_probe(
            "uv",
            &["cache", "dir"],
            Some(home.as_path()),
            &tool_env,
            cancel,
        )
        .and_then(|s| {
            let p = PathBuf::from(s.lines().next()?.trim());
            p.is_absolute().then_some(p)
        })
        .or_else(|| Some(home.join("Library/Caches/uv")));
    }

    // A cache leaf that is itself a symlink is never accepted: deleting
    // through it could remove an arbitrary user directory.
    let e_cache = home.join("Library/Caches/electron");
    resolved.electron_cache = is_real_dir(&e_cache).then_some(e_cache);
    let eb_cache = home.join("Library/Caches/electron-builder");
    resolved.electron_builder_cache = is_real_dir(&eb_cache).then_some(eb_cache);
    let dd = home.join("Library/Developer/Xcode/DerivedData");
    resolved.xcode_derived_data = is_real_dir(&dd).then_some(dd);
    resolved
}

fn is_real_dir(path: &Path) -> bool {
    fs::symlink_metadata(path)
        .map(|m| m.file_type().is_dir())
        .unwrap_or(false)
}

fn path_ancestor_of_home(canon: &Path, home: &Path) -> bool {
    let home = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
    canon == Path::new("/") || canon == home || home.starts_with(canon)
}

fn cache_base_ok(path: &Path, home: &Path) -> Option<PathBuf> {
    if !path.is_absolute() || !is_real_dir(path) {
        return None;
    }
    let canon = fs::canonicalize(path).ok()?;
    if path_ancestor_of_home(&canon, home) {
        return None;
    }
    Some(canon)
}

fn valid_go_build_cache(path: &Path, home: &Path) -> Option<PathBuf> {
    let canon = cache_base_ok(path, home)?;
    let readme = canon.join("README");
    let meta = fs::symlink_metadata(&readme).ok()?;
    if !meta.file_type().is_file() || meta.len() > 4096 {
        return None;
    }
    let text = fs::read(&readme).ok()?;
    crate::access::record_manifest_read(
        crate::access::current_consumer(),
        text.len() as u64,
    );
    if !text.starts_with(b"This directory holds cached build artifacts from the Go build system.") {
        return None;
    }
    Some(canon)
}

fn valid_pip_cache(path: &Path, home: &Path) -> Option<PathBuf> {
    let canon = cache_base_ok(path, home)?;
    let name = canon
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    let name_ok =
        name == "pip" || name == "pip-cache" || name.starts_with("pip-") || name.ends_with("-pip");
    let under_known = {
        let home_c = fs::canonicalize(home).unwrap_or_else(|_| home.to_path_buf());
        canon == home_c.join("Library/Caches/pip") || canon == home_c.join(".cache/pip")
    };
    if !(name_ok || under_known) {
        return None;
    }
    let has_marker = ["http-v2", "http", "wheels", "selfcheck.json"]
        .iter()
        .any(|m| fs::symlink_metadata(canon.join(m)).is_ok());
    if !has_marker {
        return None;
    }
    Some(canon)
}

fn valid_pnpm_store(path: &Path, home: &Path) -> Option<PathBuf> {
    // pnpm may report its default store path before it has been created on
    // first use, so validate the path shape; existence/symlink checks happen
    // at scan/execute time.
    if !path.is_absolute() {
        return None;
    }
    let normalized = crate::protection::lexical_normalize(path);
    let has_pnpm = normalized
        .components()
        .any(|c| c.as_os_str().to_string_lossy().eq_ignore_ascii_case("pnpm"));
    let has_store = normalized.components().any(|c| {
        c.as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case("store")
    });
    if !has_pnpm || !has_store {
        return None;
    }
    let home_norm = crate::protection::lexical_normalize(home);
    if normalized == Path::new("/") || normalized == home_norm || home_norm.starts_with(&normalized)
    {
        return None;
    }
    match fs::symlink_metadata(&normalized) {
        Ok(meta) => {
            if !meta.file_type().is_dir() {
                return None;
            }
            let canon = fs::canonicalize(&normalized).ok()?;
            if path_ancestor_of_home(&canon, home) {
                return None;
            }
            Some(canon)
        }
        Err(_) => Some(normalized),
    }
}

/// Only well-known cache locations (or directories positively identified as
/// the tool's own cache by content markers/path shape) may be acted on by an
/// official cleanup command. Arbitrary env-provided paths stay read-only.
pub fn cache_path_allowed(action: &str, path: &Path, home: &Path) -> bool {
    match action {
        "go_clean_cache" | "go" => valid_go_build_cache(path, home).is_some(),
        "pip_cache_purge" | "pip" => valid_pip_cache(path, home).is_some(),
        "pnpm_store_prune" | "pnpm" => valid_pnpm_store(path, home).is_some(),
        _ => false,
    }
}

/// Global cache paths that may ever be deleted as tree snapshots (allow-list).
pub fn allowlisted_global_tree_paths(env: &GlobalCacheEnv) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for p in [&env.electron_cache, &env.electron_builder_cache]
        .into_iter()
        .flatten()
    {
        // The cache directory itself must be a real directory, never a
        // symlink; canonicalization is only allowed to resolve its parent.
        if p.is_absolute() && is_real_dir(p) {
            let parent = p.parent().and_then(|d| fs::canonicalize(d).ok());
            if let (Some(parent), Some(name)) = (parent, p.file_name()) {
                out.push(parent.join(name));
            }
        }
    }
    out
}

fn fnv(bytes: &[u8]) -> u64 {
    let mut h = 0xcbf29ce484222325u64;
    for b in bytes {
        h ^= u64::from(*b);
        h = h.wrapping_mul(0x100000001b3);
    }
    h
}

fn asset_id(kind: &str, path: &str) -> String {
    format!(
        "a{:016x}{:08x}",
        fnv(path.as_bytes()),
        fnv(kind.as_bytes()) as u32
    )
}

/// Stable id for asset candidates created outside this module (Rust profiles).
pub fn asset_stable_id(kind: &str, path: &str) -> String {
    asset_id(kind, path)
}

fn is_public_ca_bundle(rel_path: &str) -> bool {
    // Python virtualenvs ship pip's vendored certifi CA bundle under
    // site-packages. It is a public, regenerable certificate store, not a
    // user secret; user protection rules still win below.
    let lower = rel_path.to_ascii_lowercase();
    lower.ends_with("/cacert.pem") && lower.contains("site-packages/")
}

fn path_is_protected_in_tree(
    root: &Path,
    snap: &TreeSnapshot,
    policy: &ProtectionPolicy,
    allow_public_ca: bool,
) -> Option<String> {
    if let Some(r) = policy.is_protected(root) {
        return Some(r);
    }
    if policy.is_excluded(root) {
        return Some("路径已被排除".to_string());
    }
    for e in &snap.entries {
        let p = root.join(&e.rel_path);
        if let Some(r) = policy.is_protected(&p) {
            if allow_public_ca && r == "密钥/证书文件" && is_public_ca_bundle(&e.rel_path) {
                continue;
            }
            return Some(format!("{}（{}）", r, e.rel_path));
        }
        if policy.is_excluded(&p) {
            return Some(format!("路径已被排除（{}）", e.rel_path));
        }
    }
    None
}

#[allow(clippy::too_many_arguments)]
fn make_tree_asset(
    source: &dyn InventorySource,
    id: String,
    project_id: Option<String>,
    project_name: String,
    root: String,
    ecosystem: &str,
    kind: &str,
    scope: &str,
    display_name: &str,
    targets_path: &[PathBuf],
    policy: &ProtectionPolicy,
    authorized_roots: &[PathBuf],
    requires_rebuild: bool,
    requires_reinstall: bool,
    requires_network: bool,
    risk: &str,
    recovery: &str,
    evidence: Vec<String>,
    now_ms: i64,
    keep_days: u32,
    extra_blockers: Vec<String>,
    cancel: Option<&dyn Fn() -> bool>,
) -> AssetCandidate {
    let primary = targets_path
        .first()
        .map(|p| display_path(p))
        .unwrap_or_default();
    let mut targets = Vec::new();
    let mut reasons = extra_blockers;
    let mut cleanable = reasons.is_empty();
    let mut allocated = 0u64;
    let mut reclaimable = 0u64;
    let mut shared = 0u64;
    let mut logical = 0u64;
    let mut files = 0u64;
    let mut newest: Option<i64> = None;
    for path in targets_path {
        if !path_within_roots(path, authorized_roots) {
            cleanable = false;
            reasons.push("路径位于已授权范围之外".to_string());
            continue;
        }
        match source.asset_tree(path, cancel) {
            Ok(snapshot) => {
                let entries = snapshot.entries.len();
                if let Some(hit) =
                    path_is_protected_in_tree(path, &snapshot, policy, kind == "python_venv")
                {
                    cleanable = false;
                    reasons.push(format!("包含受保护内容：{hit}"));
                }
                allocated = allocated.saturating_add(snapshot.allocated_bytes);
                reclaimable = reclaimable.saturating_add(snapshot.reclaimable_bytes);
                shared = shared.saturating_add(snapshot.shared_hardlink_bytes);
                logical = logical.saturating_add(snapshot.logical_bytes);
                files = files.saturating_add(snapshot.files + snapshot.symlinks);
                if snapshot.newest_mtime_ms > 0 {
                    newest = Some(newest.map_or(snapshot.newest_mtime_ms, |n| {
                        n.max(snapshot.newest_mtime_ms)
                    }));
                }
                targets.push(TreeTarget {
                    path: display_path(path),
                    snapshot: snapshot.clone(),
                });
                let _ = entries;
            }
            Err(e) => {
                cleanable = false;
                reasons.push(format!("无法验证目录结构：{}", e));
            }
        }
    }
    if targets.is_empty() && reasons.is_empty() {
        cleanable = false;
        reasons.push("目标为空或不可读取".to_string());
    }
    let newest_ms = newest.unwrap_or(0);
    let cutoff = now_ms - i64::from(keep_days) * 86_400_000;
    let stale = keep_days > 0 && newest_ms > 0 && newest_ms <= cutoff;
    // Default selection only for low-cost generated caches; never dependencies or venvs.
    let default_selected = cleanable && !requires_reinstall && !requires_network && stale;
    AssetCandidate {
        id,
        project_id,
        project_name,
        root,
        ecosystem: ecosystem.to_string(),
        kind: kind.to_string(),
        scope: scope.to_string(),
        display_name: display_name.to_string(),
        path: primary,
        targets,
        allocated_bytes: allocated,
        reclaimable_bytes: if cleanable { reclaimable } else { 0 },
        shared_hardlink_bytes: shared,
        logical_bytes: logical,
        files,
        newest_mtime_ms: newest,
        cleanable,
        reasons,
        default_selected,
        requires_rebuild,
        requires_reinstall,
        requires_network,
        risk: risk.to_string(),
        recovery: recovery.to_string(),
        evidence,
        lock: None,
        target_lock: None,
        locks: Vec::new(),
        cargo_version: None,
        manifest_path: None,
        workspace_root: None,
        target_dir: None,
        build_dir: None,
        command_action: None,
        command_cache_path: None,
        toolchain_pin: None,
        unit_roots: Vec::new(),
        units: Vec::new(),
        residual_unknown_bytes: 0,
        residual_unknown_files: 0,
        residual_protected_bytes: 0,
        residual_protected_files: 0,
    }
}

fn exists_non_symlink_dir(source: &dyn InventorySource, path: &Path) -> Option<crate::inventory_source::PathFacts> {
    let facts = source.summary(path);
    if facts.kind == "dir" && facts.error.as_deref() != Some("symlink") {
        Some(facts)
    } else {
        None
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum NodeModulesGitState {
    NotRepo,
    Untracked,
    Tracked,
    Unknown,
}

/// Resolve whether Git tracks `node_modules` relative to `project_dir`.
///
/// The Git command runs with `project_dir` as cwd and a fixed literal pathspec
/// `node_modules`, so nested repositories, monorepo packages, worktrees
/// (`.git` file) and submodules all use the same relative base. Repository
/// presence is probed up the ancestor chain; permission/IO errors while
/// probing are reported as `Unknown` (callers protect conservatively).
pub(crate) fn node_modules_git_state(
    project_dir: &Path,
    cancel: Option<&dyn Fn() -> bool>,
) -> NodeModulesGitState {
    let mut cur = Some(project_dir);
    let mut found_repo = false;
    while let Some(p) = cur {
        match fs::symlink_metadata(p.join(".git")) {
            Ok(_) => {
                found_repo = true;
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                cur = p.parent();
            }
            Err(_) => return NodeModulesGitState::Unknown,
        }
    }
    if !found_repo {
        return NodeModulesGitState::NotRepo;
    }
    let no_cancel = || false;
    let cancel_fn: &dyn Fn() -> bool = match cancel {
        Some(f) => f,
        None => &no_cancel,
    };
    let out = match crate::worktree::git_ok_cancel(
        &["ls-files", "-z", "--", ":(literal)node_modules"],
        project_dir,
        cancel_fn,
    ) {
        Some(out) => out,
        None => return NodeModulesGitState::Unknown,
    };
    if out.split('\0').all(|entry| entry.is_empty()) {
        NodeModulesGitState::Untracked
    } else {
        NodeModulesGitState::Tracked
    }
}

/// Batch `node_modules` Git tracking checks for many projects: one
/// `git ls-files` per repository instead of one subprocess per project.
/// Results are keyed by the exact project directory. Any repository-level
/// error marks all its projects Unknown (conservative protection).
fn file_stat_signature(path: &Path) -> String {
    match fs::symlink_metadata(path) {
        Ok(m) => {
            #[cfg(unix)]
            {
                use std::os::unix::fs::MetadataExt;
                format!(
                    "{}:{}:{}.{}:{}.{}",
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

fn git_dir_for(repo_root: &Path) -> PathBuf {
    let dotgit = repo_root.join(".git");
    if dotgit.is_file() {
        if let Ok(text) = fs::read_to_string(&dotgit) {
            if let Some(rest) = text.trim().strip_prefix("gitdir:") {
                let raw = PathBuf::from(rest.trim());
                return if raw.is_absolute() {
                    raw
                } else {
                    repo_root.join(raw)
                };
            }
        }
    }
    dotgit
}

/// Signature of every repository-local input that can change `git ls-files`
/// output (index, config, HEAD, sparse-checkout file).
fn git_index_signature(repo_root: &Path) -> String {
    let git_dir = git_dir_for(repo_root);
    [
        format!("dir={}", git_dir.to_string_lossy()),
        format!("index={}", file_stat_signature(&git_dir.join("index"))),
        format!("config={}", file_stat_signature(&git_dir.join("config"))),
        format!("head={}", file_stat_signature(&git_dir.join("HEAD"))),
        format!(
            "sparse={}",
            file_stat_signature(&git_dir.join("info/sparse-checkout"))
        ),
        format!(
            "exclude={}",
            file_stat_signature(&git_dir.join("info/exclude"))
        ),
    ]
    .join("|")
}

fn git_ls_files_cache(
) -> &'static std::sync::Mutex<std::collections::HashMap<String, Vec<String>>> {
    static CACHE: OnceLock<
        std::sync::Mutex<std::collections::HashMap<String, Vec<String>>>,
    > = OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(std::collections::HashMap::new()))
}

pub(crate) fn node_modules_git_states_for_projects(
    project_dirs: &[PathBuf],
    cancel: Option<&dyn Fn() -> bool>,
) -> HashMap<PathBuf, NodeModulesGitState> {
    use std::collections::BTreeMap;
    let mut out: HashMap<PathBuf, NodeModulesGitState> = HashMap::new();
    let mut groups: BTreeMap<PathBuf, Vec<(PathBuf, String)>> = BTreeMap::new();
    for project_dir in project_dirs {
        if cancel.map(|f| f()).unwrap_or(false) {
            out.insert(project_dir.clone(), NodeModulesGitState::Unknown);
            continue;
        }
        // Same repository resolution as node_modules_git_state: nearest
        // ancestor containing `.git` (directory, file or symlink).
        let mut cur = Some(project_dir.as_path());
        let mut repo_root: Option<PathBuf> = None;
        while let Some(p) = cur {
            match fs::symlink_metadata(p.join(".git")) {
                Ok(_) => {
                    repo_root = Some(p.to_path_buf());
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    cur = p.parent();
                }
                Err(_) => {
                    out.insert(project_dir.clone(), NodeModulesGitState::Unknown);
                    break;
                }
            }
        }
        let Some(repo_root) = repo_root else {
            out.entry(project_dir.clone())
                .or_insert(NodeModulesGitState::NotRepo);
            continue;
        };
        let rel = project_dir
            .strip_prefix(&repo_root)
            .map(|r| r.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        groups
            .entry(repo_root)
            .or_default()
            .push((project_dir.clone(), rel));
    }
    for (repo_root, projects) in groups {
        if cancel.map(|f| f()).unwrap_or(false) {
            for (p, _) in projects {
                out.insert(p, NodeModulesGitState::Unknown);
            }
            continue;
        }
        let mut args: Vec<String> = vec!["ls-files".into(), "-z".into(), "--".into()];
        for (_, rel) in &projects {
            let pathspec = if rel.is_empty() {
                ":(literal)node_modules".to_string()
            } else {
                format!(":(top,literal){rel}/node_modules")
            };
            args.push(pathspec);
        }
        let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
        let cache_key = format!(
            "{}|{}|{}",
            repo_root.to_string_lossy(),
            git_index_signature(&repo_root),
            args.join("\u{1f}")
        );
        let cached = git_ls_files_cache()
            .lock()
            .ok()
            .and_then(|c| c.get(&cache_key).cloned());
        let tracked: Vec<String> = match cached {
            Some(hit) => hit,
            None => {
                let out_cmd = crate::proc::with_process_fields(
                    "git_ls_files",
                    None,
                    Some(crate::proc::anonymous_id(
                        "repo",
                        &repo_root.to_string_lossy(),
                    )),
                    None,
                    || {
                        crate::worktree::run_git_command(
                            &arg_refs,
                            Some(&repo_root),
                            crate::worktree::GIT_TIMEOUT_MS_PUB,
                            cancel,
                        )
                    },
                );
                if !out_cmd.ok() {
                    for (p, _) in projects {
                        out.insert(p, NodeModulesGitState::Unknown);
                    }
                    continue;
                }
                let parsed: Vec<String> = out_cmd
                    .stdout
                    .split(|b| *b == 0)
                    .filter(|part| !part.is_empty())
                    .map(|part| String::from_utf8_lossy(part).to_string())
                    .collect();
                if let Ok(mut cache) = git_ls_files_cache().lock() {
                    if cache.len() >= 1024 && !cache.contains_key(&cache_key) {
                        cache.clear();
                    }
                    cache.insert(cache_key, parsed.clone());
                }
                parsed
            }
        };
        for (project_dir, rel) in projects {
            let prefix = if rel.is_empty() {
                "node_modules/".to_string()
            } else {
                format!("{rel}/node_modules/")
            };
            let is_tracked = tracked
                .iter()
                .any(|entry| entry == prefix.trim_end_matches('/') || entry.starts_with(&prefix));
            out.insert(
                project_dir,
                if is_tracked {
                    NodeModulesGitState::Tracked
                } else {
                    NodeModulesGitState::Untracked
                },
            );
        }
    }
    out
}

fn has_any_file(source: &dyn InventorySource, dir: &Path, names: &[&str]) -> bool {
    names.iter().any(|n| source.summary(&dir.join(n)).kind == "file")
}

fn read_small_text(path: &Path, max: usize) -> Option<String> {
    let meta = fs::symlink_metadata(path).ok()?;
    if !meta.file_type().is_file() || meta.len() > max as u64 {
        return None;
    }
    let bytes = fs::read(path).ok()?;
    crate::access::record_manifest_read(
        crate::access::current_consumer(),
        bytes.len() as u64,
    );
    Some(String::from_utf8_lossy(&bytes).to_string())
}

fn project_evidence(
    source: &dyn InventorySource,
    project_dir: &Path,
    markers: &[&str],
) -> Vec<String> {
    markers
        .iter()
        .filter(|m| !source.summary(&project_dir.join(m)).kind.is_empty())
        .map(|m| format!("发现 {}", m))
        .collect()
}

/// Validate a Python `__pycache__` directory: only bytecode files, and each
/// compiled module must have its source `.py` beside the cache directory.
fn validate_pycache(source: &dyn InventorySource, dir: &Path) -> Vec<String> {
    let mut blockers = Vec::new();
    let Ok(entries) = source.list_dir(dir) else {
        blockers.push("无法读取缓存目录".to_string());
        return blockers;
    };
    let Some(parent) = dir.parent() else {
        blockers.push("缺少源目录".to_string());
        return blockers;
    };
    let mut saw_any = false;
    for entry in entries {
        if entry.is_dir() {
            blockers.push(format!("包含未知子目录 {}", entry.name));
            continue;
        }
        if !entry.is_file() {
            blockers.push(format!("包含非普通文件 {}", entry.name));
            continue;
        }
        let name = entry.name.clone();
        if name == "CACHEDIR.TAG" {
            continue;
        }
        if !name.ends_with(".pyc") && !name.ends_with(".pyo") {
            blockers.push(format!("包含非字节码文件 {}", name));
            continue;
        }
        saw_any = true;
        let stem = name
            .strip_suffix(".pyc")
            .or_else(|| name.strip_suffix(".pyo"))
            .unwrap_or("");
        // CPython tags: `foo.cpython-39.pyc`, `foo.cpython-39.opt-1.pyc`.
        let source_stem = if let Some(idx) = stem.find(".cpython-") {
            &stem[..idx]
        } else if let Some(idx) = stem.find(".") {
            &stem[..idx]
        } else {
            stem
        };
        if source_stem.is_empty() {
            blockers.push(format!("无法确认 {} 的源文件", name));
            continue;
        }
        let source_path = parent.join(format!("{source_stem}.py"));
        if source.summary(&source_path).kind.is_empty() {
            blockers.push(format!("{} 没有对应源文件，可能是唯一可用程序", name));
        }
    }
    if !saw_any && blockers.is_empty() {
        blockers.push("目录中没有字节码缓存".to_string());
    }
    blockers
}

/// Discover safe project-level candidates for Node, Python, Swift and Electron.
/// Rust profile candidates are added by `rustmod`.
#[allow(clippy::too_many_arguments)]
pub fn analyze_project_assets(
    project_id: &str,
    project_name: &str,
    project_dir: &Path,
    project_root: &Path,
    kinds: &[ProjectKind],
    nested_projects: &[PathBuf],
    policy: &ProtectionPolicy,
    authorized_roots: &[PathBuf],
    keep_days: u32,
    now_ms: i64,
    cancel: Option<&dyn Fn() -> bool>,
) -> Vec<AssetCandidate> {
    let source = FsInventorySource;
    analyze_project_assets_with_source(
        &source,
        project_id,
        project_name,
        project_dir,
        project_root,
        kinds,
        nested_projects,
        policy,
        authorized_roots,
        keep_days,
        now_ms,
        cancel,
    )
}

#[allow(clippy::too_many_arguments)]
pub fn analyze_project_assets_with_source(
    source: &dyn InventorySource,
    project_id: &str,
    project_name: &str,
    project_dir: &Path,
    project_root: &Path,
    kinds: &[ProjectKind],
    nested_projects: &[PathBuf],
    policy: &ProtectionPolicy,
    authorized_roots: &[PathBuf],
    keep_days: u32,
    now_ms: i64,
    cancel: Option<&dyn Fn() -> bool>,
) -> Vec<AssetCandidate> {
    analyze_project_assets_with_source_and_git(
        source,
        project_id,
        project_name,
        project_dir,
        project_root,
        kinds,
        nested_projects,
        policy,
        authorized_roots,
        keep_days,
        now_ms,
        cancel,
        None,
    )
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn analyze_project_assets_with_source_and_git(
    source: &dyn InventorySource,
    project_id: &str,
    project_name: &str,
    project_dir: &Path,
    project_root: &Path,
    kinds: &[ProjectKind],
    nested_projects: &[PathBuf],
    policy: &ProtectionPolicy,
    authorized_roots: &[PathBuf],
    keep_days: u32,
    now_ms: i64,
    cancel: Option<&dyn Fn() -> bool>,
    node_modules_git_override: Option<NodeModulesGitState>,
) -> Vec<AssetCandidate> {
    let mut out = Vec::new();
    let root_str = display_path(project_root);
    let mut push = |c: AssetCandidate| {
        if out.len() < MAX_PROJECT_ASSETS {
            out.push(c);
        }
    };

    let is_node = kinds.contains(&ProjectKind::Node)
        || !source.summary(&project_dir.join("package.json")).kind.is_empty();
    if is_node {
        let mut evidence = project_evidence(
            source,
            project_dir,
            &[
                "package.json",
                "package-lock.json",
                "npm-shrinkwrap.json",
                "pnpm-lock.yaml",
                "pnpm-workspace.yaml",
                "yarn.lock",
            ],
        );
        if source.summary(&project_dir.join("package.json")).kind.is_empty() {
            evidence.push("缺少 package.json，归属不完整".to_string());
        }
        let nm = project_dir.join("node_modules");
        if exists_non_symlink_dir(source, &nm).is_some() {
            let mut extra = Vec::new();
            if source.summary(&project_dir.join("package.json")).kind.is_empty() {
                extra.push("未发现 package.json，无法确认依赖归属".to_string());
            }
            let git_state = node_modules_git_override
                .unwrap_or_else(|| node_modules_git_state(project_dir, cancel));
            match git_state {
                NodeModulesGitState::Tracked => extra.push(
                    "node_modules 包含 Git 跟踪文件，不能按可重建依赖清理".to_string(),
                ),
                NodeModulesGitState::Unknown => extra.push(
                    "无法确认 node_modules 的 Git 跟踪状态，保守保护".to_string(),
                ),
                NodeModulesGitState::NotRepo | NodeModulesGitState::Untracked => {}
            }
            if !has_any_file(
                source,
                project_dir,
                &[
                    "package-lock.json",
                    "npm-shrinkwrap.json",
                    "pnpm-lock.yaml",
                    "yarn.lock",
                ],
            ) {
                // package.json alone is still recoverable with `npm install`,
                // but record the weaker evidence and never default-select.
                evidence.push("未发现锁文件：重新安装的版本可能与当前不同".to_string());
            }
            let mut ev = evidence.clone();
            if !source.summary(&nm.join(".modules.yaml")).kind.is_empty() {
                ev.push("pnpm 链接布局（只删除链接与实际目录，不进入 Store）".to_string());
            }
            if !source.summary(&project_dir.join(".yarn")).kind.is_empty() {
                ev.push("存在 .yarn 目录；不触碰版本控制的缓存/PnP 文件".to_string());
                if !source.summary(&project_dir.join(".pnp.cjs")).kind.is_empty() {
                    extra.push("Yarn PnP 项目不自动清理 node_modules".to_string());
                }
            }
            let pkg_text =
                read_small_text(&project_dir.join("package.json"), 256 * 1024).unwrap_or_default();
            let is_workspace = pkg_text.contains("\"workspaces\"")
                || project_dir.join("pnpm-workspace.yaml").exists();
            if is_workspace {
                ev.push("Workspace 根依赖：清理后需在根目录重新安装".to_string());
            }
            let electron = pkg_text.contains("\"electron\"");
            if electron {
                ev.push("检测到 Electron 项目；签名证书与打包产物不在此清理范围".to_string());
            }
            let display = if is_workspace {
                "Workspace node_modules"
            } else if electron {
                "Electron node_modules"
            } else {
                "node_modules"
            };
            let risk = if is_workspace { "high" } else { "medium" };
            push(make_tree_asset(
                source,
                asset_id("node_modules", &display_path(&nm)),
                Some(project_id.to_string()),
                project_name.to_string(),
                root_str.clone(),
                if electron { "electron" } else { "node" },
                "node_modules",
                "project",
                display,
                std::slice::from_ref(&nm),
                policy,
                authorized_roots,
                false,
                true,
                true,
                risk,
                "需要重新安装依赖；可能访问网络并受离线/私有源影响",
                ev,
                now_ms,
                keep_days,
                extra,
                cancel,
            ));
        }

        for (rel, kind, label, risk) in [
            (".next/cache", "node_cache", "Next.js cache", "low"),
            (".nuxt/cache", "node_cache", "Nuxt cache", "low"),
            (".turbo", "node_cache", "Turborepo cache", "low"),
            (".vite", "node_cache", "Vite cache", "low"),
            (".parcel-cache", "node_cache", "Parcel cache", "low"),
        ] {
            let dir = project_dir.join(rel);
            if exists_non_symlink_dir(source, &dir).is_some() {
                push(make_tree_asset(
                    source,
                    asset_id(kind, &display_path(&dir)),
                    Some(project_id.to_string()),
                    project_name.to_string(),
                    root_str.clone(),
                    "node",
                    kind,
                    "project",
                    label,
                    &[dir],
                    policy,
                    authorized_roots,
                    true,
                    false,
                    false,
                    risk,
                    "工具重新构建时自动生成缓存；源代码与 dist/build 不在此范围",
                    vec![format!("项目级已知缓存目录 {}", rel)],
                    now_ms,
                    keep_days,
                    Vec::new(),
                    cancel,
                ));
            }
        }
    }

    let is_python = kinds.contains(&ProjectKind::Python)
        || !project_evidence(
            source,
            project_dir,
            &["pyproject.toml", "requirements.txt", "setup.py"],
        )
        .is_empty();
    if is_python {
        let recovery_markers = project_evidence(
            source,
            project_dir,
            &[
                "pyproject.toml",
                "requirements.txt",
                "uv.lock",
                "poetry.lock",
                "Pipfile.lock",
                "setup.py",
            ],
        );
        for name in [".venv", "venv"] {
            let dir = project_dir.join(name);
            if exists_non_symlink_dir(source, &dir).is_none() {
                continue;
            }
            let cfg = dir.join("pyvenv.cfg");
            let Some(cfg_text) = read_small_text(&cfg, 16 * 1024) else {
                push(make_tree_asset(
                    source,
                    asset_id("python_venv", &display_path(&dir)),
                    Some(project_id.to_string()),
                    project_name.to_string(),
                    root_str.clone(),
                    "python",
                    "python_venv",
                    "project",
                    "Python virtualenv",
                    &[dir],
                    policy,
                    authorized_roots,
                    false,
                    true,
                    true,
                    "high",
                    "无法确认虚拟环境",
                    vec!["缺少 pyvenv.cfg".to_string()],
                    now_ms,
                    keep_days,
                    vec!["缺少 pyvenv.cfg，不能确认是 Python 虚拟环境".to_string()],
                    cancel,
                ));
                continue;
            };
            let mut extra = Vec::new();
            let mut evidence = recovery_markers.clone();
            evidence.push(format!("{} 含 pyvenv.cfg", name));
            if !cfg_text.to_ascii_lowercase().contains("home") {
                extra.push("pyvenv.cfg 缺少 home 信息".to_string());
            }
            if !source.summary(&dir.join("conda-meta")).kind.is_empty() {
                extra.push("Conda 环境，不在虚拟环境清理范围".to_string());
            }
            if recovery_markers.is_empty() {
                extra.push(
                    "项目缺少依赖恢复依据（pyproject/requirements/lock），不默认清理".to_string(),
                );
            }
            // Editable installs reference source outside the virtualenv; source
            // stays untouched, but clarity in UI matters.
            if let Ok(entries) = source.list_dir(&dir.join("lib")) {
                'outer: for entry in entries {
                    let site = entry.path.join("site-packages");
                    if let Ok(sp) = source.list_dir(&site) {
                        for f in sp {
                            let fname = f.name;
                            if fname.starts_with("__editable__") || fname.ends_with(".pth") {
                                evidence.push(
                                    "检测到 editable/.pth 安装；重建环境后可能需要重新安装本地项目"
                                        .to_string(),
                                );
                                break 'outer;
                            }
                        }
                    }
                }
            }
            push(make_tree_asset(
                source,
                asset_id("python_venv", &display_path(&dir)),
                Some(project_id.to_string()),
                project_name.to_string(),
                root_str.clone(),
                "python",
                "python_venv",
                "project",
                if name == ".venv" {
                    "Python .venv"
                } else {
                    "Python venv"
                },
                &[dir],
                policy,
                authorized_roots,
                false,
                true,
                true,
                "high",
                "删除后需重新创建虚拟环境并安装依赖；恢复可能依赖网络",
                evidence,
                now_ms,
                keep_days,
                extra,
                cancel,
            ));
        }

        // Nested bytecode / tool caches, skipping dependency, agent, VCS and
        // build trees plus nested independent projects. All paths come from
        // the shared inventory marker index (no independent WalkDir).
        let mut found: Vec<(PathBuf, &'static str)> = Vec::new();
        let markers = source
            .find_markers(
                project_dir,
                &[
                    "__pycache__",
                    ".pytest_cache",
                    ".mypy_cache",
                    ".ruff_cache",
                ],
            )
            .unwrap_or_default();
        for hit in markers {
            if cancel.map(|f| f()).unwrap_or(false) {
                break;
            }
            if !hit.is_dir {
                continue;
            }
            let rel = match hit.path.strip_prefix(project_dir) {
                Ok(r) => r,
                Err(_) => continue,
            };
            if rel.components().count() > 8 {
                continue;
            }
            if policy.is_excluded(&hit.path) {
                continue;
            }
            if nested_projects
                .iter()
                .any(|n| hit.path == *n || hit.path.starts_with(n))
            {
                continue;
            }
            let mut forbidden = false;
            let parent_rel = rel.parent();
            if let Some(pr) = parent_rel {
                for comp in pr.components() {
                    let cname = comp.as_os_str().to_string_lossy();
                    if matches!(
                        cname.as_ref(),
                        ".git"
                            | "node_modules"
                            | "target"
                            | ".build"
                            | ".venv"
                            | "venv"
                            | ".next"
                            | ".nuxt"
                            | ".turbo"
                            | ".cache"
                    ) {
                        forbidden = true;
                        break;
                    }
                }
            }
            if forbidden {
                continue;
            }
            let name = hit.name.clone();
            if name == "__pycache__" {
                found.push((hit.path, "python_pycache"));
            } else if matches!(name.as_str(), ".pytest_cache" | ".mypy_cache" | ".ruff_cache") {
                let kind = match name.as_str() {
                    ".pytest_cache" => "python_pytest_cache",
                    ".mypy_cache" => "python_mypy_cache",
                    _ => "python_ruff_cache",
                };
                found.push((hit.path, kind));
            }
            if found.len() >= MAX_PROJECT_ASSETS {
                break;
            }
        }
        found.sort_by(|a, b| a.0.cmp(&b.0));
        for (dir, kind) in found {
            let (label, risk, rebuild, network) = match kind {
                "python_pycache" => ("__pycache__", "low", false, false),
                ".pytest_cache" => ("pytest cache", "low", false, false),
                _ => ("static analysis cache", "low", false, false),
            };
            let mut extra = Vec::new();
            if kind == "python_pycache" {
                extra = validate_pycache(source, &dir);
            }
            let rel_display = dir
                .strip_prefix(project_dir)
                .unwrap_or(&dir)
                .display()
                .to_string();
            push(make_tree_asset(
                source,
                asset_id("python_cache", &display_path(&dir)),
                Some(project_id.to_string()),
                project_name.to_string(),
                root_str.clone(),
                "python",
                "python_cache",
                "project",
                &format!("{} ({})", label, rel_display),
                &[dir],
                policy,
                authorized_roots,
                rebuild,
                false,
                network,
                risk,
                "Python 工具会自动重建缓存",
                vec![format!("项目内已知缓存目录 {}", rel_display)],
                now_ms,
                keep_days,
                extra,
                cancel,
            ));
        }
    }

    let is_swift =
        kinds.contains(&ProjectKind::Swift) || !source.summary(&project_dir.join("Package.swift")).kind.is_empty();
    if is_swift {
        let build = project_dir.join(".build");
        if exists_non_symlink_dir(source, &build).is_some() {
            let mut extra = Vec::new();
            if build.join("checkouts").exists() {
                extra.push("包含 SwiftPM checkouts 依赖，需保留；请使用 SwiftPM 管理".to_string());
            }
            if build.join("repositories").exists() {
                extra.push("包含 SwiftPM repositories 缓存，归属未验证".to_string());
            }
            push(make_tree_asset(
                source,
                asset_id("swift_build", &display_path(&build)),
                Some(project_id.to_string()),
                project_name.to_string(),
                root_str.clone(),
                "swift",
                "swift_build",
                "project",
                "SwiftPM .build",
                &[build],
                policy,
                authorized_roots,
                true,
                false,
                true,
                "high",
                "SwiftPM 需重新解析并构建依赖；有 checkouts 时不会开放清理",
                vec!["项目含 Package.swift 与 .build".to_string()],
                now_ms,
                keep_days,
                extra,
                cancel,
            ));
        }
    }

    out
}

fn dir_stats_or_zero(
    source: &dyn InventorySource,
    path: &Path,
    policy: &ProtectionPolicy,
) -> (u64, u64, u64) {
    if policy.is_excluded(path) {
        return (0, 0, 0);
    }
    let facts = source.summary(path);
    if facts.kind != "dir" || !facts.accessible {
        return (0, 0, 0);
    }
    (facts.allocated_bytes, facts.allocated_bytes, facts.files)
}

#[allow(clippy::too_many_arguments)]
fn push_global_info(
    source: &dyn InventorySource,
    infos: &mut Vec<GlobalCacheInfo>,
    id: &str,
    ecosystem: &str,
    name: &str,
    path: Option<&Path>,
    state: &str,
    tool_version: Option<&String>,
    action: &str,
    cleanable: bool,
    requires_network: bool,
    notes: Vec<String>,
    recovery: &str,
) {
    let path_str = path.map(display_path).unwrap_or_default();
    let exists = path
        .map(|p| source.summary(p).kind == "dir")
        .unwrap_or(false);
    let (allocated, reclaimable, files) = path
        .map(|p| dir_stats_or_zero(source, p, &ProtectionPolicy::default()))
        .unwrap_or((0, 0, 0));
    let mut final_state = state.to_string();
    if matches!(state, "available") && !exists {
        final_state = "unknown".to_string();
    }
    infos.push(GlobalCacheInfo {
        id: id.to_string(),
        ecosystem: ecosystem.to_string(),
        name: name.to_string(),
        path: path_str,
        exists,
        state: final_state,
        tool_version: tool_version.cloned(),
        allocated_bytes: allocated,
        reclaimable_bytes: if cleanable { reclaimable } else { 0 },
        files,
        cleanable: cleanable && exists,
        candidate_id: None,
        action: action.to_string(),
        requires_network,
        notes,
        recovery: recovery.to_string(),
    });
}

#[allow(clippy::too_many_arguments)]
fn global_asset(
    env: &GlobalCacheEnv,
    id: &str,
    ecosystem: &str,
    kind: &str,
    display_name: &str,
    path: &Path,
    snapshot: Option<TreeSnapshot>,
    action: &str,
    risk: &str,
    requires_network: bool,
    notes: Vec<String>,
    recovery: &str,
) -> AssetCandidate {
    let snap = snapshot.unwrap_or_else(|| TreeSnapshot {
        dev: 0,
        ino: 0,
        dir_mtime_ns: 0,
        entries: Vec::new(),
        allocated_bytes: 0,
        reclaimable_bytes: 0,
        shared_hardlink_bytes: 0,
        logical_bytes: 0,
        files: 0,
        symlinks: 0,
        newest_mtime_ms: 0,
    });
    AssetCandidate {
        id: id.to_string(),
        project_id: None,
        project_name: "Global cache".to_string(),
        root: display_path(&env.home),
        ecosystem: ecosystem.to_string(),
        kind: kind.to_string(),
        scope: "global".to_string(),
        display_name: display_name.to_string(),
        path: display_path(path),
        allocated_bytes: snap.allocated_bytes,
        reclaimable_bytes: snap.reclaimable_bytes,
        shared_hardlink_bytes: snap.shared_hardlink_bytes,
        logical_bytes: snap.logical_bytes,
        files: snap.files + snap.symlinks,
        newest_mtime_ms: (snap.newest_mtime_ms > 0).then_some(snap.newest_mtime_ms),
        targets: if action == "tree_delete" {
            vec![TreeTarget {
                path: display_path(path),
                snapshot: snap,
            }]
        } else {
            Vec::new()
        },
        cleanable: true,
        reasons: notes.clone(),
        default_selected: false,
        requires_rebuild: false,
        requires_reinstall: false,
        requires_network,
        risk: risk.to_string(),
        recovery: recovery.to_string(),
        evidence: vec!["全局缓存路径由受控探测解析".to_string()],
        lock: None,
        target_lock: None,
        locks: Vec::new(),
        cargo_version: None,
        manifest_path: None,
        workspace_root: None,
        target_dir: None,
        build_dir: None,
        command_action: (action != "tree_delete").then(|| action.to_string()),
        command_cache_path: (action != "tree_delete").then(|| display_path(path)),
        toolchain_pin: None,
        unit_roots: Vec::new(),
        units: Vec::new(),
        residual_unknown_bytes: 0,
        residual_unknown_files: 0,
        residual_protected_bytes: 0,
        residual_protected_files: 0,
    }
}

/// Probe global caches. No deletion happens here. Only allow-listed official
/// maintenance commands and Electron download caches become cleanable assets.
pub fn scan_global_caches(
    env: &GlobalCacheEnv,
    policy: &ProtectionPolicy,
    keep_days: u32,
    now_ms: i64,
) -> (Vec<GlobalCacheInfo>, Vec<AssetCandidate>) {
    scan_global_caches_cancellable(env, policy, keep_days, now_ms, &|| false)
}

pub fn scan_global_caches_cancellable(
    env: &GlobalCacheEnv,
    policy: &ProtectionPolicy,
    keep_days: u32,
    now_ms: i64,
    cancel: &dyn Fn() -> bool,
) -> (Vec<GlobalCacheInfo>, Vec<AssetCandidate>) {
    let source = FsInventorySource;
    scan_global_caches_with_source(env, policy, keep_days, now_ms, cancel, &source)
}

pub fn scan_global_caches_with_source(
    env: &GlobalCacheEnv,
    policy: &ProtectionPolicy,
    keep_days: u32,
    now_ms: i64,
    cancel: &dyn Fn() -> bool,
    source: &dyn InventorySource,
) -> (Vec<GlobalCacheInfo>, Vec<AssetCandidate>) {
    if cancel() {
        return (Vec::new(), Vec::new());
    }
    let mut infos: Vec<GlobalCacheInfo> = Vec::new();
    let mut assets: Vec<AssetCandidate> = Vec::new();
    let allowed_trees = allowlisted_global_tree_paths(env);

    // Cargo registry / git caches are read-only: private registries, git
    // dependencies and offline development make automatic deletion unsafe.
    if let Some(cargo_home) = &env.cargo_home {
        for (rel, label) in [
            ("registry/cache", "Cargo registry cache"),
            ("registry/src", "Cargo registry source"),
            ("git/db", "Cargo git database"),
            ("git/checkouts", "Cargo git checkouts"),
        ] {
            let p = cargo_home.join(rel);
            push_global_info(
                source,
                &mut infos,
                &format!("gc:cargo:{rel}"),
                "rust",
                label,
                Some(&p),
                if env.cargo_version.is_some() {
                    "available"
                } else {
                    "tool_missing"
                },
                env.cargo_version.as_ref(),
                "read_only",
                false,
                false,
                vec!["可能包含私有 Registry / 私有 Git 依赖，离线与恢复影响未隔离验证".to_string()],
                "保留；不直接清空 ~/.cargo，不删除 Cargo 配置、凭据或工具链",
            );
        }
    }

    // npm content-addressable cache: stats only (force full clean is forbidden).
    if let Some(npm_root) = &env.npm_cache {
        let p = npm_root.join("_cacache");
        push_global_info(
            source,
            &mut infos,
            "gc:npm:_cacache",
            "npm",
            "npm content cache",
            Some(&p),
            if env.npm_version.is_some() {
                "available"
            } else {
                "tool_missing"
            },
            env.npm_version.as_ref(),
            "read_only",
            false,
            true,
            vec!["本版本不使用强制全量清理；离线安装会受影响".to_string()],
            "保留；可通过 npm 官方缓存校验/维护命令处理",
        );
    }

    // pnpm content-addressable store: official `pnpm store prune`.
    if let Some(store) = &env.pnpm_store {
        if env.pnpm_version.is_some()
            && source.summary(store).kind == "dir"
            && cache_path_allowed("pnpm_store_prune", store, &env.home)
            && policy.is_protected(store).is_none()
            && !policy.is_excluded(store)
        {
            let canon = fs::canonicalize(store).unwrap_or_else(|_| store.clone());
            let id = format!("gc:pnpm:store:{}", fnv(display_path(&canon).as_bytes()));
            let facts = source.summary(&canon);
            if cancel() {
                return (Vec::new(), Vec::new());
            }
            let asset = global_asset(
                env,
                &id,
                "pnpm",
                "global_pnpm",
                "pnpm store (unreferenced packages)",
                &canon,
                None,
                "pnpm_store_prune",
                "medium",
                true,
                vec!["仅执行官方 store prune（删除无用包）；不会删除项目依赖目录".to_string()],
                "被 prune 的包在离线安装时需重新下载",
            );
            // Recompute display stats (command assets have no tree snapshot).
            let mut asset = asset;
            asset.allocated_bytes = facts.allocated_bytes;
            asset.reclaimable_bytes = facts.allocated_bytes;
            asset.files = facts.files;
            assets.push(asset.clone());
            infos.push(GlobalCacheInfo {
                id: id.clone(),
                ecosystem: "pnpm".to_string(),
                name: "pnpm Store".to_string(),
                path: display_path(&canon),
                exists: true,
                state: "available".to_string(),
                tool_version: env.pnpm_version.clone(),
                allocated_bytes: facts.allocated_bytes,
                reclaimable_bytes: facts.allocated_bytes,
                files: facts.files,
                cleanable: true,
                candidate_id: Some(asset.id),
                action: "official_command".to_string(),
                requires_network: true,
                notes: vec!["官方 prune 只移除未被引用内容；估算值为整个 Store 上界".to_string()],
                recovery: "离线安装可能需要重新下载依赖".to_string(),
            });
        } else {
            push_global_info(
                source,
                &mut infos,
                "gc:pnpm:store",
                "pnpm",
                "pnpm Store",
                Some(store),
                if env.pnpm_version.is_some() {
                    "unknown"
                } else {
                    "tool_missing"
                },
                env.pnpm_version.as_ref(),
                "read_only",
                false,
                true,
                vec!["Store 路径不存在或 pnpm 不可用".to_string()],
                "保留",
            );
        }
    } else {
        push_global_info(
            source,
            &mut infos,
            "gc:pnpm:store",
            "pnpm",
            "pnpm Store",
            None,
            if env.pnpm_version.is_some() {
                "unknown"
            } else {
                "tool_missing"
            },
            env.pnpm_version.as_ref(),
            "read_only",
            false,
            true,
            vec!["无法确认 pnpm Store 路径".to_string()],
            "保留",
        );
    }

    // Other pnpm store generations under the same store root are version-pinned
    // by project packageManager settings; show them read-only rather than
    // silently ignoring or auto-pruning them.
    if let Some(active_store) = &env.pnpm_store {
        if let Some(store_root) = active_store.parent() {
            let active_canon =
                fs::canonicalize(active_store).unwrap_or_else(|_| active_store.clone());
            if let Ok(entries) = source.list_dir(store_root) {
                let mut siblings: Vec<PathBuf> = entries
                    .into_iter()
                    .filter(|e| e.is_dir())
                    .map(|e| e.path)
                    .filter(|p| p != active_store && p != &active_canon)
                    .collect();
                siblings.sort();
                for dir in siblings {
                    let label = dir
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_default();
                    let canon = fs::canonicalize(&dir).unwrap_or(dir);
                    let facts = source.summary(&canon);
                    if cancel() {
                        return (Vec::new(), Vec::new());
                    }
                    let id = format!(
                        "gc:pnpm:store-sibling:{}",
                        fnv(display_path(&canon).as_bytes())
                    );
                    infos.push(GlobalCacheInfo {
                        id,
                        ecosystem: "pnpm".to_string(),
                        name: format!("pnpm Store ({label})"),
                        path: display_path(&canon),
                        exists: true,
                        state: "unsupported".to_string(),
                        tool_version: None,
                        allocated_bytes: facts.allocated_bytes,
                        reclaimable_bytes: 0,
                        files: facts.files,
                        cleanable: false,
                        candidate_id: None,
                        action: "read_only".to_string(),
                        requires_network: true,
                        notes: vec![
                            "当前默认 pnpm 解析到其他 Store 版本；此目录可能被项目 packageManager 使用，仅只读统计".to_string(),
                        ],
                        recovery: "保留；如需维护请使用对应版本 pnpm 官方命令".to_string(),
                    });
                }
            }
        }
    }

    // Yarn caches: global stats only (Berry project cache may be tracked).
    if let Some(yarn) = &env.yarn_cache {
        push_global_info(
            source,
            &mut infos,
            "gc:yarn:cache",
            "yarn",
            "Yarn global cache",
            Some(yarn),
            if env.yarn_version.is_some() {
                "available"
            } else {
                "tool_missing"
            },
            env.yarn_version.as_ref(),
            "read_only",
            false,
            true,
            vec!["Yarn Berry 项目内缓存可能受版本控制，不自动删除".to_string()],
            "保留；按项目磁盘分析处理",
        );
    } else {
        push_global_info(
            source,
            &mut infos,
            "gc:yarn:cache",
            "yarn",
            "Yarn global cache",
            None,
            if env.yarn_version.is_some() {
                "unknown"
            } else {
                "tool_missing"
            },
            env.yarn_version.as_ref(),
            "read_only",
            false,
            true,
            vec!["未检测到 Yarn 或缓存目录".to_string()],
            "保留",
        );
    }

    // Go build cache: official `go clean -cache`, isolated by GOCACHE in tests.
    if let Some(go_build) = &env.go_cache {
        if env.go_version.is_some()
            && source.summary(go_build).kind == "dir"
            && cache_path_allowed("go_clean_cache", go_build, &env.home)
            && policy.is_protected(go_build).is_none()
            && !policy.is_excluded(go_build)
        {
            let canon = fs::canonicalize(go_build).unwrap_or_else(|_| go_build.clone());
            let id = format!("gc:go:build:{}", fnv(display_path(&canon).as_bytes()));
            let facts = source.summary(&canon);
            if cancel() {
                return (Vec::new(), Vec::new());
            }
            let mut asset = global_asset(
                env,
                &id,
                "go",
                "global_go_build",
                "Go Build Cache",
                &canon,
                None,
                "go_clean_cache",
                "low",
                false,
                vec!["官方 go clean -cache；仅编译/测试缓存，不涉及源码与模块缓存".to_string()],
                "下一次 go build/test 需要重新编译，自动恢复",
            );
            asset.allocated_bytes = facts.allocated_bytes;
            asset.reclaimable_bytes = facts.allocated_bytes;
            asset.files = facts.files;
            assets.push(asset.clone());
            infos.push(GlobalCacheInfo {
                id,
                ecosystem: "go".to_string(),
                name: "Go Build Cache".to_string(),
                path: display_path(&canon),
                exists: true,
                state: "available".to_string(),
                tool_version: env.go_version.clone(),
                allocated_bytes: facts.allocated_bytes,
                reclaimable_bytes: facts.allocated_bytes,
                files: facts.files,
                cleanable: true,
                candidate_id: Some(asset.id),
                action: "official_command".to_string(),
                requires_network: false,
                notes: vec!["不会清理 GOMODCACHE、GOPATH/bin 或项目 vendor".to_string()],
                recovery: "重新构建时自动生成".to_string(),
            });
        } else {
            push_global_info(
                source,
                &mut infos,
                "gc:go:build",
                "go",
                "Go Build Cache",
                Some(go_build),
                if env.go_version.is_some() {
                    "unknown"
                } else {
                    "tool_missing"
                },
                env.go_version.as_ref(),
                "read_only",
                false,
                false,
                vec!["Go 不可用或 GOCACHE 目录不存在".to_string()],
                "保留",
            );
        }
    } else {
        push_global_info(
            source,
            &mut infos,
            "gc:go:build",
            "go",
            "Go Build Cache",
            None,
            if env.go_version.is_some() {
                "unknown"
            } else {
                "tool_missing"
            },
            env.go_version.as_ref(),
            "read_only",
            false,
            false,
            vec!["无法解析 GOCACHE".to_string()],
            "保留",
        );
    }

    // Go module cache is read-only: private modules + offline/dev safety.
    if let Some(go_mod) = &env.go_mod_cache {
        push_global_info(
            source,
            &mut infos,
            "gc:go:modcache",
            "go",
            "Go Module Cache",
            Some(go_mod),
            if env.go_version.is_some() {
                "available"
            } else {
                "tool_missing"
            },
            env.go_version.as_ref(),
            "read_only",
            false,
            true,
            vec!["含第三方与私有模块；清理后需重新下载，禁止自动清理".to_string()],
            "保留；不执行 go clean -modcache",
        );
    }

    // pip cache: official `pip cache purge` when pip and path are verified.
    if let Some(pip) = &env.pip_cache {
        if env.pip_version.is_some()
            && source.summary(pip).kind == "dir"
            && cache_path_allowed("pip_cache_purge", pip, &env.home)
            && policy.is_protected(pip).is_none()
            && !policy.is_excluded(pip)
        {
            let canon = fs::canonicalize(pip).unwrap_or_else(|_| pip.clone());
            let id = format!("gc:pip:cache:{}", fnv(display_path(&canon).as_bytes()));
            let facts = source.summary(&canon);
            if cancel() {
                return (Vec::new(), Vec::new());
            }
            let mut asset = global_asset(
                env,
                &id,
                "pip",
                "global_pip",
                "pip cache",
                &canon,
                None,
                "pip_cache_purge",
                "low",
                true,
                vec!["官方 pip cache purge；仅 wheel/http 缓存，不涉及虚拟环境".to_string()],
                "离线安装需重新下载 wheel",
            );
            asset.allocated_bytes = facts.allocated_bytes;
            asset.reclaimable_bytes = facts.allocated_bytes;
            asset.files = facts.files;
            assets.push(asset.clone());
            infos.push(GlobalCacheInfo {
                id: id.clone(),
                ecosystem: "pip".to_string(),
                name: "pip Cache".to_string(),
                path: display_path(&canon),
                exists: true,
                state: "available".to_string(),
                tool_version: env.pip_version.clone(),
                allocated_bytes: facts.allocated_bytes,
                reclaimable_bytes: facts.allocated_bytes,
                files: facts.files,
                cleanable: true,
                candidate_id: Some(asset.id),
                action: "official_command".to_string(),
                requires_network: true,
                notes: vec!["不触碰虚拟环境、系统 Python 与项目源码".to_string()],
                recovery: "pip 会按需重新下载".to_string(),
            });
        } else {
            push_global_info(
                source,
                &mut infos,
                "gc:pip:cache",
                "pip",
                "pip Cache",
                Some(pip),
                if env.pip_version.is_some() {
                    "unknown"
                } else {
                    "tool_missing"
                },
                env.pip_version.as_ref(),
                "read_only",
                false,
                true,
                vec!["pip 不可用或缓存目录不存在".to_string()],
                "保留",
            );
        }
    }

    if let Some(uv_cache) = &env.uv_cache {
        push_global_info(
            source,
            &mut infos,
            "gc:uv:cache",
            "uv",
            "uv Cache",
            Some(uv_cache),
            if env.uv_version.is_some() {
                "available"
            } else {
                "tool_missing"
            },
            env.uv_version.as_ref(),
            "read_only",
            false,
            true,
            vec!["当前环境未启用自动清理，保留离线可恢复性".to_string()],
            "保留；可通过 uv 官方缓存命令人工维护",
        );
    }

    // Electron download caches: exact tree snapshot deletion, allow-listed.
    for (path_opt, label, idpart) in [
        (&env.electron_cache, "Electron download cache", "electron"),
        (
            &env.electron_builder_cache,
            "electron-builder cache",
            "electron-builder",
        ),
    ] {
        if let Some(path) = path_opt {
            if source.summary(path).kind != "dir" {
                continue;
            }
            let canon = fs::canonicalize(path).unwrap_or_else(|_| path.clone());
            if allowed_trees.contains(&canon) && source.summary(&canon).kind == "dir" {
                if let Ok(snap) = source.asset_tree(&canon, Some(cancel)) {
                    let hit = path_is_protected_in_tree(&canon, &snap, policy, false);
                    let mut blocked = Vec::new();
                    if let Some(reason) = hit {
                        blocked.push(format!("包含受保护内容：{reason}"));
                    }
                    // Protect signing artifacts if present inside cache.
                    for protected_name in
                        ["cert.pem", "key.pem", "osx-sign", "electron-builder.yml"]
                    {
                        if !source.summary(&canon.join(protected_name)).kind.is_empty() {
                            blocked.push(format!("检测到 {}，保留整个缓存目录", protected_name));
                        }
                    }
                    let id = format!(
                        "gc:electron:{}:{}",
                        idpart,
                        fnv(display_path(&canon).as_bytes())
                    );
                    let mut asset = global_asset(
                        env,
                        &id,
                        "electron",
                        "electron_cache",
                        label,
                        &canon,
                        Some(snap.clone()),
                        "tree_delete",
                        "medium",
                        true,
                        vec!["仅下载缓存；不触碰签名证书、安装包和正式应用".to_string()],
                        "重新打包 Electron 项目时会重新下载",
                    );
                    if !blocked.is_empty() {
                        asset.cleanable = false;
                        asset.reasons.extend(blocked.clone());
                    }
                    let _ = keep_days;
                    let _ = now_ms;
                    let cleanable = asset.cleanable;
                    assets.push(asset.clone());
                    infos.push(GlobalCacheInfo {
                        id,
                        ecosystem: "electron".to_string(),
                        name: label.to_string(),
                        path: display_path(&canon),
                        exists: true,
                        state: "available".to_string(),
                        tool_version: None,
                        allocated_bytes: snap.allocated_bytes,
                        reclaimable_bytes: if cleanable { snap.reclaimable_bytes } else { 0 },
                        files: snap.files + snap.symlinks,
                        cleanable,
                        candidate_id: if cleanable { Some(asset.id) } else { None },
                        action: "tree_delete".to_string(),
                        requires_network: true,
                        notes: if blocked.is_empty() {
                            vec!["仅删除下载缓存目录本身，不触碰项目 node_modules 与打包输出"
                                .to_string()]
                        } else {
                            blocked
                        },
                        recovery: "需要联网重新下载 Electron 二进制".to_string(),
                    });
                }
            }
        }
    }

    // Xcode DerivedData: read-only per-project stats; Archive/Profiles/Keychain
    // are out of scope and never listed as cleanable.
    if let Some(dd) = &env.xcode_derived_data {
        if let Ok(entries) = source.list_dir(dd) {
            let mut dirs: Vec<PathBuf> = entries
                .into_iter()
                .filter(|e| e.is_dir())
                .map(|e| e.path)
                .collect();
            dirs.sort();
            for dir in dirs {
                let name = dir
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default();
                let (alloc, _, files) = dir_stats_or_zero(source, &dir, &ProtectionPolicy::default());
                let id = format!("gc:xcode:{}", fnv(display_path(&dir).as_bytes()));
                infos.push(GlobalCacheInfo {
                    id,
                    ecosystem: "xcode".to_string(),
                    name: format!("DerivedData · {}", name),
                    path: display_path(&dir),
                    exists: true,
                    state: "unsupported".to_string(),
                    tool_version: None,
                    allocated_bytes: alloc,
                    reclaimable_bytes: 0,
                    files,
                    cleanable: false,
                    candidate_id: None,
                    action: "read_only".to_string(),
                    requires_network: false,
                    notes: vec![
                        "Xcode 正在使用/索引状态与项目关联未能可靠确认；本轮只读".to_string()
                    ],
                    recovery: "重新编译生成，但可能耗时较长".to_string(),
                });
            }
        }
    }

    // Official-command global assets must also honor user protection and
    // exclusion rules on their resolved cache path.
    for asset in assets.iter_mut() {
        if asset.command_action.is_some() {
            if let Some(p) = &asset.command_cache_path {
                let hit = policy
                    .is_protected(Path::new(p))
                    .map(|r| format!("命中保护规则：{r}"))
                    .or_else(|| {
                        policy
                            .is_excluded(Path::new(p))
                            .then(|| "路径已被排除".to_string())
                    });
                if let Some(reason) = hit {
                    asset.cleanable = false;
                    asset.reclaimable_bytes = 0;
                    asset.reasons.push(reason);
                }
            }
        }
    }
    for info in infos.iter_mut() {
        if let Some(cid) = &info.candidate_id {
            if let Some(asset) = assets.iter().find(|a| &a.id == cid) {
                if !asset.cleanable {
                    info.cleanable = false;
                    info.candidate_id = None;
                    info.reclaimable_bytes = 0;
                }
            }
        }
        if info.candidate_id.is_none() && info.action == "official_command" {
            info.cleanable = false;
            info.reclaimable_bytes = 0;
        }
    }

    if cancel() {
        return (Vec::new(), Vec::new());
    }
    (infos, assets)
}

/// Validate live command actions against paths resolved just before execute.
pub fn validate_command_path(
    action: &str,
    planned_cache_path: &str,
    live: &GlobalCacheEnv,
) -> Result<(), String> {
    let expected = match action {
        "go_clean_cache" => live.go_cache.as_ref(),
        "pnpm_store_prune" => live.pnpm_store.as_ref(),
        "pip_cache_purge" => live.pip_cache.as_ref(),
        _ => return Err("不支持的命令动作".to_string()),
    };
    let Some(expected) = expected else {
        return Err("当前环境无法解析缓存路径".to_string());
    };
    let canon = fs::canonicalize(expected).unwrap_or_else(|_| expected.clone());
    if display_path(&canon) != planned_cache_path {
        return Err("工具缓存路径已变化，请重新扫描".to_string());
    }
    if !canon.is_dir() {
        return Err("缓存目录不存在".to_string());
    }
    if !cache_path_allowed(action, &canon, &live.home) {
        return Err("缓存目录不在允许的官方缓存路径范围内".to_string());
    }
    Ok(())
}

/// Revalidate an AssetCandidate right before plan creation/execution.
pub fn revalidate_asset_tree(
    candidate: &AssetCandidate,
    policy: &ProtectionPolicy,
    authorized_roots: &[PathBuf],
    allowed_global_trees: &[PathBuf],
) -> Result<(), (String, String)> {
    if candidate.scope == "global" && candidate.command_action.is_some() {
        if let Some(p) = &candidate.command_cache_path {
            let path = Path::new(p);
            if let Some(reason) = policy.is_protected(path) {
                return Err(("PROTECTED".to_string(), format!("命中保护规则：{reason}")));
            }
            if policy.is_excluded(path) {
                return Err(("PROTECTED".to_string(), "路径已被排除".to_string()));
            }
        }
        return Ok(());
    }
    if candidate.targets.is_empty() {
        return Err(("DIR_CHANGED".to_string(), "清理目标为空".to_string()));
    }
    for target in &candidate.targets {
        let path = Path::new(&target.path);
        if candidate.scope == "global" {
            if !is_real_dir(path) {
                return Err((
                    "PATH_NOT_ALLOWED".to_string(),
                    "全局缓存路径不在允许的清洁白名单内".to_string(),
                ));
            }
            let canon = fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
            if !allowed_global_trees.iter().any(|a| a == &canon) {
                return Err((
                    "PATH_NOT_ALLOWED".to_string(),
                    "全局缓存路径不在允许的清洁白名单内".to_string(),
                ));
            }
        } else if !path_within_roots(path, authorized_roots) {
            return Err((
                "PATH_NOT_ALLOWED".to_string(),
                "目标已不在授权扫描范围内".to_string(),
            ));
        }
        if let Some(reason) = policy.is_protected(path) {
            return Err(("PROTECTED".to_string(), format!("命中保护规则：{reason}")));
        }
        if policy.is_excluded(path) {
            return Err(("PROTECTED".to_string(), "路径已被排除".to_string()));
        }
        match tree_snapshot(path) {
            Ok(current) => {
                if !tree_snapshots_match(&current, &target.snapshot) {
                    return Err((
                        "DIR_CHANGED".to_string(),
                        "目标内容已变化，需要重新扫描".to_string(),
                    ));
                }
                if let Some(hit) = path_is_protected_in_tree(
                    path,
                    &current,
                    policy,
                    candidate.kind == "python_venv",
                ) {
                    return Err(("PROTECTED".to_string(), format!("包含受保护内容：{hit}")));
                }
            }
            Err(e) => {
                return Err((
                    "DIR_CHANGED".to_string(),
                    format!("目标结构已变化：{}", e.message),
                ));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn git(dir: &Path, args: &[&str]) {
        let out = Command::new("/usr/bin/git")
            .args(args)
            .current_dir(dir)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {:?} failed: {}",
            args,
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn git_ls_files_events(repo: &Path) -> usize {
        let repo_id = crate::proc::anonymous_id("repo", &repo.to_string_lossy());
        crate::proc::process_records_snapshot()
            .into_iter()
            .filter(|r| r.reason == "git_ls_files" && r.repository_id.as_deref() == Some(&repo_id))
            .count()
    }

    #[test]
    fn node_modules_git_tracking_cache_reuses_until_index_changes() {
        let tmp = tempfile::tempdir().unwrap();
        let root = fs::canonicalize(tmp.path()).unwrap();
        let repo = root.join("repo");
        fs::create_dir_all(repo.join("pkg/node_modules/dep")).unwrap();
        fs::write(repo.join("pkg/package.json"), "{}").unwrap();
        fs::write(repo.join("pkg/node_modules/dep/index.js"), "x").unwrap();
        fs::write(repo.join("README.md"), "a").unwrap();
        git(&repo, &["init", "-q", "-b", "main"]);
        git(&repo, &["config", "user.email", "t@example.invalid"]);
        git(&repo, &["config", "user.name", "T"]);
        git(&repo, &["add", "README.md", "pkg/package.json"]);
        git(&repo, &["commit", "-q", "-m", "init"]);

        let projects = vec![repo.join("pkg")];
        let first = node_modules_git_states_for_projects(&projects, None);
        assert_eq!(
            first.get(&projects[0]),
            Some(&NodeModulesGitState::Untracked)
        );
        let before = git_ls_files_events(&repo);
        assert_eq!(before, 1, "first call must run git ls-files once");

        let second = node_modules_git_states_for_projects(&projects, None);
        assert_eq!(
            second.get(&projects[0]),
            Some(&NodeModulesGitState::Untracked)
        );
        assert_eq!(
            git_ls_files_events(&repo),
            before,
            "unchanged repository index must reuse cached git ls-files"
        );

        // Source-only working-tree edits do not change the index.
        fs::write(repo.join("pkg/src.js"), "changed").unwrap();
        let third = node_modules_git_states_for_projects(&projects, None);
        assert_eq!(
            third.get(&projects[0]),
            Some(&NodeModulesGitState::Untracked)
        );
        assert_eq!(git_ls_files_events(&repo), before);

        // Staging a new tracked file changes the index and must re-run.
        git(&repo, &["add", "pkg/src.js"]);
        let fourth = node_modules_git_states_for_projects(&projects, None);
        assert_eq!(
            fourth.get(&projects[0]),
            Some(&NodeModulesGitState::Untracked)
        );
        assert_eq!(git_ls_files_events(&repo), before + 1);

        // Tracking node_modules itself flips the result on the next index change.
        git(&repo, &["add", "pkg/node_modules/dep/index.js"]);
        let fifth = node_modules_git_states_for_projects(&projects, None);
        assert_eq!(
            fifth.get(&projects[0]),
            Some(&NodeModulesGitState::Tracked)
        );
    }
}
