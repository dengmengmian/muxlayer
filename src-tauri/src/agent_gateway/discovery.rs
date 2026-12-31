//! Shared CLI candidate discovery + bounded version probes for the Agent Gateway.
//!
//! GUI-launched apps do not inherit the user's shell PATH (macOS gives them a
//! minimal launchd PATH). We therefore keep the documented priority
//! (explicit path -> environment override -> PATH) and append common install
//! locations (user-local bins, package managers, version managers).
//! This module never executes a login shell, never scans the whole disk/home,
//! and never installs or downloads anything. Candidates are only path strings.
use super::manifest::DiscoveryRules;
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::time::Duration;

fn file_sha256(path: &Path) -> Option<String> {
    super::workspace::sha256_file(path).ok()
}

pub const PROBE_OUTPUT_LIMIT: usize = 64 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default, specta::Type)]
#[serde(rename_all = "snake_case")]
pub enum DiscoveryStatus {
    #[default]
    Unknown,
    NotInstalled,
    Discovered,
    Unverified,
    Available,
    Degraded,
    AuthRequired,
    MissingDependency,
    UnsupportedVersion,
    UnsupportedPlatform,
    Disabled,
    Untrusted,
    Removed,
}

impl DiscoveryStatus {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Unknown => "unknown",
            Self::NotInstalled => "not_installed",
            Self::Discovered => "discovered",
            Self::Unverified => "unverified",
            Self::Available => "available",
            Self::Degraded => "degraded",
            Self::AuthRequired => "auth_required",
            Self::MissingDependency => "missing_dependency",
            Self::UnsupportedVersion => "unsupported_version",
            Self::UnsupportedPlatform => "unsupported_platform",
            Self::Disabled => "disabled",
            Self::Untrusted => "untrusted",
            Self::Removed => "removed",
        }
    }
    pub fn is_usable(self) -> bool {
        matches!(self, Self::Available | Self::Degraded | Self::AuthRequired)
    }
    pub fn parse(raw: &str) -> Self {
        match raw {
            "unknown" => Self::Unknown,
            "not_installed" => Self::NotInstalled,
            "discovered" => Self::Discovered,
            "unverified" => Self::Unverified,
            "available" => Self::Available,
            "degraded" => Self::Degraded,
            "auth_required" => Self::AuthRequired,
            "missing_dependency" => Self::MissingDependency,
            "unsupported_version" => Self::UnsupportedVersion,
            "unsupported_platform" => Self::UnsupportedPlatform,
            "disabled" => Self::Disabled,
            "untrusted" => Self::Untrusted,
            "removed" => Self::Removed,
            _ => Self::Unknown,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct DiscoveryResult {
    pub status: DiscoveryStatus,
    pub executable: Option<PathBuf>,
    pub realpath: Option<PathBuf>,
    pub version: Option<String>,
    /// explicit | env | path | common
    pub source: Option<String>,
    pub error: Option<String>,
    /// 发现时对可执行文件真实内容计算的 SHA-256；执行前再次校验，防止
    /// 同一路径的二进制/符号链接目标被替换后继续沿用旧授权。
    pub executable_sha256: Option<String>,
}

impl DiscoveryResult {
    pub fn not_installed(message: impl Into<String>) -> Self {
        Self {
            status: DiscoveryStatus::NotInstalled,
            error: Some(message.into()),
            ..Self::default()
        }
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os("HOME")
        .filter(|value| !value.is_empty())
        .or_else(|| std::env::var_os("USERPROFILE").filter(|value| !value.is_empty()))
        .map(PathBuf::from)
}

fn common_dirs() -> Vec<PathBuf> {
    let mut dirs = vec![
        PathBuf::from("/opt/homebrew/bin"),
        PathBuf::from("/usr/local/bin"),
        PathBuf::from("/usr/bin"),
        PathBuf::from("/bin"),
        PathBuf::from("/usr/sbin"),
        PathBuf::from("/sbin"),
    ];
    if let Some(home) = home_dir() {
        dirs.extend([
            home.join(".local/bin"),
            home.join("bin"),
            home.join(".cargo/bin"),
            home.join(".bun/bin"),
            home.join(".npm-global/bin"),
            home.join("Library/pnpm"),
            home.join(".local/share/pnpm"),
            home.join(".pnpm/bin"),
            home.join(".volta/bin"),
            home.join(".asdf/shims"),
            home.join(".local/share/uv/tools"),
            home.join(".local/pipx/bin"),
            home.join(".pyenv/shims"),
            home.join(".mise/shims"),
            home.join(".local/share/mise/shims"),
            home.join(".kimi-code/bin"),
            home.join(".nvm/versions/node"),
            home.join(".grok/bin"),
        ]);
        // Node version managers keep CLI wrappers in versioned bin directories.
        let nvm = home.join(".nvm/versions/node");
        if let Ok(entries) = std::fs::read_dir(&nvm) {
            let mut versions: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path().join("bin"))
                .filter(|path| path.is_dir())
                .collect();
            versions.sort();
            versions.reverse();
            dirs.extend(versions);
        }
        // uv tools live one directory deeper: ~/.local/share/uv/tools/<name>/bin.
        let uv_tools = home.join(".local/share/uv/tools");
        if let Ok(entries) = std::fs::read_dir(&uv_tools) {
            let mut bins: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path().join("bin"))
                .filter(|path| path.is_dir())
                .collect();
            bins.sort();
            dirs.extend(bins);
        }
    }
    #[cfg(windows)]
    {
        for key in ["LOCALAPPDATA", "APPDATA", "USERPROFILE"] {
            if let Some(base) = std::env::var_os(key).map(PathBuf::from) {
                dirs.extend([
                    base.join("npm"),
                    base.join("pnpm"),
                    base.join("Programs"),
                    base.join("bin"),
                ]);
            }
        }
        if let Some(base) = std::env::var_os("ProgramFiles").map(PathBuf::from) {
            dirs.push(base);
        }
    }
    dirs
}

/// Candidate paths in deterministic priority order. `explicit` wins outright:
/// a manually configured path must not silently fall back to an auto-detected
/// binary. Environment overrides and PATH come before common install locations.
pub(crate) fn candidate_paths(
    explicit: Option<&Path>,
    env_key: Option<&str>,
    binary: &str,
) -> Vec<PathBuf> {
    if let Some(path) = explicit {
        return vec![path.to_path_buf()];
    }
    let mut candidates = Vec::new();
    if let Some(key) = env_key {
        if let Some(value) = std::env::var_os(key).filter(|value| !value.is_empty()) {
            candidates.push(PathBuf::from(value));
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            candidates.push(dir.join(binary));
        }
    }
    for dir in common_dirs() {
        candidates.push(dir.join(binary));
    }
    let mut seen = HashSet::new();
    candidates.retain(|path| seen.insert(path.clone()));
    candidates
}

/// 带来源标记的候选列表（与 `candidate_paths` 同序）。
fn candidate_paths_with_source(
    explicit: Option<&Path>,
    env_key: Option<&str>,
    binary: &str,
) -> Vec<(PathBuf, &'static str)> {
    if let Some(path) = explicit {
        return vec![(path.to_path_buf(), "explicit")];
    }
    let mut candidates = Vec::new();
    if let Some(key) = env_key {
        if let Some(value) = std::env::var_os(key).filter(|value| !value.is_empty()) {
            return vec![(PathBuf::from(value), "env")];
        }
    }
    if let Some(path) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path) {
            candidates.push((dir.join(binary), "path"));
        }
    }
    for dir in common_dirs() {
        candidates.push((dir.join(binary), "common"));
    }
    let mut seen = HashSet::new();
    candidates.retain(|(path, _)| seen.insert(path.clone()));
    candidates
}

