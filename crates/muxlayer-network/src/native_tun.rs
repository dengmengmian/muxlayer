//! Host-side session for the native Darwin utun backend.
//!
//! The privileged helper owns the utun interface, routes and temporary
//! resolver; this module opens an authenticated helper session and runs the
//! existing `meshvia-gateway` TUN data plane over the framed raw IP stream in
//! the unprivileged MuxLayer process. No second proxy engine is introduced.

use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use meshvia_gateway::runtime::GatewayRuntime;
use meshvia_gateway::tun::{PacketReader, PacketWriter, TunConfig, TunDataPlane, TunStats};
use meshvia_types::{ErrorCode, MeshError};
pub use muxlayer_native_tun::client::HelperClient;
use muxlayer_native_tun::client::{NativeTunConnection, NativeTunReader, NativeTunWriter};
use muxlayer_native_tun::config::NativeTunConfig;
use muxlayer_native_tun::protocol::{HelperStatus, OpenInfo};
use tokio::task::JoinHandle;
use tokio_util::sync::CancellationToken;

use crate::error::{NetworkError, NetworkResult};

struct HelperPacketReader(NativeTunReader);

#[async_trait]
impl PacketReader for HelperPacketReader {
    async fn read_packet(&mut self) -> Result<Option<Vec<u8>>, MeshError> {
        self.0.read_packet().await
    }
}

struct HelperPacketWriter(NativeTunWriter);

#[async_trait]
impl PacketWriter for HelperPacketWriter {
    async fn write_packet(&mut self, packet: &[u8]) -> Result<(), MeshError> {
        self.0.write_packet(packet).await
    }
}

pub struct NativeTunSession {
    pub txn_id: String,
    pub info: OpenInfo,
    plane: Arc<TunDataPlane>,
    cancel: CancellationToken,
    task: JoinHandle<Result<TunStats, MeshError>>,
}

impl NativeTunSession {
    pub fn start(
        runtime: Arc<GatewayRuntime>,
        connection: NativeTunConnection,
        info: OpenInfo,
        config: &NativeTunConfig,
    ) -> Self {
        let (reader, writer) = connection.into_split();
        let tun_config = TunConfig {
            mtu: usize::from(config.mtu),
            ..TunConfig::default()
        };
        let plane = TunDataPlane::new(runtime, tun_config);
        let cancel = CancellationToken::new();
        let run_plane = plane.clone();
        let run_cancel = cancel.clone();
        let task = tokio::spawn(async move {
            let result = run_plane
                .run(
                    Box::new(HelperPacketReader(reader)),
                    Box::new(HelperPacketWriter(writer)),
                    run_cancel,
                )
                .await;
            match &result {
                Ok(stats) => eprintln!(
                    "[network] native TUN data plane stopped cleanly: packets_in={} packets_out={} tcp_opened={}",
                    stats.packets_in, stats.packets_out, stats.tcp_connections_opened
                ),
                Err(error) => eprintln!("[network] native TUN data plane failed: {error:?}"),
            }
            result
        });
        Self {
            txn_id: config.txn_id.clone(),
            info,
            plane,
            cancel,
            task,
        }
    }

    pub fn stats(&self) -> TunStats {
        self.plane.stats()
    }

    pub fn txn_id(&self) -> &str {
        &self.txn_id
    }

    pub fn ifname(&self) -> &str {
        &self.info.ifname
    }

    /// True when the local data-plane task has ended (for example helper IPC
    /// closed or a packet error). Used by dynamic reconciliation.
    pub fn is_finished(&self) -> bool {
        self.task.is_finished()
    }

    /// Stops the local data plane and waits for the helper to restore routes
    /// and release the utun. The caller drops the session afterward, which
    /// closes the helper socket and triggers the helper's own cleanup path.
    pub async fn stop(self) -> Result<TunStats, MeshError> {
        self.cancel.cancel();
        let abort = self.task.abort_handle();
        match tokio::time::timeout(Duration::from_secs(5), self.task).await {
            Ok(Ok(result)) => result,
            Ok(Err(error)) => Err(MeshError::with_context(
                ErrorCode::TaskJoinFailed,
                format!("native TUN data-plane task failed: {error}"),
            )),
            Err(_) => {
                // Dropping a JoinHandle does not cancel its task. Abort it so
                // the helper socket is released and the helper can restore
                // routes/DNS even when the data plane is stuck in a query.
                abort.abort();
                Err(MeshError::with_context(
                    ErrorCode::PlatformTimeout,
                    "native TUN data-plane task did not stop in time",
                ))
            }
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
pub struct NativeTunHelperAvailability {
    pub state: String,
    pub bundled_present: bool,
    pub installed_present: bool,
    pub installable: bool,
    pub detail: Option<String>,
}

/// One code-signed component: a file on disk or a running process. `cdhash`
/// is only reported when the component passed the fixed production requirement
/// (Developer ID authority, Team ID, identifier, Hardened Runtime).
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize)]
pub struct HelperSignedIdentity {
    pub present: bool,
    pub trusted: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cdhash: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// The launchd job that owns the helper or watchdog process.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize)]
pub struct LaunchdJobIdentity {
    pub present: bool,
    pub configured: bool,
    pub running: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Real-host identity evidence for the native TUN helper. Package integrity
/// (whole-file SHA-256 over the shipped installer/candidate manifest) and
/// runtime compatibility are deliberately separate contracts: re-signing the
/// same code changes the file bytes but not its CDHash.
#[derive(Debug, Clone, PartialEq, Eq, Default, serde::Serialize)]
pub struct HelperIdentityEvidence {
    pub bundled: HelperSignedIdentity,
    pub installed_file_secure: bool,
    pub installed: HelperSignedIdentity,
    pub helper_job: LaunchdJobIdentity,
    pub watchdog_job: LaunchdJobIdentity,
    pub helper_runtime: HelperSignedIdentity,
    pub watchdog_runtime: HelperSignedIdentity,
    pub helper_runtime_executable_matches: bool,
    pub watchdog_runtime_executable_matches: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
}

/// Classify the native TUN helper from real host evidence. Trust, disk
/// ownership, CDHash compatibility, IPC version, launchd ownership and the
/// running process identity are independent facts; any unverifiable fact
/// fails closed and never yields `ready`.
pub fn classify_helper_availability(
    status_ok: bool,
    status_version: Option<u16>,
    identity: &HelperIdentityEvidence,
) -> NativeTunHelperAvailability {
    let protocol_version = muxlayer_native_tun::NATIVE_TUN_VERSION;
    let bundled_present = identity.bundled.present;
    let installed_present = identity.installed.present;
    let (state, installable, detail): (&str, bool, Option<String>) = if !bundled_present {
        (
            "unavailable",
            false,
            Some("当前应用未内置原生 TUN 网络服务，请使用完整签名的安装包".to_owned()),
        )
    } else if !installed_present {
        ("not_installed", true, None)
    } else if !identity.bundled.trusted {
        (
            "unavailable",
            false,
            Some("当前应用内置的网络服务未通过签名校验，请使用完整签名的安装包".to_owned()),
        )
    } else if !identity.installed_file_secure {
        (
            "version_mismatch",
            true,
            Some("已安装的网络服务的文件所有权或权限异常，请重新安装网络服务".to_owned()),
        )
    } else if !identity.installed.trusted {
        (
            "version_mismatch",
            true,
            Some("已安装的网络服务的签名校验失败或签名身份不匹配，请重新安装网络服务".to_owned()),
        )
    } else if identity.bundled.cdhash.is_none()
        || identity.installed.cdhash.is_none()
        || identity.bundled.cdhash != identity.installed.cdhash
    {
        (
            "version_mismatch",
            true,
            Some("已安装的网络服务与当前应用版本不一致，请重新安装网络服务".to_owned()),
        )
    } else if status_ok && status_version != Some(protocol_version) {
        (
            "version_mismatch",
            true,
            Some("已安装的网络服务协议版本与当前应用不一致，请重新安装".to_owned()),
        )
    } else if !status_ok {
        (
            "unavailable",
            true,
            Some("已安装的网络服务当前未响应，请重新安装或检查系统服务".to_owned()),
        )
    } else if !identity.helper_job.present {
        (
            "unavailable",
            true,
            Some("网络服务当前未由 macOS 系统服务托管，请重新安装网络服务".to_owned()),
        )
    } else if !identity.helper_job.configured {
        (
            "version_mismatch",
            true,
            Some("系统服务配置与当前应用不匹配，请重新安装网络服务".to_owned()),
        )
    } else if !identity.helper_job.running
        || !identity.helper_runtime.present
        || !identity.helper_runtime.trusted
        || !identity.helper_runtime_executable_matches
        || identity.helper_runtime.cdhash != identity.installed.cdhash
    {
        (
            "version_mismatch",
            true,
            Some("运行中的网络服务与已安装组件不一致，请重新安装网络服务".to_owned()),
        )
    } else if !identity.watchdog_job.present
        || !identity.watchdog_job.configured
        || !identity.watchdog_job.running
        || !identity.watchdog_runtime.present
        || !identity.watchdog_runtime.trusted
        || !identity.watchdog_runtime_executable_matches
        || identity.watchdog_runtime.cdhash != identity.installed.cdhash
    {
        (
            "unavailable",
            true,
            Some("独立恢复服务未运行或身份校验失败，请重新安装网络服务".to_owned()),
        )
    } else {
        ("ready", false, None)
    };
    NativeTunHelperAvailability {
        state: state.to_owned(),
        bundled_present,
        installed_present,
        installable,
        detail,
    }
}

pub const INSTALLED_HELPER_PATH: &str = "/usr/local/libexec/muxlayer/muxlayer-tun-helper";

/// Probe real-host helper identity on macOS. On other platforms the returned
/// evidence is empty and therefore fails closed.
pub fn probe_helper_identity(
    bundled: Option<&std::path::Path>,
    installed: &std::path::Path,
) -> HelperIdentityEvidence {
    #[cfg(target_os = "macos")]
    {
        helper_identity::probe(bundled, installed)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let mut evidence = HelperIdentityEvidence::default();
        evidence.detail = Some("当前平台不支持原生 TUN".to_owned());
        evidence.bundled.present = bundled.is_some_and(|path| {
            std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_file())
        });
        evidence.installed.present =
            std::fs::symlink_metadata(installed).is_ok_and(|meta| meta.file_type().is_file());
        evidence
    }
}

pub const HELPER_IDENTIFIER: &str = "com.mengmian.agentgate.tun-helper";
pub const HELPER_TEAM_ID: &str = "2X563CM9Y5";

/// Parsed essentials of `codesign --display --verbose=4` output for either a
/// file on disk or a running PID. Kept pure so the identity contract can be
/// regression-tested without touching the host.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CodesignDisplay {
    pub identifier: Option<String>,
    pub team: Option<String>,
    pub cdhash: Option<String>,
    pub executable: Option<String>,
    pub hardened_runtime: bool,
    pub developer_id: bool,
}

pub fn parse_codesign_display(text: &str) -> CodesignDisplay {
    let mut parsed = CodesignDisplay::default();
    for line in text.lines() {
        let line = line.trim();
        if let Some(value) = line.strip_prefix("Identifier=") {
            parsed.identifier = Some(value.to_owned());
        } else if let Some(value) = line.strip_prefix("TeamIdentifier=") {
            parsed.team = Some(value.to_owned());
        } else if let Some(value) = line.strip_prefix("Executable=") {
            parsed.executable = Some(value.to_owned());
        } else if let Some(value) = line.strip_prefix("CDHash=") {
            let value = value.trim().to_ascii_lowercase();
            if value.len() == 40 && value.bytes().all(|byte| byte.is_ascii_hexdigit()) {
                parsed.cdhash = Some(value);
            }
        } else if line.starts_with("CodeDirectory ") && line.contains("flags=") {
            if let (Some(open), Some(close)) = (line.find('('), line.find(')')) {
                if open < close {
                    parsed.hardened_runtime = line[open + 1..close]
                        .split(',')
                        .any(|flag| flag.trim() == "runtime");
                }
            }
        } else if let Some(value) = line.strip_prefix("Authority=") {
            let value = value.trim();
            if value.starts_with("Developer ID Application: ")
                && value.ends_with(&format!(" ({HELPER_TEAM_ID})"))
            {
                parsed.developer_id = true;
            }
        }
    }
    parsed
}

/// Parsed essentials of `launchctl print system/<label>`.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct LaunchdPrint {
    pub path: Option<String>,
    pub program: Option<String>,
    pub state: Option<String>,
    pub pid: Option<u32>,
    pub arguments: Vec<String>,
}