/// True for paths that point inside a macOS app bundle. The adapters reject
/// these because the bundled helper is not the public CLI.
pub(crate) fn is_app_bundle(path: &Path) -> bool {
    path.to_string_lossy().contains(".app/Contents/")
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// 受控子进程探测：固定参数、有限超时、输出上限、非交互、失败隔离。
/// 不经过 shell；stdin 固定 /dev/null。
pub(crate) async fn probe_output(
    program: &Path,
    args: &[String],
    timeout: Duration,
    limit: usize,
) -> Result<(bool, String), String> {
    use tokio::io::AsyncReadExt;
    use tokio::process::Command;
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // 探测只需要执行版本命令所需的最小环境；不继承 MuxLayer 进程中的
    // 任何业务凭据或其他 Agent 配置（PATH/HOME/TMPDIR/语言等）。
    command.env_clear();
    for key in [
        "PATH",
        "HOME",
        "TMPDIR",
        "TEMP",
        "TMP",
        "LANG",
        "LC_ALL",
        "LC_CTYPE",
        "SHELL",
        "USER",
        "LOGNAME",
        "SystemRoot",
        "WINDIR",
    ] {
        if let Some(value) = std::env::var_os(key) {
            command.env(key, value);
        }
    }
    let mut child = command
        .spawn()
        .map_err(|e| format!("cannot execute {}: {e}", program.display()))?;
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let work = async {
        let read_stdout = async move {
            match stdout {
                Some(mut pipe) => {
                    let mut buf = Vec::new();
                    let _ = (&mut pipe).take(limit as u64).read_to_end(&mut buf).await;
                    String::from_utf8_lossy(&buf).into_owned()
                }
                None => String::new(),
            }
        };
        let read_stderr = async move {
            match stderr {
                Some(mut pipe) => {
                    let mut buf = Vec::new();
                    let _ = (&mut pipe).take(limit as u64).read_to_end(&mut buf).await;
                    String::from_utf8_lossy(&buf).into_owned()
                }
                None => String::new(),
            }
        };
        let (out, err, status) = tokio::join!(read_stdout, read_stderr, child.wait());
        let status = status.map_err(|e| format!("wait failed: {e}"))?;
        Ok::<_, String>((
            status.success(),
            format!("{out}{err}")
                .chars()
                .take(limit)
                .collect::<String>(),
        ))
    };
    tokio::time::timeout(timeout, work)
        .await
        .map_err(|_| format!("probe timed out after {}s", timeout.as_secs()))?
}

fn parse_version(text: &str, pattern: Option<&str>) -> Option<String> {
    match pattern {
        Some(pattern) => {
            let regex = regex::Regex::new(pattern).ok()?;
            let captures = regex.captures(text)?;
            let version = captures
                .get(1)
                .or_else(|| captures.get(0))
                .map(|m| m.as_str().trim().to_string())?;
            (!version.is_empty()).then_some(version)
        }
        None => text
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .map(|line| line.chars().take(64).collect()),
    }
}

/// 发现一个 Agent 的安装实例。
///
/// - 显式路径 / `env_override` 是唯一候选，不回退（避免静默使用别的二进制）。
/// - 未信任条目只做存在性检查，绝不执行版本探针。
/// - 已信任条目按 `version_args` 执行有限超时的版本探针并校验 `version_pattern`。
pub(crate) async fn discover_binary(
    rules: &DiscoveryRules,
    explicit: Option<&Path>,
    trusted: bool,
    required_version: Option<&str>,
) -> DiscoveryResult {
    let binary_names: Vec<String> = if rules.bin_names.is_empty() {
        Vec::new()
    } else {
        rules.bin_names.clone()
    };
    if binary_names.is_empty() {
        return DiscoveryResult::not_installed("no discovery.bin_names configured");
    }
    let mut last_version_error: Option<String> = None;
    let mut last_found: Option<(PathBuf, PathBuf, Option<String>, &'static str)> = None;
    for name in &binary_names {
        let candidates = candidate_paths_with_source(explicit, rules.env_override.as_deref(), name);
        for (candidate, source) in candidates {
            if is_app_bundle(&candidate) || !is_executable_file(&candidate) {
                continue;
            }
            let realpath = std::fs::canonicalize(&candidate).unwrap_or_else(|_| candidate.clone());
            if !trusted {
                // 只确认路径存在；不探测、不执行未知程序。
                return DiscoveryResult {
                    status: DiscoveryStatus::Untrusted,
                    executable: Some(candidate),
                    realpath: Some(realpath),
                    version: None,
                    source: Some(source.to_string()),
                    error: Some(
                        "agent manifest is not trusted yet; confirm it before probing or running"
                            .into(),
                    ),
                    executable_sha256: None,
                };
            }
            if rules.version_args.is_empty() {
                return DiscoveryResult {
                    status: DiscoveryStatus::Available,
                    executable: Some(candidate),
                    realpath: Some(realpath.clone()),
                    version: None,
                    source: Some(source.to_string()),
                    error: None,
                    executable_sha256: file_sha256(&realpath),
                };
            }
            let timeout = Duration::from_secs(rules.probe_timeout_secs.clamp(1, 15));
            match probe_output(&candidate, &rules.version_args, timeout, PROBE_OUTPUT_LIMIT).await {
                Ok((success, output)) => {
                    if success {
                        match parse_version(&output, rules.version_pattern.as_deref()) {
                            Some(version) => {
                                if let Some(required) = required_version {
                                    if !super::manifest::version_satisfies(&version, required) {
                                        last_version_error = Some(format!(
                                            "version {version} does not satisfy required {required}"
                                        ));
                                        last_found =
                                            Some((candidate, realpath, Some(version), source));
                                        continue;
                                    }
                                }
                                return DiscoveryResult {
                                    status: DiscoveryStatus::Available,
                                    executable: Some(candidate),
                                    realpath: Some(realpath.clone()),
                                    version: Some(version),
                                    source: Some(source.to_string()),
                                    error: None,
                                    executable_sha256: file_sha256(&realpath),
                                };
                            }
                            None => {
                                last_version_error = Some(format!(
                                    "version output did not match the expected pattern: {}",
                                    output.trim().chars().take(120).collect::<String>()
                                ));
                                last_found = Some((candidate, realpath, None, source));
                                continue;
                            }
                        }
                    } else {
                        last_version_error = Some(format!(
                            "version probe exited unsuccessfully: {}",
                            output.trim().chars().take(120).collect::<String>()
                        ));
                        last_found = Some((candidate, realpath, None, source));
                        continue;
                    }
                }
                Err(error) => {
                    last_version_error = Some(error);
                    last_found = Some((candidate, realpath, None, source));
                    continue;
                }
            }
        }
        if explicit.is_some() || rules.env_override.is_some() {
            // 显式路径 / 环境覆盖不回退到其它名字。
            break;
        }
    }
    match last_found {
        Some((candidate, realpath, version, source)) => DiscoveryResult {
            status: DiscoveryStatus::UnsupportedVersion,
            executable: Some(candidate),
            realpath: Some(realpath.clone()),
            version,
            source: Some(source.to_string()),
            error: last_version_error,
            executable_sha256: file_sha256(&realpath),
        },
        None => DiscoveryResult {
            status: DiscoveryStatus::NotInstalled,
            executable: None,
            realpath: None,
            version: None,
            source: None,
            error: last_version_error
                .or_else(|| Some(format!("no executable found for {:?}", rules.bin_names))),
            executable_sha256: None,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Instant;

    #[test]
    fn explicit_path_is_the_only_candidate() {
        let explicit = PathBuf::from("/custom/codex");
        assert_eq!(
            candidate_paths(Some(&explicit), Some("IGNORED_ENV_FOR_TEST"), "codex"),
            vec![explicit]
        );
    }

    #[test]
    fn candidates_are_deduplicated_and_include_common_locations() {
        let candidates = candidate_paths(None, None, "codex");
        let unique: HashSet<_> = candidates.iter().collect();
        assert_eq!(unique.len(), candidates.len());
        assert!(candidates
            .iter()
            .any(|path| path == Path::new("/opt/homebrew/bin/codex")));
    }

    #[test]
    fn app_bundle_paths_are_rejected() {
        assert!(is_app_bundle(Path::new(
            "/Applications/Codex.app/Contents/MacOS/codex"
        )));
        assert!(!is_app_bundle(Path::new("/opt/homebrew/bin/codex")));
    }

    #[test]
    fn env_override_is_the_only_candidate() {
        std::env::set_var("MUXLAYER_TEST_OVERRIDE_BIN", "/tmp/custom-agent");
        let candidates =
            candidate_paths_with_source(None, Some("MUXLAYER_TEST_OVERRIDE_BIN"), "codex");
        assert_eq!(
            candidates,
            vec![(PathBuf::from("/tmp/custom-agent"), "env")]
        );
        std::env::remove_var("MUXLAYER_TEST_OVERRIDE_BIN");
    }

    #[cfg(unix)]
    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn version_probe_parses_pattern_and_keeps_chinese_output() {
        let dir = tempfile::tempdir().unwrap();
        let path = script(
            dir.path(),
            "foo-agent",
            "echo 'foo-agent 1.2.3'; echo '中文探测' >&2\n",
        );
        let rules = DiscoveryRules {
            bin_names: vec!["foo-agent".into()],
            version_args: vec!["--version".into()],
            version_pattern: Some(r"foo-agent\s+(\d+\.\d+\.\d+)".into()),
            probe_timeout_secs: 5,
            ..Default::default()
        };
        let result = discover_binary(&rules, Some(&path), true, None).await;
        assert_eq!(result.status, DiscoveryStatus::Available);
        assert_eq!(result.version.as_deref(), Some("1.2.3"));
        assert_eq!(result.executable.as_deref(), Some(path.as_path()));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn untrusted_agent_is_not_probed_or_executed() {
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("executed");
        let path = script(
            dir.path(),
            "untrusted-agent",
            &format!("touch '{}' ; echo 1.0.0\n", marker.display()),
        );
        let rules = DiscoveryRules {
            bin_names: vec!["untrusted-agent".into()],
            version_args: vec!["--version".into()],
            ..Default::default()
        };
        let result = discover_binary(&rules, Some(&path), false, None).await;
        assert_eq!(result.status, DiscoveryStatus::Untrusted);
        assert!(
            !marker.exists(),
            "untrusted probe must not execute the binary"
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn probe_timeout_is_enforced_and_reported() {
        let dir = tempfile::tempdir().unwrap();
        let path = script(dir.path(), "slow-agent", "sleep 30\n");
        let rules = DiscoveryRules {
            bin_names: vec!["slow-agent".into()],
            version_args: vec!["--version".into()],
            probe_timeout_secs: 1,
            ..Default::default()
        };
        let started = Instant::now();
        let result = discover_binary(&rules, Some(&path), true, None).await;
        assert!(started.elapsed() < Duration::from_secs(5));
        assert_eq!(result.status, DiscoveryStatus::UnsupportedVersion);
        assert!(result.error.unwrap_or_default().contains("timed out"));
    }
}