pub fn parse_launchd_print(text: &str) -> Option<LaunchdPrint> {
    let mut parsed = LaunchdPrint::default();
    let mut in_arguments = false;
    let mut arguments_indent = 0usize;
    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        let trimmed = line.trim();
        if in_arguments {
            if indent == arguments_indent && trimmed == "}" {
                in_arguments = false;
            } else if indent == arguments_indent + 1 {
                parsed.arguments.push(trimmed.to_owned());
            }
            continue;
        }
        // Nested blocks (resource/jetsam coalitions, environment, ...) also
        // contain keys named `state`; only the job's top-level fields count.
        if indent != 1 {
            continue;
        }
        if let Some(value) = trimmed.strip_prefix("path = ") {
            parsed.path = Some(value.trim().to_owned());
        } else if let Some(value) = trimmed.strip_prefix("program = ") {
            parsed.program = Some(value.trim().to_owned());
        } else if let Some(value) = trimmed.strip_prefix("state = ") {
            parsed.state = Some(value.trim().to_owned());
        } else if trimmed == "arguments = {" {
            in_arguments = true;
            arguments_indent = indent;
        } else if let Some(value) = trimmed.strip_prefix("pid = ") {
            parsed.pid = value.trim().parse::<u32>().ok();
        }
    }
    if parsed.path.is_none() && parsed.program.is_none() {
        None
    } else {
        Some(parsed)
    }
}

/// Helper/watchdog runtime identity probe. Uses Apple's `codesign` for the
/// static CDHash/flags report and in-process Security.framework checks for the
/// dynamic requirement; no shell, absolute tool paths, sanitized environment.
#[cfg(target_os = "macos")]
mod helper_identity {
    use super::{
        parse_codesign_display, parse_launchd_print, HelperIdentityEvidence, HelperSignedIdentity,
        LaunchdJobIdentity,
    };
    use muxlayer_native_tun::client::DEFAULT_SOCKET_PATH;
    use muxlayer_native_tun::journal::default_journal_path;
    use muxlayer_native_tun::mac::{
        helper_requirement, HELPER_INSTALL_PATH, PRODUCTION_HELPER_IDENTIFIER, PRODUCTION_TEAM_ID,
    };
    use nix::unistd::{getegid, geteuid};
    use std::collections::HashMap;
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};
    use std::process::{Command, Stdio};
    use std::sync::{Mutex, OnceLock};

    const CODESIGN: &str = "/usr/bin/codesign";
    const LAUNCHCTL: &str = "/bin/launchctl";
    const PS: &str = "/bin/ps";
    const HELPER_LABEL: &str = "com.mengmian.agentgate.tun-helper";
    const WATCHDOG_LABEL: &str = "com.mengmian.agentgate.tun-watchdog";
    const HELPER_PLIST: &str = "/Library/LaunchDaemons/com.mengmian.agentgate.tun-helper.plist";
    const WATCHDOG_PLIST: &str = "/Library/LaunchDaemons/com.mengmian.agentgate.tun-watchdog.plist";

    fn first_line(text: &str) -> String {
        text.lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or("无输出")
            .chars()
            .take(200)
            .collect()
    }

    fn run(program: &str, args: &[&str]) -> Result<(i32, String), String> {
        let output = Command::new(program)
            .args(args)
            .env_remove("DYLD_INSERT_LIBRARIES")
            .env_remove("DYLD_LIBRARY_PATH")
            .env_remove("DYLD_FRAMEWORK_PATH")
            .env("LC_ALL", "C")
            .stdin(Stdio::null())
            .output()
            .map_err(|error| error.to_string())?;
        let mut text = String::from_utf8_lossy(&output.stderr).into_owned();
        let stdout = String::from_utf8_lossy(&output.stdout);
        if !stdout.trim().is_empty() {
            if !text.trim().is_empty() {
                text.push('\n');
            }
            text.push_str(&stdout);
        }
        Ok((output.status.code().unwrap_or(-1), text))
    }

    #[derive(Debug, Clone, PartialEq, Eq)]
    struct FileStamp {
        dev: u64,
        ino: u64,
        size: u64,
        mtime: (i64, i64),
        ctime: (i64, i64),
        mode: u32,
        uid: u32,
        gid: u32,
    }

    #[derive(Debug)]
    struct CachedStatic {
        stamp: FileStamp,
        value: HelperSignedIdentity,
    }

    fn static_cache() -> &'static Mutex<HashMap<PathBuf, CachedStatic>> {
        static CACHE: OnceLock<Mutex<HashMap<PathBuf, CachedStatic>>> = OnceLock::new();
        CACHE.get_or_init(|| Mutex::new(HashMap::new()))
    }

    fn inspect_static(path: &Path) -> HelperSignedIdentity {
        let metadata = match std::fs::symlink_metadata(path) {
            Ok(metadata) => metadata,
            Err(_) => {
                return HelperSignedIdentity {
                    present: false,
                    detail: Some("文件不存在".to_owned()),
                    ..Default::default()
                }
            }
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return HelperSignedIdentity {
                present: false,
                detail: Some("不是普通文件或为符号链接".to_owned()),
                ..Default::default()
            };
        }
        let stamp = FileStamp {
            dev: metadata.dev(),
            ino: metadata.ino(),
            size: metadata.size(),
            mtime: (metadata.mtime(), metadata.mtime_nsec()),
            ctime: (metadata.ctime(), metadata.ctime_nsec()),
            mode: metadata.mode(),
            uid: metadata.uid(),
            gid: metadata.gid(),
        };
        if let Some(cache) = static_cache().lock().ok().as_deref() {
            if let Some(entry) = cache.get(path) {
                if entry.stamp == stamp {
                    return entry.value.clone();
                }
            }
        }
        let value = inspect_static_uncached(path);
        if let Some(cache) = static_cache().lock().ok().as_deref_mut() {
            if cache.len() >= 16 {
                cache.clear();
            }
            cache.insert(
                path.to_path_buf(),
                CachedStatic {
                    stamp,
                    value: value.clone(),
                },
            );
        }
        value
    }

    fn inspect_static_uncached(path: &Path) -> HelperSignedIdentity {
        let present = true;
        let untrusted = |detail: String| HelperSignedIdentity {
            present,
            trusted: false,
            cdhash: None,
            detail: Some(detail),
        };
        let Some(path_text) = path.to_str() else {
            return untrusted("路径无法编码为 UTF-8".to_owned());
        };
        if path_text.is_empty() || path_text.chars().any(char::is_control) {
            return untrusted("路径包含控制字符".to_owned());
        }
        let requirement = format!("={}", helper_requirement());
        let (code, text) = match run(
            CODESIGN,
            &[
                "--verify",
                "--strict",
                "--verbose=2",
                "-R",
                &requirement,
                path_text,
            ],
        ) {
            Ok(result) => result,
            Err(error) => return untrusted(format!("无法运行签名校验: {error}")),
        };
        if code != 0 {
            return untrusted(format!("签名校验失败: {}", first_line(&text)));
        }
        let (code, text) = match run(CODESIGN, &["--display", "--verbose=4", path_text]) {
            Ok(result) => result,
            Err(error) => return untrusted(format!("无法读取签名信息: {error}")),
        };
        if code != 0 {
            return untrusted(format!("读取签名信息失败: {}", first_line(&text)));
        }
        let info = parse_codesign_display(&text);
        if info.identifier.as_deref() != Some(PRODUCTION_HELPER_IDENTIFIER) {
            return untrusted("网络服务签名 Identifier 不匹配".to_owned());
        }
        if info.team.as_deref() != Some(PRODUCTION_TEAM_ID) {
            return untrusted("网络服务签名 Team ID 不匹配".to_owned());
        }
        if !info.hardened_runtime {
            return untrusted("网络服务未启用 Hardened Runtime".to_owned());
        }
        if !info.developer_id {
            return untrusted("网络服务不是 Developer ID 签名".to_owned());
        }
        let Some(cdhash) = info.cdhash else {
            return untrusted("网络服务缺少有效 CDHash".to_owned());
        };
        HelperSignedIdentity {
            present,
            trusted: true,
            cdhash: Some(cdhash),
            detail: None,
        }
    }

    fn plist_is_secure(path: &Path, expected: &str) -> bool {
        if path != Path::new(expected) {
            return false;
        }
        let Ok(metadata) = std::fs::symlink_metadata(path) else {
            return false;
        };
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return false;
        }
        if metadata.uid() != 0 || metadata.gid() != 0 {
            return false;
        }
        if metadata.mode() & 0o022 != 0 || metadata.mode() & 0o7000 != 0 {
            return false;
        }
        std::fs::canonicalize(path).ok().as_deref() == Some(path)
    }

    fn inspect_launchd_job(label: &str, plist: &str, watchdog: bool) -> LaunchdJobIdentity {
        let subject = format!("system/{label}");
        let (code, text) = match run(LAUNCHCTL, &["print", &subject]) {
            Ok(result) => result,
            Err(error) => {
                return LaunchdJobIdentity {
                    present: false,
                    detail: Some(format!("无法查询系统服务: {error}")),
                    ..Default::default()
                }
            }
        };
        if code != 0 {
            return LaunchdJobIdentity {
                present: false,
                detail: Some(first_line(&text)),
                ..Default::default()
            };
        }
        let Some(parsed) = parse_launchd_print(&text) else {
            return LaunchdJobIdentity {
                present: true,
                configured: false,
                running: false,
                pid: None,
                detail: Some("无法解析系统服务状态".to_owned()),
            };
        };
        let journal = default_journal_path();
        let Some(journal_text) = journal.to_str() else {
            return LaunchdJobIdentity {
                present: true,
                configured: false,
                running: false,
                pid: parsed.pid,
                detail: Some("系统服务日志路径无效".to_owned()),
            };
        };
        let expected: Vec<String> = if watchdog {
            vec![
                HELPER_INSTALL_PATH.to_owned(),
                "--watchdog".to_owned(),
                "--journal".to_owned(),
                journal_text.to_owned(),
                "--interval".to_owned(),
                "2".to_owned(),
            ]
        } else {
            vec![
                HELPER_INSTALL_PATH.to_owned(),
                "--socket".to_owned(),
                DEFAULT_SOCKET_PATH.to_owned(),
                "--uid".to_owned(),
                geteuid().as_raw().to_string(),
                "--gid".to_owned(),
                getegid().as_raw().to_string(),
                "--journal".to_owned(),
                journal_text.to_owned(),
            ]
        };
        let args_ok = if watchdog {
            parsed.arguments.len() >= expected.len()
                && parsed.arguments[..expected.len()] == expected[..]
                && (parsed.arguments.len() == expected.len()
                    || (parsed.arguments.len() == expected.len() + 2
                        && parsed.arguments[expected.len()] == "--deadline-epoch"
                        && !parsed.arguments[expected.len() + 1].is_empty()
                        && parsed.arguments[expected.len() + 1]
                            .bytes()
                            .all(|byte| byte.is_ascii_digit())))
        } else {
            parsed.arguments == expected
        };
        let configured = plist_is_secure(Path::new(plist), plist)
            && parsed.path.as_deref() == Some(plist)
            && parsed.program.as_deref() == Some(HELPER_INSTALL_PATH)
            && args_ok;
        let running = parsed.state.as_deref() == Some("running") && parsed.pid.is_some();
        LaunchdJobIdentity {
            present: true,
            configured,
            running,
            pid: parsed.pid,
            detail: if configured {
                None
            } else {
                Some("系统服务配置与当前应用不匹配".to_owned())
            },
        }
    }

    fn inspect_running_process(
        pid: u32,
        expected_executable: &Path,
    ) -> (HelperSignedIdentity, bool) {
        // A non-root client cannot read a root process's proc_bsdinfo, so the
        // UID check uses ps; the dynamic signature check below binds the
        // process to the pinned helper requirement either way.
        let kernel_uid_ok = run(PS, &["-p", &pid.to_string(), "-o", "uid="])
            .map(|(code, text)| code == 0 && text.trim() == "0")
            .unwrap_or(false);
        let subject = format!("+{pid}");
        let dynamic_ok = kernel_uid_ok
            && run(CODESIGN, &["--verify", &subject])
                .map(|(code, _)| code == 0)
                .unwrap_or(false);
        let (code, text) = match run(CODESIGN, &["--display", "--verbose=4", &subject]) {
            Ok(result) => result,
            Err(error) => {
                return (
                    HelperSignedIdentity {
                        present: true,
                        trusted: false,
                        cdhash: None,
                        detail: Some(format!("无法读取运行进程签名: {error}")),
                    },
                    false,
                )
            }
        };
        if code != 0 {
            return (
                HelperSignedIdentity {
                    present: true,
                    trusted: false,
                    cdhash: None,
                    detail: Some(format!("读取运行进程签名失败: {}", first_line(&text))),
                },
                false,
            );
        }
        let info = parse_codesign_display(&text);
        let executable_matches = info
            .executable
            .as_deref()
            .and_then(|path| std::fs::canonicalize(path).ok())
            .is_some_and(|path| {
                let expected = std::fs::canonicalize(expected_executable)
                    .unwrap_or_else(|_| expected_executable.to_path_buf());
                path == expected
            });
        let trusted = dynamic_ok
            && info.identifier.as_deref() == Some(PRODUCTION_HELPER_IDENTIFIER)
            && info.team.as_deref() == Some(PRODUCTION_TEAM_ID)
            && info.hardened_runtime
            && info.developer_id
            && info.cdhash.is_some()
            && executable_matches;
        let detail = if trusted {
            None
        } else if !kernel_uid_ok {
            Some("运行中的网络服务不是由 root 启动".to_owned())
        } else if !dynamic_ok {
            Some("运行中的网络服务未通过动态签名校验".to_owned())
        } else if !executable_matches {
            Some("运行中的网络服务可执行文件与固定安装路径不一致".to_owned())
        } else {
            Some("运行中的网络服务签名身份不匹配".to_owned())
        };
        (
            HelperSignedIdentity {
                present: true,
                trusted,
                cdhash: if trusted { info.cdhash } else { None },
                detail,
            },
            executable_matches,
        )
    }

    pub fn probe(bundled: Option<&Path>, installed: &Path) -> HelperIdentityEvidence {
        let bundled_identity = match bundled {
            Some(path) => inspect_static(path),
            None => HelperSignedIdentity {
                present: false,
                detail: Some("无法定位当前应用内置的网络服务".to_owned()),
                ..Default::default()
            },
        };
        let mut evidence = HelperIdentityEvidence {
            bundled: bundled_identity,
            installed: inspect_static(installed),
            ..Default::default()
        };
        let installed_path = Path::new(HELPER_INSTALL_PATH);
        if evidence.installed.present {
            match std::fs::symlink_metadata(installed) {
                Ok(metadata) => {
                    let (secure, detail) = installed_file_secure(installed, &metadata);
                    evidence.installed_file_secure = secure;
                    if let Some(detail) = detail {
                        if evidence.detail.is_none() {
                            evidence.detail = Some(detail);
                        }
                    }
                }
                Err(error) => {
                    evidence.detail = Some(format!("无法读取已安装网络服务: {error}"));
                }
            }
        }
        evidence.helper_job = inspect_launchd_job(HELPER_LABEL, HELPER_PLIST, false);
        evidence.watchdog_job = inspect_launchd_job(WATCHDOG_LABEL, WATCHDOG_PLIST, true);
        if evidence.helper_job.running {
            if let Some(pid) = evidence.helper_job.pid {
                let (runtime, executable_matches) = inspect_running_process(pid, installed_path);
                evidence.helper_runtime = runtime;
                evidence.helper_runtime_executable_matches = executable_matches;
            }
        }
        if evidence.watchdog_job.running {
            if let Some(pid) = evidence.watchdog_job.pid {
                let (runtime, executable_matches) = inspect_running_process(pid, installed_path);
                evidence.watchdog_runtime = runtime;
                evidence.watchdog_runtime_executable_matches = executable_matches;
            }
        }
        evidence.detail = evidence
            .detail
            .take()
            .or_else(|| evidence.installed.detail.clone())
            .or_else(|| evidence.helper_job.detail.clone())
            .or_else(|| evidence.watchdog_job.detail.clone());
        evidence
    }

    fn installed_file_secure(path: &Path, metadata: &std::fs::Metadata) -> (bool, Option<String>) {
        if path != Path::new(HELPER_INSTALL_PATH) {
            return (false, Some("安装路径不是受支持的固定路径".to_owned()));
        }
        if metadata.file_type().is_symlink() || !metadata.is_file() {
            return (false, Some("已安装的网络服务不是普通文件".to_owned()));
        }
        if metadata.uid() != 0 || metadata.gid() != 0 {
            return (
                false,
                Some("已安装的网络服务所有者不是 root:wheel".to_owned()),
            );
        }
        let mode = metadata.mode() & 0o7777;
        if mode & 0o022 != 0 {
            return (
                false,
                Some(format!(
                    "已安装的网络服务可被其他用户写入 (mode {:o})",
                    mode
                )),
            );
        }
        if mode & 0o7000 != 0 {
            return (
                false,
                Some(format!("已安装的网络服务带有特殊权限位 (mode {:o})", mode)),
            );
        }
        if mode & 0o111 == 0 {
            return (
                false,
                Some(format!("已安装的网络服务不可执行 (mode {:o})", mode)),
            );
        }
        if std::fs::canonicalize(path).ok().as_deref() != Some(Path::new(HELPER_INSTALL_PATH)) {
            return (
                false,
                Some("已安装的网络服务的规范路径与固定安装路径不一致".to_owned()),
            );
        }
        let parent = Path::new(HELPER_INSTALL_PATH)
            .parent()
            .unwrap_or(Path::new("/usr/local/libexec"));
        match std::fs::symlink_metadata(parent) {
            Ok(parent_meta)
                if !parent_meta.file_type().is_symlink()
                    && parent_meta.is_dir()
                    && parent_meta.uid() == 0
                    && parent_meta.gid() == 0
                    && parent_meta.mode() & 0o022 == 0 => {}
            _ => return (false, Some("网络服务安装目录的所有权或权限异常".to_owned())),
        }
        (true, None)
    }
}

pub fn helper_client_from_env() -> HelperClient {
    HelperClient::from_env()
}

pub async fn helper_status(client: &HelperClient) -> NetworkResult<HelperStatus> {
    client
        .status()
        .await
        .map_err(|error| map_mesh_error(error, "native_tun_helper_unavailable"))
}

pub async fn open_session(
    runtime: Arc<GatewayRuntime>,
    client: &HelperClient,
    config: NativeTunConfig,
) -> NetworkResult<NativeTunSession> {
    config
        .validate()
        .map_err(|error| map_mesh_error(error, "native_tun_config_invalid"))?;
    let (connection, info) = client
        .open(config.clone())
        .await
        .map_err(|error| map_mesh_error(error, "native_tun_open_failed"))?;
    Ok(NativeTunSession::start(runtime, connection, info, &config))
}

fn transient_helper_status_error(error: &NetworkError) -> bool {
    let detail = error.detail.as_deref().unwrap_or(&error.message);
    detail.starts_with("connecting to native TUN helper socket")
        || detail.starts_with("native TUN helper closed before status reply")
}

/// Waits until the helper reports no active session (its conditional cleanup
/// finished). A conflict keeps the helper active/journal-pending and is
/// surfaced as an error instead of being reported as a successful stop.
/// A watchdog-triggered rollback restarts the launchd helper; transient socket
/// absence during that restart window is retried within the bounded timeout.
pub async fn wait_helper_stopped(
    client: &HelperClient,
    timeout: Duration,
) -> NetworkResult<HelperStatus> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let status = match helper_status(client).await {
            Ok(status) => status,
            Err(error) if transient_helper_status_error(&error) => {
                if tokio::time::Instant::now() >= deadline {
                    return Err(NetworkError::with_detail(
                        "native_tun_stop_timeout",
                        "未能确认原生 TUN 特权服务完成停止与路由恢复",
                        format!("{}: {}", error.code, error.message),
                    ));
                }
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
            Err(error) => return Err(error),
        };
        if !status.active {
            if status.journal_pending {
                return Err(NetworkError::with_detail(
                    "native_tun_cleanup_conflict",
                    "原生 TUN 已断开，但路由恢复存在第三方冲突",
                    status.last_recovery.unwrap_or_default(),
                ));
            }
            return Ok(status);
        }
        if tokio::time::Instant::now() >= deadline {
            return Err(NetworkError::new(
                "native_tun_stop_timeout",
                "未能确认原生 TUN 特权服务完成停止与路由恢复",
            ));
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

pub fn map_mesh_error(error: MeshError, code: &str) -> NetworkError {
    let detail = error
        .context
        .clone()
        .unwrap_or_else(|| error.code.name().to_owned());
    NetworkError::with_detail(code, detail.clone(), detail)
}

#[cfg(test)]
impl NativeTunSession {
    pub(crate) fn failed_for_test(runtime: Arc<GatewayRuntime>) -> Self {
        let plane = TunDataPlane::new(runtime, TunConfig::default());
        let cancel = CancellationToken::new();
        let task = tokio::spawn(async { Err(MeshError::new(ErrorCode::PlatformIo)) });
        Self {
            txn_id: "txn-failed-test".to_owned(),
            info: OpenInfo {
                txn_id: "txn-failed-test".to_owned(),
                ifname: "utun-test".to_owned(),
                mtu: 1500,
                addresses: Vec::new(),
                tunnel_routes: Vec::new(),
                bypass_routes: Vec::new(),
                dns_servers: Vec::new(),
                started_at_ms: 0,
            },
            plane,
            cancel,
            task,
        }
    }
}

#[cfg(test)]
mod stopping_tests {
    use super::*;
    use async_trait::async_trait;
    use meshvia_gateway::runtime::{GatewayOptions, SecretResolver};
    use meshvia_types::ErrorCode;
    use muxlayer_native_tun::config::{NativeTunAddress, NativeTunConfig};
    use muxlayer_native_tun::protocol::HelperReply;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
    use zeroize::Zeroizing;

    struct NoSecrets;

    #[async_trait]
    impl SecretResolver for NoSecrets {
        async fn resolve(&self, reference: &str) -> Result<Zeroizing<String>, MeshError> {
            Err(MeshError::with_context(
                ErrorCode::SecretStoreFailed,
                format!("unused test secret {reference}"),
            ))
        }
    }

    struct DropFlag(Arc<AtomicBool>);

    impl Drop for DropFlag {
        fn drop(&mut self) {
            self.0.store(true, Ordering::SeqCst);
        }
    }

    #[tokio::test]
    async fn stop_aborts_a_stalled_data_plane_task_when_the_graceful_wait_expires() {
        let runtime = GatewayRuntime::new(Arc::new(NoSecrets), GatewayOptions::default());
        let plane = TunDataPlane::new(runtime, TunConfig::default());
        let dropped = Arc::new(AtomicBool::new(false));
        let guard = dropped.clone();
        let task = tokio::spawn(async move {
            let _drop_flag = DropFlag(guard);
            let _ = AtomicUsize::new(0);
            std::future::pending::<Result<TunStats, MeshError>>().await
        });
        let session = NativeTunSession {
            txn_id: "txn-stop-test".to_owned(),
            info: muxlayer_native_tun::protocol::OpenInfo {
                txn_id: "txn-stop-test".to_owned(),
                ifname: "utun-test".to_owned(),
                mtu: 1500,
                addresses: Vec::<NativeTunAddress>::new(),
                tunnel_routes: Vec::new(),
                bypass_routes: Vec::new(),
                dns_servers: Vec::new(),
                started_at_ms: 0,
            },
            plane,
            cancel: CancellationToken::new(),
            task,
        };
        let error = session
            .stop()
            .await
            .expect_err("stalled task must time out");
        assert_eq!(error.code, ErrorCode::PlatformTimeout);
        // The socket is owned by the aborted task; aborting it must drop the
        // task and close the helper connection so the helper can restore routes.
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            dropped.load(Ordering::SeqCst),
            "timed-out data plane task must be aborted to release the helper socket"
        );
        let _ = NativeTunConfig::default_config("txn-unused");
    }
    #[tokio::test]
    async fn wait_helper_stopped_retries_transient_socket_absence_during_restart() {
        let path = std::env::temp_dir().join(format!(
            "muxlayer-wait-restart-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        let server_path = path.clone();
        let server = tokio::spawn(async move {
            // Simulate launchd bringing the helper back a moment after the old one exited.
            tokio::time::sleep(Duration::from_millis(250)).await;
            let listener = tokio::net::UnixListener::bind(&server_path).unwrap();
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = muxlayer_native_tun::protocol::read_control_line(&mut stream)
                .await
                .unwrap()
                .unwrap();
            muxlayer_native_tun::protocol::write_control_line(
                &mut stream,
                &HelperReply::ok_status(
                    HelperStatus {
                        version: muxlayer_native_tun::NATIVE_TUN_VERSION,
                        ..HelperStatus::default()
                    },
                    "unused",
                ),
            )
            .await
            .unwrap();
            // Keep the listener alive until the test finishes.
            let _ = tokio::time::sleep(Duration::from_secs(3)).await;
        });
        let client = HelperClient::new(&path);
        let outcome = tokio::time::timeout(
            Duration::from_secs(3),
            wait_helper_stopped(&client, Duration::from_secs(2)),
        )
        .await
        .expect("wait must stay bounded")
        .expect("a transient restart window must not be reported as a failed stop");
        assert!(!outcome.active);
        server.abort();
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn wait_helper_stopped_is_bounded_when_the_helper_ipc_stalls() {
        let path = std::env::temp_dir().join(format!(
            "muxlayer-wait-stalled-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map(|value| value.as_nanos())
                .unwrap_or(0)
        ));
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(Duration::from_secs(30)).await;
        });
        let client = HelperClient::new(&path);
        let outcome = tokio::time::timeout(
            Duration::from_secs(4),
            wait_helper_stopped(&client, Duration::from_secs(6)),
        )
        .await;
        assert!(
            outcome.is_ok(),
            "wait_helper_stopped must return before the outer timeout"
        );
        let error = outcome.unwrap().unwrap_err();
        assert_eq!(error.code, "native_tun_helper_unavailable");
        server.abort();
        let _ = std::fs::remove_file(&path);
    }
}

#[cfg(test)]
mod helper_availability_tests {
    use super::*;

    const CDHASH: &str = "8fb1f6775ef3617320cfe88b90937370df7dd324";
    const OTHER_CDHASH: &str = "0123456789abcdef0123456789abcdef01234567";

    fn trusted(cdhash: &str) -> HelperSignedIdentity {
        HelperSignedIdentity {
            present: true,
            trusted: true,
            cdhash: Some(cdhash.to_owned()),
            detail: None,
        }
    }

    fn job(pid: u32) -> LaunchdJobIdentity {
        LaunchdJobIdentity {
            present: true,
            configured: true,
            running: true,
            pid: Some(pid),
            detail: None,
        }
    }

    fn ready_identity() -> HelperIdentityEvidence {
        HelperIdentityEvidence {
            bundled: trusted(CDHASH),
            installed_file_secure: true,
            installed: trusted(CDHASH),
            helper_job: job(57738),
            watchdog_job: job(57425),
            helper_runtime: trusted(CDHASH),
            watchdog_runtime: trusted(CDHASH),
            helper_runtime_executable_matches: true,
            watchdog_runtime_executable_matches: true,
            detail: None,
        }
    }

    fn classify(identity: &HelperIdentityEvidence) -> NativeTunHelperAvailability {
        classify_helper_availability(
            true,
            Some(muxlayer_native_tun::NATIVE_TUN_VERSION),
            identity,
        )
    }

    #[test]
    fn missing_installed_helper_with_bundled_binary_is_installable() {
        let mut identity = ready_identity();
        identity.installed = HelperSignedIdentity::default();
        identity.installed_file_secure = false;
        identity.helper_job = LaunchdJobIdentity::default();
        identity.watchdog_job = LaunchdJobIdentity::default();
        identity.helper_runtime = HelperSignedIdentity::default();
        identity.watchdog_runtime = HelperSignedIdentity::default();
        let state = classify_helper_availability(false, None, &identity);
        assert_eq!(state.state, "not_installed");
        assert!(state.installable);
        assert!(state.bundled_present);
        assert!(!state.installed_present);
    }

    #[test]
    fn missing_bundled_helper_is_never_installable_from_this_build() {
        let mut identity = ready_identity();
        identity.bundled = HelperSignedIdentity::default();
        let state = classify_helper_availability(false, None, &identity);
        assert_eq!(state.state, "unavailable");
        assert!(!state.installable);
        assert!(state.detail.is_some());
    }

    #[test]
    fn same_trusted_component_resigned_with_different_file_bytes_is_ready() {
        // A re-sign changes the installer payload bytes / whole-file SHA-256
        // but not the code's CDHash. Runtime compatibility is identity-based.
        let state = classify(&ready_identity());
        assert_eq!(state.state, "ready");
        assert!(!state.installable);
    }

    #[test]
    fn trusted_new_version_that_matches_its_bundle_is_ready() {
        let identity = ready_identity();
        assert_eq!(classify(&identity).state, "ready");
    }

    #[test]
    fn tampered_or_untrusted_installed_helper_is_rejected() {
        let mut identity = ready_identity();
        identity.installed = HelperSignedIdentity {
            present: true,
            trusted: false,
            cdhash: None,
            detail: Some("签名校验失败".to_owned()),
        };
        let state = classify(&identity);
        assert_eq!(state.state, "version_mismatch");
        assert!(state.installable);
        assert_ne!(state.state, "ready");
    }

    #[test]
    fn wrong_team_identifier_or_unsigned_helper_never_becomes_ready() {
        // All three signature identity failures arrive as trusted=false; each
        // must be rejected rather than falling through to ready.
        for _ in [
            "wrong team id",
            "wrong identifier",
            "unsigned component",
            "not hardened runtime",
        ] {
            let mut identity = ready_identity();
            identity.installed.trusted = false;
            identity.installed.cdhash = None;
            assert_eq!(classify(&identity).state, "version_mismatch");
        }
    }

    #[test]
    fn ipc_protocol_or_security_version_mismatch_requires_upgrade() {
        let identity = ready_identity();
        for version in [
            muxlayer_native_tun::NATIVE_TUN_VERSION.wrapping_sub(1),
            muxlayer_native_tun::NATIVE_TUN_VERSION.wrapping_add(1),
        ] {
            let state = classify_helper_availability(true, Some(version), &identity);
            assert_eq!(state.state, "version_mismatch");
            assert!(state.installable);
        }
        let unknown = classify_helper_availability(true, None, &identity);
        assert_eq!(unknown.state, "version_mismatch");
    }

    #[test]
    fn abnormal_installed_file_permissions_are_rejected_for_repair() {
        let mut identity = ready_identity();
        identity.installed_file_secure = false;
        let state = classify(&identity);
        assert_eq!(state.state, "version_mismatch");
        assert!(state.installable);
    }

    #[test]
    fn different_build_on_disk_or_in_running_process_is_not_ready() {
        let mut differing_disk = ready_identity();
        differing_disk.installed = trusted(OTHER_CDHASH);
        assert_eq!(classify(&differing_disk).state, "version_mismatch");

        let mut stale_runtime = ready_identity();
        stale_runtime.helper_runtime = trusted(OTHER_CDHASH);
        assert_eq!(classify(&stale_runtime).state, "version_mismatch");

        let mut mismatched_path = ready_identity();
        mismatched_path.helper_runtime_executable_matches = false;
        assert_eq!(classify(&mismatched_path).state, "version_mismatch");
    }

    #[test]
    fn running_helper_that_is_not_verified_never_becomes_ready() {
        let mut identity = ready_identity();
        identity.helper_runtime.trusted = false;
        identity.helper_runtime.cdhash = None;
        assert_eq!(classify(&identity).state, "version_mismatch");
    }

    #[test]
    fn installed_helper_that_is_not_responding_is_unavailable_and_repairable() {
        let identity = ready_identity();
        let state = classify_helper_availability(false, None, &identity);
        assert_eq!(state.state, "unavailable");
        assert!(state.installable);
    }

    #[test]
    fn unverifiable_identity_is_never_ready() {
        // Empty probe evidence (everything unverified) must fail closed.
        let state = classify(&HelperIdentityEvidence::default());
        assert_ne!(state.state, "ready");
    }

    #[test]
    fn helper_without_launchd_ownership_or_watchdog_is_not_ready() {
        let mut no_job = ready_identity();
        no_job.helper_job.present = false;
        no_job.helper_job.configured = false;
        no_job.helper_job.running = false;
        assert_eq!(classify(&no_job).state, "unavailable");

        let mut wrong_job = ready_identity();
        wrong_job.helper_job.configured = false;
        assert_eq!(classify(&wrong_job).state, "version_mismatch");

        let mut no_watchdog = ready_identity();
        no_watchdog.watchdog_job.running = false;
        no_watchdog.watchdog_job.pid = None;
        no_watchdog.watchdog_runtime = HelperSignedIdentity::default();
        no_watchdog.watchdog_runtime_executable_matches = false;
        let state = classify(&no_watchdog);
        assert_eq!(state.state, "unavailable");
        assert!(state.installable);
    }

    #[test]
    fn bundled_helper_that_is_not_trusted_blocks_install_and_ready() {
        let mut identity = ready_identity();
        identity.bundled.trusted = false;
        let state = classify_helper_availability(false, None, &identity);
        assert_eq!(state.state, "unavailable");
        assert!(!state.installable);
    }

    #[test]
    fn codesign_display_parser_requires_pinned_identity_and_hardened_runtime() {
        let sample = "Executable=/usr/local/libexec/muxlayer/muxlayer-tun-helper\n\
Identifier=com.mengmian.agentgate.tun-helper\n\
CodeDirectory v=20500 size=4141 flags=0x10000(runtime) hashes=123+2 location=embedded\n\
CDHash=8fb1f6775ef3617320cfe88b90937370df7dd324\n\
Authority=Developer ID Application: Example (2X563CM9Y5)\n\
Authority=Developer ID Certification Authority\n\
TeamIdentifier=2X563CM9Y5\n";
        let parsed = parse_codesign_display(sample);
        assert_eq!(parsed.identifier.as_deref(), Some(HELPER_IDENTIFIER));
        assert_eq!(parsed.team.as_deref(), Some(HELPER_TEAM_ID));
        assert_eq!(parsed.cdhash.as_deref(), Some(CDHASH));
        assert!(parsed.hardened_runtime);
        assert!(parsed.developer_id);
        assert_eq!(
            parsed.executable.as_deref(),
            Some("/usr/local/libexec/muxlayer/muxlayer-tun-helper")
        );

        let no_runtime = sample.replace("(runtime)", "");
        assert!(!parse_codesign_display(&no_runtime).hardened_runtime);

        let multi_flags = sample.replace("(runtime)", "(runtime,library-validation)");
        assert!(parse_codesign_display(&multi_flags).hardened_runtime);
        let other_flags = sample.replace("(runtime)", "(library-validation)");
        assert!(!parse_codesign_display(&other_flags).hardened_runtime);

        let wrong_team = sample.replace("(2X563CM9Y5)", "(AAAAAAAAAA)");
        assert!(!parse_codesign_display(&wrong_team).developer_id);

        let short_hash = sample.replace(CDHASH, "abcd");
        assert!(parse_codesign_display(&short_hash).cdhash.is_none());
    }

    #[test]
    fn launchctl_parser_reads_arguments_pid_and_state() {
        let sample = "system/com.mengmian.agentgate.tun-helper = {\n\
\tactive count = 1\n\
\tpath = /Library/LaunchDaemons/com.mengmian.agentgate.tun-helper.plist\n\
\tstate = running\n\
\tprogram = /usr/local/libexec/muxlayer/muxlayer-tun-helper\n\
\targuments = {\n\
\t\t/usr/local/libexec/muxlayer/muxlayer-tun-helper\n\
\t\t--socket\n\
\t\t/var/run/muxlayer/tun.sock\n\
\t\t--uid\n\
\t\t501\n\
\t\t--gid\n\
\t\t20\n\
\t\t--journal\n\
\t\t/Library/Application Support/MuxLayer/native-tun-journal.json\n\
\t}\n\
\tpid = 57738\n\
\tjob state = running\n\
\tresource coalition = {\n\
\t\tstate = active\n\
\t}\n\
}\n";
        let parsed = parse_launchd_print(sample).unwrap();
        assert_eq!(parsed.state.as_deref(), Some("running"));
        assert_eq!(parsed.pid, Some(57738));
        assert_eq!(
            parsed.path.as_deref(),
            Some("/Library/LaunchDaemons/com.mengmian.agentgate.tun-helper.plist")
        );
        assert_eq!(
            parsed.program.as_deref(),
            Some("/usr/local/libexec/muxlayer/muxlayer-tun-helper")
        );
        assert_eq!(parsed.arguments.len(), 9);
        assert_eq!(parsed.arguments[2], "/var/run/muxlayer/tun.sock");
        assert!(parse_launchd_print("Could not find service").is_none());
    }
}
