//! macOS system proxy takeover with an explicit snapshot and journal.
//!
//! The gateway itself never mutates the system proxy. This module is the only
//! owner of that platform write and it behaves transactionally:
//!
//! 1. read the full active-service proxy configuration;
//! 2. write a journal before changing anything;
//! 3. set HTTP, HTTPS and SOCKS to the MeshVia loopback ingress, disable PAC;
//! 4. verify the result by reading it back;
//! 5. on any failure or explicit stop, restore the snapshot and verify it.
//!
//! An existing proxy from another application is never overwritten silently.
//! The UI must explicitly ask for a forced takeover, and quitting restores the
//! snapshot whenever the current settings are still ours.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex as StdMutex};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use meshvia_types::{ErrorCode, MeshError};

use meshvia_gateway::snapshot::ProxyEndpoint;

const SETTINGS_CACHE: Duration = Duration::from_secs(1);
const JOURNAL_FILE: &str = "system-proxy-journal.json";
const RECOVERY_LOCK_FILE: &str = "system-proxy-recovery.lock";
const OWNERSHIP: &str = "muxlayer.product.system-proxy";

/// Start timestamp (microseconds since epoch) for a running process, used to
/// tell a reused PID apart from the process that created a journal.
pub fn process_start_identity(pid: u32) -> Option<u64> {
    if pid == 0 {
        return None;
    }
    #[cfg(target_os = "macos")]
    unsafe {
        let pid = i32::try_from(pid).ok()?;
        let mut info: libc::proc_bsdinfo = std::mem::zeroed();
        let size = std::mem::size_of::<libc::proc_bsdinfo>() as libc::c_int;
        let read = libc::proc_pidinfo(
            pid,
            libc::PROC_PIDTBSDINFO,
            0,
            &mut info as *mut _ as *mut libc::c_void,
            size,
        );
        if read != size {
            return None;
        }
        // pbi_status 5 is SZOMB (already exited, awaiting reap).
        if info.pbi_status == 5 {
            return None;
        }
        if info.pbi_pid != pid as u32 {
            return None;
        }
        Some(
            info.pbi_start_tvsec
                .saturating_mul(1_000_000)
                .saturating_add(info.pbi_start_tvusec),
        )
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = pid;
        None
    }
}

/// True when `pid` is still the exact process identified by `started_us`.
/// A zero `started_us` (legacy callers) falls back to a liveness check.
pub fn same_process_alive(pid: u32, started_us: u64) -> bool {
    if pid == 0 {
        return false;
    }
    match process_start_identity(pid) {
        Some(current) if started_us != 0 => current == started_us,
        Some(_) => true,
        None => {
            if started_us != 0 {
                return false;
            }
            std::process::Command::new("/bin/kill")
                .arg("-0")
                .arg(pid.to_string())
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .status()
                .map(|status| status.success())
                .unwrap_or(false)
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SystemProxyState {
    Disabled,
    Active,
    /// Another application currently owns the system proxy.
    Occupied,
    /// MeshVia applied settings, but something else changed them afterwards.
    Overridden,
    Unsupported,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemProxyEndpointView {
    pub protocol: &'static str,
    pub enabled: bool,
    pub host: String,
    pub port: u16,
}

#[derive(Debug, Clone, Serialize)]
pub struct SystemProxyStatus {
    pub supported: bool,
    pub state: SystemProxyState,
    /// True only while MeshVia owns the current settings.
    pub owned: bool,
    /// A journal is on disk. While MeshVia owns the current takeover this is a
    /// live crash-recovery record, not a failed exit; use `recovery_pending`
    /// for the "previous exit did not restore" condition.
    pub pending_restore: bool,
    /// A journal from a previous process could not be restored automatically
    /// (or is still waiting for an explicit retry).
    pub recovery_pending: bool,
    pub service: Option<String>,
    /// The endpoint MeshVia is using / would use.
    pub target: Option<ProxyEndpoint>,
    /// Currently enabled platform proxy endpoints. Credentials are never read.
    pub endpoints: Vec<SystemProxyEndpointView>,
    pub pac_enabled: bool,
    pub auto_discovery_enabled: bool,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<MeshError>,
}

/// Outcome of the exit-time restore attempt.
#[derive(Debug, Clone, Serialize)]
pub struct SystemProxyRestoreOutcome {
    pub attempted: bool,
    pub restored: bool,
    /// The journal is still on disk, so a later launch must offer a retry.
    pub pending_restore: bool,
    pub detail: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<MeshError>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct ProxySetting {
    pub enabled: bool,
    pub host: String,
    pub port: u16,
    pub authenticated: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct AutoProxySetting {
    pub url: String,
    pub enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SystemProxySnapshot {
    pub service: String,
    pub web: ProxySetting,
    pub secure_web: ProxySetting,
    pub socks: ProxySetting,
    pub auto_proxy: AutoProxySetting,
    pub auto_discovery: bool,
    pub bypass: Vec<String>,
}

impl SystemProxySnapshot {
    fn occupied(&self) -> bool {
        self.web.enabled
            || self.secure_web.enabled
            || self.socks.enabled
            || self.auto_proxy.enabled
            || self.auto_discovery
    }

    fn any_authenticated(&self) -> bool {
        (self.web.enabled && self.web.authenticated)
            || (self.secure_web.enabled && self.secure_web.authenticated)
            || (self.socks.enabled && self.socks.authenticated)
    }

    fn matches_target(&self, target: &ProxyEndpoint) -> bool {
        target.host == "127.0.0.1"
            && target.port != 0
            && proxy_matches(&self.web, target)
            && proxy_matches(&self.secure_web, target)
            && proxy_matches(&self.socks, target)
            && !self.auto_proxy.enabled
            && !self.auto_discovery
    }

    fn still_owned(&self, applied: &AppliedProxy) -> bool {
        self.service == applied.snapshot.service
            && self.matches_target(&applied.target)
            && !self.any_authenticated()
            && self.auto_proxy.url == applied.snapshot.auto_proxy.url
    }

    fn matches_snapshot(&self, other: &SystemProxySnapshot) -> bool {
        self.service == other.service
            && proxy_equivalent(&self.web, &other.web)
            && proxy_equivalent(&self.secure_web, &other.secure_web)
            && proxy_equivalent(&self.socks, &other.socks)
            && self.auto_proxy == other.auto_proxy
            && self.auto_discovery == other.auto_discovery
    }
}

/// Disabled settings still report a stale server/port on macOS; those fields
/// have no effect until the proxy is enabled, so restore comparison ignores
/// them while disabled.
fn proxy_equivalent(left: &ProxySetting, right: &ProxySetting) -> bool {
    left.enabled == right.enabled
        && left.authenticated == right.authenticated
        && (!left.enabled || (left.host == right.host && left.port == right.port))
}

fn proxy_matches(setting: &ProxySetting, target: &ProxyEndpoint) -> bool {
    setting.enabled && setting.host == target.host && setting.port == target.port
}

fn default_journal_stage() -> String {
    "legacy".to_owned()
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
struct SystemProxyJournal {
    created_at_ms: u64,
    snapshot: SystemProxySnapshot,
    target: ProxyEndpoint,
    #[serde(default)]
    txn_id: String,
    #[serde(default)]
    ownership: String,
    #[serde(default)]
    owner_pid: u32,
    #[serde(default)]
    owner_started_us: u64,
    #[serde(default = "default_journal_stage")]
    stage: String,
    #[serde(default)]
    recovery_result: Option<String>,
}

fn new_journal(
    snapshot: SystemProxySnapshot,
    target: ProxyEndpoint,
    stage: &str,
) -> SystemProxyJournal {
    let mut id_bytes = [0u8; 16];
    let _ = getrandom::fill(&mut id_bytes);
    SystemProxyJournal {
        created_at_ms: now_ms(),
        snapshot,
        target,
        txn_id: format!("sp-{}", hex::encode(id_bytes)),
        ownership: OWNERSHIP.to_owned(),
        owner_pid: std::process::id(),
        owner_started_us: process_start_identity(std::process::id()).unwrap_or(0),
        stage: stage.to_owned(),
        recovery_result: None,
    }
}

struct RecoveryLock {
    path: PathBuf,
}

impl RecoveryLock {
    fn acquire(state_dir: &Path) -> Option<Self> {
        let path = state_dir.join(RECOVERY_LOCK_FILE);
        for _ in 0..2 {
            match std::fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&path)
            {
                Ok(mut file) => {
                    #[cfg(unix)]
                    {
                        use std::os::unix::fs::PermissionsExt;
                        let _ = file.set_permissions(std::fs::Permissions::from_mode(0o600));
                    }
                    use std::io::Write as _;
                    let pid = std::process::id();
                    let started = process_start_identity(pid).unwrap_or(0);
                    if write!(file, "{pid}:{started}").is_err() {
                        let _ = std::fs::remove_file(&path);
                        return None;
                    }
                    return Some(Self { path });
                }
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                    let stale = std::fs::read_to_string(&path)
                        .ok()
                        .and_then(|text| {
                            let mut parts = text.trim().split(':');
                            let pid = parts.next()?.parse::<u32>().ok()?;
                            let started = parts.next()?.parse::<u64>().ok()?;
                            (pid != 0 && parts.next().is_none()).then_some((pid, started))
                        })
                        .map(|(pid, started)| !same_process_alive(pid, started))
                        .unwrap_or(false);
                    if stale {
                        let _ = std::fs::remove_file(&path);
                        continue;
                    }
                    return None;
                }
                Err(_) => return None,
            }
        }
        None
    }
}

impl Drop for RecoveryLock {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

#[derive(Clone)]
struct AppliedProxy {
    snapshot: SystemProxySnapshot,
    target: ProxyEndpoint,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum RestoreMode {
    Owned,
    FailedApply,
    ExplicitForce,
}

struct ManagerState {
    applied: Option<AppliedProxy>,
    recovery_note: Option<String>,
    last_error: Option<MeshError>,
}

pub trait NetworkSetup: Send + Sync {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, MeshError>;
}

pub struct ProcessNetworkSetup;

impl NetworkSetup for ProcessNetworkSetup {
    fn run(&self, program: &str, args: &[&str]) -> Result<String, MeshError> {
        let output = std::process::Command::new(program)
            .args(args)
            .output()
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::SystemProxyApplyFailed,
                    format!("running {program} failed: {error}"),
                )
            })?;
        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr);
            return Err(MeshError::with_context(
                ErrorCode::SystemProxyApplyFailed,
                format!("{program} exited with {}: {}", output.status, stderr.trim()),
            ));
        }
        Ok(String::from_utf8_lossy(&output.stdout).into_owned())
    }
}

fn mesh_error_text(error: &MeshError) -> String {
    error
        .context
        .clone()
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| format!("{:?}", error.code))
}

pub struct SystemProxyManager {
    state_dir: PathBuf,
    runner: Arc<dyn NetworkSetup>,
    state: StdMutex<ManagerState>,
    cache: StdMutex<Option<(Instant, SystemProxySnapshot)>>,
}

impl SystemProxyManager {
    pub fn new(state_dir: impl Into<PathBuf>) -> Arc<Self> {
        Self::with_runner(state_dir, Arc::new(ProcessNetworkSetup))
    }

    pub fn with_runner(state_dir: impl Into<PathBuf>, runner: Arc<dyn NetworkSetup>) -> Arc<Self> {
        Arc::new(Self {
            state_dir: state_dir.into(),
            runner,
            state: StdMutex::new(ManagerState {
                applied: None,
                recovery_note: None,
                last_error: None,
            }),
            cache: StdMutex::new(None),
        })
    }

    pub fn recovery_note(&self) -> Option<String> {
        self.state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .recovery_note
            .clone()
    }

    /// Retry only fields that still belong to this transaction. A failed
    /// rollback may leave a mix of original, owned and third-party values.
    /// Returns true only when a journal was verified and cleared.
    pub fn recover(&self) -> bool {
        let Some(mut journal) = self.load_journal() else {
            if self.journal_pending() {
                self.state
                    .lock()
                    .unwrap_or_else(|p| p.into_inner())
                    .recovery_note =
                    Some("系统代理恢复记录无法读取或已损坏，已保留记录。".to_owned());
            }
            return false;
        };
        if journal.ownership != OWNERSHIP
            || journal.txn_id.is_empty()
            || journal.target.host != "127.0.0.1"
            || journal.target.port == 0
            || journal.snapshot.any_authenticated()
        {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .recovery_note =
                Some("无法确认系统代理恢复记录的归属，已保留当前设置和记录。".to_owned());
            return false;
        }
        let Some(_lock) = RecoveryLock::acquire(&self.state_dir) else {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .recovery_note =
                Some("另一个恢复流程正在进行，已跳过后台恢复；请稍后在网络页检查。".to_owned());
            return false;
        };
        if self.load_journal().as_ref() != Some(&journal) {
            self.state
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .recovery_note = Some("系统代理恢复记录已变化，请重新检查。".to_owned());
            return false;
        }
        let result = self
            .current_snapshot(true)
            .and_then(|current| {
                self.restore(
                    &journal.snapshot,
                    &journal.target,
                    &current,
                    RestoreMode::Owned,
                )
            })
            .and_then(|()| self.delete_journal());
        let recovered = result.is_ok();
        let mut state = self.state.lock().unwrap_or_else(|p| p.into_inner());
        match result {
            Ok(()) => {
                state.applied = None;
                state.last_error = None;
                state.recovery_note = Some("已恢复接管前的系统代理设置。".to_owned());
            }
            Err(error) => {
                let conflict = error.code == ErrorCode::SystemProxyConflict;
                journal.stage = if conflict {
                    "conflict"
                } else {
                    "recovery_failed"
                }
                .to_owned();
                journal.recovery_result = Some(mesh_error_text(&error));
                state.last_error = Some(self.write_journal(&journal).err().unwrap_or(error));
                state.applied = Some(AppliedProxy {
                    snapshot: journal.snapshot,
                    target: journal.target,
                });
                state.recovery_note = Some(
                    if conflict {
                        "检测到其他应用或网络服务的更改，已保留当前配置和恢复记录。"
                    } else {
                        "系统代理自动恢复失败，请在网络页重试。"
                    }
                    .to_owned(),
                );
            }
        }
        self.invalidate_cache();
        recovered
    }

    pub fn status(&self, gateway_target: Option<ProxyEndpoint>) -> SystemProxyStatus {
        let applied = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .applied
            .clone();
        let fallback_target = applied
            .as_ref()
            .map(|applied| applied.target.clone())
            .or(gateway_target);
        match self.current_snapshot(true) {
            Ok(current) => {
                let (state, owned, detail) = if let Some(applied) = applied.as_ref() {
                    if current.still_owned(applied) {
                        (
                            SystemProxyState::Active,
                            true,
                            "系统代理已指向 MuxLayer 本地入口。".to_owned(),
                        )
                    } else {
                        (
                            SystemProxyState::Overridden,
                            false,
                            "MuxLayer 设置的系统代理已被其他应用修改；当前流量不会按 MuxLayer 规则转发。"
                                .to_owned(),
                        )
                    }
                } else if current.occupied() {
                    (
                        SystemProxyState::Occupied,
                        false,
                        "系统代理当前由其他应用占用；接管会临时覆盖它并保存原设置。".to_owned(),
                    )
                } else {
                    (
                        SystemProxyState::Disabled,
                        false,
                        "系统代理未接管。".to_owned(),
                    )
                };
                let journal_present = self.journal_pending();
                let recovery_note = self.recovery_note();
                let recovery_pending = journal_present && recovery_note.is_some();
                SystemProxyStatus {
                    supported: true,
                    state,
                    owned,
                    pending_restore: journal_present,
                    recovery_pending,
                    service: Some(current.service.clone()),
                    target: fallback_target,
                    endpoints: endpoints_of(&current),
                    pac_enabled: current.auto_proxy.enabled,
                    auto_discovery_enabled: current.auto_discovery,
                    detail: match recovery_note {
                        Some(note) => format!("{detail} {note}"),
                        None => detail,
                    },
                    error: self
                        .state
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .last_error
                        .clone(),
                }
            }
            Err(error) => {
                let unsupported = error.code == ErrorCode::PlatformUnsupported;
                let journal_present = self.journal_pending();
                SystemProxyStatus {
                    supported: !unsupported,
                    state: if unsupported {
                        SystemProxyState::Unsupported
                    } else {
                        SystemProxyState::Failed
                    },
                    owned: false,
                    pending_restore: journal_present,
                    recovery_pending: journal_present && self.recovery_note().is_some(),
                    service: None,
                    target: fallback_target,
                    endpoints: Vec::new(),
                    pac_enabled: false,
                    auto_discovery_enabled: false,
                    detail: if unsupported {
                        "当前平台不支持系统代理接管。".to_owned()
                    } else {
                        "读取系统代理设置失败。".to_owned()
                    },
                    error: Some(error),
                }
            }
        }
    }

    pub fn enable(
        &self,
        target: &ProxyEndpoint,
        force: bool,
    ) -> Result<SystemProxyStatus, MeshError> {
        if target.host != "127.0.0.1" || target.port == 0 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "系统代理只能指向 MuxLayer 的 127.0.0.1 本地入口",
            ));
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if let Some(applied) = state.applied.clone() {
            let current = self.current_snapshot(true)?;
            if !current.still_owned(&applied) {
                return Err(MeshError::with_context(
                    ErrorCode::SystemProxyConflict,
                    "网络服务或系统代理已改变，无法自动更新接管端口。",
                ));
            }
            if applied.target == *target {
                drop(state);
                return self.status(Some(target.clone())).into_result();
            }
            // The local listener moved (port change or profile switch): keep
            // the original pre-takeover snapshot and point the system proxy at
            // the new target instead of reporting the stale address as active.
            let journal = new_journal(applied.snapshot.clone(), target.clone(), "applied");
            let change = self
                .apply_target(&applied.snapshot, target)
                .and_then(|()| self.verify_target(target))
                .and_then(|()| self.write_journal(&journal));
            if let Err(error) = change {
                // Keep the old journal and listener. Revert only the fields
                // changed by this attempt, even when the apply was partial.
                let rollback = self.current_snapshot(true).and_then(|after| {
                    self.restore(&current, target, &after, RestoreMode::FailedApply)
                });
                let error = match rollback {
                    Ok(()) => error,
                    Err(rollback_error) => MeshError::with_context(
                        ErrorCode::SystemProxyRestoreFailed,
                        format!(
                            "更新代理端口失败：{}。回滚失败：{}",
                            mesh_error_text(&error),
                            mesh_error_text(&rollback_error)
                        ),
                    ),
                };
                state.last_error = Some(error.clone());
                return Err(error);
            }
            state.applied = Some(AppliedProxy {
                snapshot: applied.snapshot,
                target: target.clone(),
            });
            state.last_error = None;
            drop(state);
            self.invalidate_cache();
            return self.status(Some(target.clone())).into_result();
        }
        if self.journal_pending() {
            return Err(MeshError::with_context(
                ErrorCode::SystemProxyConflict,
                "仍有未处理的系统代理恢复记录，请先完成恢复。",
            ));
        }
        let current = self.current_snapshot(true)?;
        if current.occupied() && !force {
            state.last_error = Some(MeshError::with_context(
                ErrorCode::SystemProxyConflict,
                format!("系统代理已被占用：{}", describe_endpoints(&current)),
            ));
            drop(state);
            return Err(MeshError::with_context(
                ErrorCode::SystemProxyConflict,
                format!("系统代理已被占用：{}", describe_endpoints(&current)),
            ));
        }
        if current.any_authenticated() {
            drop(state);
            return Err(MeshError::with_context(
                ErrorCode::SystemProxyApplyFailed,
                "现有系统代理包含无法读取的认证凭据，不能安全覆盖和恢复",
            ));
        }
        let mut journal = new_journal(current.clone(), target.clone(), "prepared");
        self.write_journal(&journal)?;
        let applied = self.apply_target(&current, target);
        if let Err(error) = applied {
            self.rollback_after_failed_apply(&mut journal, &current, &error);
            state.last_error = Some(error.clone());
            return Err(error);
        }
        match self.verify_target(target) {
            Ok(()) => {
                journal.stage = "applied".to_owned();
                if let Err(error) = self.write_journal(&journal) {
                    // Values are already live; keep the journal for recovery.
                    state.last_error = Some(error);
                }
                state.applied = Some(AppliedProxy {
                    snapshot: current,
                    target: target.clone(),
                });
                state.last_error = None;
                state.recovery_note = None;
                drop(state);
                self.invalidate_cache();
                self.status(Some(target.clone())).into_result()
            }
            Err(error) => {
                self.rollback_after_failed_apply(&mut journal, &current, &error);
                state.last_error = Some(error.clone());
                Err(error)
            }
        }
    }

    pub fn disable(&self, force: bool) -> Result<SystemProxyStatus, MeshError> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(applied) = state.applied.clone() else {
            drop(state);
            return self.status(None).into_result();
        };
        let current = self.current_snapshot(true)?;
        let mode = if force {
            RestoreMode::ExplicitForce
        } else {
            RestoreMode::Owned
        };
        if let Err(error) = self.restore(&applied.snapshot, &applied.target, &current, mode) {
            state.last_error = Some(error.clone());
            return Err(error);
        }
        self.delete_journal()?;
        state.applied = None;
        state.last_error = None;
        state.recovery_note = None;
        drop(state);
        self.invalidate_cache();
        self.status(None).into_result()
    }

    /// Restore the system proxy during process exit.
    ///
    /// This is the only place that may run while the event loop is being torn
    /// down, so it never defers work: it restores, verifies and only then
    /// clears the journal. Every failure keeps the journal on disk so the next
    /// launch can offer an explicit retry instead of a silent stale state.
    pub fn shutdown(&self) -> SystemProxyRestoreOutcome {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        let Some(applied) = state.applied.clone() else {
            return SystemProxyRestoreOutcome {
                attempted: false,
                restored: false,
                pending_restore: self.journal_pending(),
                detail: "本次运行没有接管系统代理。".to_owned(),
                error: None,
            };
        };
        let current = match self.current_snapshot(true) {
            Ok(current) => current,
            Err(error) => {
                state.last_error = Some(error.clone());
                return SystemProxyRestoreOutcome {
                    attempted: true,
                    restored: false,
                    pending_restore: true,
                    detail: "退出时无法读取系统代理，已保留恢复记录。".to_owned(),
                    error: Some(error),
                };
            }
        };
        // Ownership is the service plus the values MeshVia actually wrote. A
        // different active service means the machine moved networks; writing
        // the snapshot there would corrupt an unrelated configuration.
        if current.service != applied.snapshot.service {
            state.last_error = Some(MeshError::with_context(
                ErrorCode::SystemProxyRestoreFailed,
                format!(
                    "活动网络服务已从 {} 变为 {}，未跨服务写入",
                    applied.snapshot.service, current.service
                ),
            ));
            return SystemProxyRestoreOutcome {
                attempted: true,
                restored: false,
                pending_restore: true,
                detail: format!(
                    "活动网络服务已变为 {}，未自动恢复；请在网络页重试。",
                    current.service
                ),
                error: state.last_error.clone(),
            };
        }
        match self
            .restore(
                &applied.snapshot,
                &applied.target,
                &current,
                RestoreMode::Owned,
            )
            .and_then(|()| self.delete_journal())
        {
            Ok(()) => {
                state.applied = None;
                state.last_error = None;
                self.invalidate_cache();
                SystemProxyRestoreOutcome {
                    attempted: true,
                    restored: true,
                    pending_restore: false,
                    detail: "已恢复接管前的系统代理设置。".to_owned(),
                    error: None,
                }
            }
            Err(error) => {
                if let Some(mut journal) = self.load_journal() {
                    journal.stage = if error.code == ErrorCode::SystemProxyConflict {
                        "conflict"
                    } else {
                        "recovery_failed"
                    }
                    .to_owned();
                    journal.recovery_result = Some(mesh_error_text(&error));
                    let _ = self.write_journal(&journal);
                }
                state.last_error = Some(error.clone());
                self.invalidate_cache();
                SystemProxyRestoreOutcome {
                    attempted: true,
                    restored: false,
                    pending_restore: true,
                    detail: "恢复系统代理失败，已保留恢复记录；请在网络页重试。".to_owned(),
                    error: Some(error),
                }
            }
        }
    }

    /// Undo a partial takeover. The journal is removed only after the
    /// snapshot is verified restored; if rollback itself fails it stays on
    /// disk with a recovery_result for the next launch/watchdog recovery.
    fn rollback_after_failed_apply(
        &self,
        journal: &mut SystemProxyJournal,
        snapshot: &SystemProxySnapshot,
        error: &MeshError,
    ) {
        match self
            .current_snapshot(true)
            .and_then(|current| {
                self.restore(
                    snapshot,
                    &journal.target,
                    &current,
                    RestoreMode::FailedApply,
                )
            })
            .and_then(|()| self.delete_journal())
        {
            Ok(()) => (),
            Err(rollback_error) => {
                journal.stage = "rollback_failed".to_owned();
                journal.recovery_result = Some(format!(
                    "apply failed: {}; rollback failed: {}",
                    mesh_error_text(error),
                    mesh_error_text(&rollback_error)
                ));
                let _ = self.write_journal(journal);
            }
        }
    }

    fn apply_target(
        &self,
        snapshot: &SystemProxySnapshot,
        target: &ProxyEndpoint,
    ) -> Result<(), MeshError> {
        let service = snapshot.service.as_str();
        let host = target.host.as_str();
        let port = target.port.to_string();
        self.run("networksetup", &["-setwebproxy", service, host, &port])?;
        self.run("networksetup", &["-setwebproxystate", service, "on"])?;
        self.run(
            "networksetup",
            &["-setsecurewebproxy", service, host, &port],
        )?;
        self.run("networksetup", &["-setsecurewebproxystate", service, "on"])?;
        self.run(
            "networksetup",
            &["-setsocksfirewallproxy", service, host, &port],
        )?;
        self.run(
            "networksetup",
            &["-setsocksfirewallproxystate", service, "on"],
        )?;
        self.run("networksetup", &["-setautoproxystate", service, "off"])?;
        self.run("networksetup", &["-setproxyautodiscovery", service, "off"])?;
        Ok(())
    }

    fn restore(
        &self,
        snapshot: &SystemProxySnapshot,
        target: &ProxyEndpoint,
        current: &SystemProxySnapshot,
        mode: RestoreMode,
    ) -> Result<(), MeshError> {
        let service = snapshot.service.as_str();
        if current.service != service {
            return Err(MeshError::with_context(
                ErrorCode::SystemProxyConflict,
                "活动网络服务已变化，未跨服务写入",
            ));
        }
        let force = mode == RestoreMode::ExplicitForce;
        let mut conflict = false;
        for (label, now, before, set, toggle) in [
            (
                "web",
                &current.web,
                &snapshot.web,
                "-setwebproxy",
                "-setwebproxystate",
            ),
            (
                "secure web",
                &current.secure_web,
                &snapshot.secure_web,
                "-setsecurewebproxy",
                "-setsecurewebproxystate",
            ),
            (
                "SOCKS",
                &current.socks,
                &snapshot.socks,
                "-setsocksfirewallproxy",
                "-setsocksfirewallproxystate",
            ),
        ] {
            // Setting an endpoint and enabling it are separate OS writes.
            let partial = mode == RestoreMode::FailedApply
                && !now.enabled
                && now.host == target.host
                && now.port == target.port
                && !now.authenticated;
            if now == before || (!partial && proxy_equivalent(now, before)) {
                continue;
            }
            if !now.authenticated && (force || partial || proxy_matches(now, target)) {
                self.restore_proxy(label, service, before, set, toggle)?;
            } else {
                conflict = true;
            }
        }
        // Applying a takeover only disables PAC and discovery. Never rewrite
        // the URL or enable an externally changed script.
        if current.auto_proxy != snapshot.auto_proxy {
            if current.auto_proxy.url == snapshot.auto_proxy.url && !current.auto_proxy.enabled {
                self.run("networksetup", &["-setautoproxystate", service, "on"])?;
            } else {
                conflict = true;
            }
        }
        if current.auto_discovery != snapshot.auto_discovery {
            if !current.auto_discovery {
                self.run("networksetup", &["-setproxyautodiscovery", service, "on"])?;
            } else {
                conflict = true;
            }
        }
        if conflict {
            return Err(MeshError::with_context(
                ErrorCode::SystemProxyConflict,
                "系统代理已被其他应用修改，已保留其设置。",
            ));
        }
        self.verify_snapshot(snapshot)
    }

    fn restore_proxy(
        &self,
        label: &str,
        service: &str,
        setting: &ProxySetting,
        set_command: &str,
        state_command: &str,
    ) -> Result<(), MeshError> {
        if !setting.host.is_empty() && setting.port != 0 {
            let port = setting.port.to_string();
            self.run(
                "networksetup",
                &[set_command, service, setting.host.as_str(), &port],
            )?;
        }
        let state = if setting.enabled { "on" } else { "off" };
        self.run("networksetup", &[state_command, service, state])
            .map(|_| ())
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::SystemProxyRestoreFailed,
                    format!(
                        "restoring the {label} proxy failed: {}",
                        error.context.unwrap_or_default()
                    ),
                )
            })
    }

    fn verify_target(&self, target: &ProxyEndpoint) -> Result<(), MeshError> {
        let current = self.current_snapshot(true)?;
        if current.matches_target(target) {
            Ok(())
        } else {
            Err(MeshError::with_context(
                ErrorCode::SystemProxyApplyFailed,
                "系统代理写入后验证不一致",
            ))
        }
    }

    fn verify_snapshot(&self, snapshot: &SystemProxySnapshot) -> Result<(), MeshError> {
        let current = self.current_snapshot(true)?;
        if current.matches_snapshot(snapshot) {
            Ok(())
        } else {
            Err(MeshError::with_context(
                ErrorCode::SystemProxyRestoreFailed,
                format!(
                    "恢复后系统代理与快照不一致：当前 {}",
                    describe_endpoints(&current)
                ),
            ))
        }
    }

    fn current_snapshot(&self, force: bool) -> Result<SystemProxySnapshot, MeshError> {
        if !force {
            let cache = self
                .cache
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            if let Some((at, snapshot)) = cache.as_ref() {
                if at.elapsed() < SETTINGS_CACHE {
                    return Ok(snapshot.clone());
                }
            }
        }
        let route = self.run("route", &["-n", "get", "default"])?;
        let interface = parse_route_interface(&route).ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::SystemProxyApplyFailed,
                "无法确定当前默认网络接口",
            )
        })?;
        let order = self.run("networksetup", &["-listnetworkserviceorder"])?;
        let service = parse_active_service(&order, &interface).ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::SystemProxyApplyFailed,
                format!("无法将默认接口 {interface} 映射到网络服务"),
            )
        })?;
        let web =
            parse_proxy_setting(&self.run("networksetup", &["-getwebproxy", service.as_str()])?);
        let secure_web = parse_proxy_setting(
            &self.run("networksetup", &["-getsecurewebproxy", service.as_str()])?,
        );
        let socks = parse_proxy_setting(&self.run(
            "networksetup",
            &["-getsocksfirewallproxy", service.as_str()],
        )?);
        let auto_proxy =
            parse_auto_proxy(&self.run("networksetup", &["-getautoproxyurl", service.as_str()])?);
        let auto_discovery = parse_auto_discovery(&self.run(
            "networksetup",
            &["-getproxyautodiscovery", service.as_str()],
        )?);
        let bypass = parse_bypass(&self.run(
            "networksetup",
            &["-getproxybypassdomains", service.as_str()],
        )?);
        let snapshot = SystemProxySnapshot {
            service,
            web,
            secure_web,
            socks,
            auto_proxy,
            auto_discovery,
            bypass,
        };
        *self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some((Instant::now(), snapshot.clone()));
        Ok(snapshot)
    }

    fn invalidate_cache(&self) {
        *self
            .cache
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
    }

    fn run(&self, program: &str, args: &[&str]) -> Result<String, MeshError> {
        self.runner.run(program, args)
    }

    fn journal_path(&self) -> PathBuf {
        self.state_dir.join(JOURNAL_FILE)
    }

    fn write_journal(&self, journal: &SystemProxyJournal) -> Result<(), MeshError> {
        std::fs::create_dir_all(&self.state_dir).map_err(|error| {
            MeshError::with_context(
                ErrorCode::SystemProxyApplyFailed,
                format!("creating the journal directory failed: {error}"),
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ =
                std::fs::set_permissions(&self.state_dir, std::fs::Permissions::from_mode(0o700));
        }
        let bytes = serde_json::to_vec(journal).map_err(|error| {
            MeshError::with_context(
                ErrorCode::InternalError,
                format!("serializing the system proxy journal failed: {error}"),
            )
        })?;
        let path = self.journal_path();
        let temporary = path.with_extension("tmp");
        std::fs::write(&temporary, bytes).map_err(|error| {
            MeshError::with_context(
                ErrorCode::SystemProxyApplyFailed,
                format!("writing the system proxy journal failed: {error}"),
            )
        })?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&temporary, &path).map_err(|error| {
            MeshError::with_context(
                ErrorCode::SystemProxyApplyFailed,
                format!("replacing the system proxy journal failed: {error}"),
            )
        })
    }

    fn journal_pending(&self) -> bool {
        !matches!(self.journal_path().symlink_metadata(),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound)
    }

    fn load_journal(&self) -> Option<SystemProxyJournal> {
        let meta = self.journal_path().symlink_metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        let bytes = std::fs::read(self.journal_path()).ok()?;
        serde_json::from_slice(&bytes).ok()
    }

    fn delete_journal(&self) -> Result<(), MeshError> {
        match std::fs::remove_file(self.journal_path()) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(MeshError::with_context(
                ErrorCode::SystemProxyRestoreFailed,
                format!("未能清理系统代理恢复记录：{error}"),
            )),
        }
    }
}

impl SystemProxyStatus {
    fn into_result(self) -> Result<Self, MeshError> {
        match self.error.clone() {
            Some(error) if self.state == SystemProxyState::Failed => Err(error),
            _ => Ok(self),
        }
    }
}

fn endpoints_of(snapshot: &SystemProxySnapshot) -> Vec<SystemProxyEndpointView> {
    [
        ("http", &snapshot.web),
        ("https", &snapshot.secure_web),
        ("socks", &snapshot.socks),
    ]
    .into_iter()
    .map(|(protocol, setting)| SystemProxyEndpointView {
        protocol,
        enabled: setting.enabled,
        host: setting.host.clone(),
        port: setting.port,
    })
    .collect()
}

fn describe_endpoints(snapshot: &SystemProxySnapshot) -> String {
    let mut parts = Vec::new();
    if snapshot.web.enabled {
        parts.push(format!("HTTP {}:{}", snapshot.web.host, snapshot.web.port));
    }
    if snapshot.secure_web.enabled {
        parts.push(format!(
            "HTTPS {}:{}",
            snapshot.secure_web.host, snapshot.secure_web.port
        ));
    }
    if snapshot.socks.enabled {
        parts.push(format!(
            "SOCKS {}:{}",
            snapshot.socks.host, snapshot.socks.port
        ));
    }
    if snapshot.auto_proxy.enabled {
        parts.push("PAC".to_owned());
    }
    if snapshot.auto_discovery {
        parts.push("自动发现".to_owned());
    }
    if parts.is_empty() {
        "未启用".to_owned()
    } else {
        parts.join(" · ")
    }
}

pub fn parse_route_interface(text: &str) -> Option<String> {
    text.lines().find_map(|line| {
        line.trim()
            .strip_prefix("interface:")
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    })
}

pub fn parse_active_service(order: &str, interface: &str) -> Option<String> {
    let mut service: Option<String> = None;
    for line in order.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("(*)") {
            service = None;
            continue;
        }
        if trimmed.starts_with('(') && !trimmed.starts_with("(Hardware") {
            if let Some((_, rest)) = trimmed.split_once(')') {
                let name = rest.trim().to_owned();
                service = (!name.is_empty()).then_some(name);
            }
            continue;
        }
        if trimmed.contains("Device:") {
            let device = trimmed
                .split_once("Device:")
                .map(|(_, value)| value.trim().trim_end_matches(')').trim())
                .unwrap_or_default();
            if device == interface {
                return service;
            }
            service = None;
        }
    }
    None
}

pub fn parse_proxy_setting(text: &str) -> ProxySetting {
    let mut setting = ProxySetting::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim().to_ascii_lowercase();
        let value = value.trim();
        match key.as_str() {
            "enabled" => setting.enabled = value.eq_ignore_ascii_case("yes"),
            "server" => setting.host = value.to_owned(),
            "port" => setting.port = value.parse().unwrap_or(0),
            "authenticated proxy enabled" => {
                setting.authenticated = value == "1" || value.eq_ignore_ascii_case("yes")
            }
            _ => {}
        }
    }
    if setting.port == 0 {
        setting.host.clear();
    }
    setting
}

pub fn parse_auto_proxy(text: &str) -> AutoProxySetting {
    let mut setting = AutoProxySetting::default();
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        match key.trim().to_ascii_lowercase().as_str() {
            "url" => setting.url = value.trim().to_owned(),
            "enabled" => setting.enabled = value.trim().eq_ignore_ascii_case("yes"),
            _ => {}
        }
    }
    setting
}

pub fn parse_auto_discovery(text: &str) -> bool {
    text.split_once(':')
        .map(|(_, value)| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "on" | "yes" | "1"
            )
        })
        .unwrap_or(false)
}

pub fn parse_bypass(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .filter(|line| !line.to_ascii_lowercase().starts_with("there aren't"))
        .take(128)
        .map(ToOwned::to_owned)
        .collect()
}

fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| u64::try_from(duration.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn setting(enabled: bool, host: &str, port: u16) -> ProxySetting {
        ProxySetting {
            enabled,
            host: host.to_owned(),
            port,
            authenticated: false,
        }
    }

    fn clean_snapshot() -> SystemProxySnapshot {
        SystemProxySnapshot {
            service: "USB LAN".to_owned(),
            web: ProxySetting::default(),
            secure_web: ProxySetting::default(),
            socks: ProxySetting::default(),
            auto_proxy: AutoProxySetting::default(),
            auto_discovery: false,
            bypass: vec!["127.0.0.1".to_owned()],
        }
    }

    #[test]
    fn parses_networksetup_proxy_output() {
        let setting = parse_proxy_setting(
            "Enabled: Yes\nServer: 127.0.0.1\nPort: 7899\nAuthenticated Proxy Enabled: 0\n",
        );
        assert!(setting.enabled);
        assert_eq!(setting.host, "127.0.0.1");
        assert_eq!(setting.port, 7899);
        assert!(!setting.authenticated);
        assert!(!parse_auto_discovery("Auto Proxy Discovery: Off"));
        assert_eq!(
            parse_auto_proxy("URL: http://pac.local/proxy.pac\nEnabled: Yes\n").url,
            "http://pac.local/proxy.pac"
        );
    }

    #[test]
    fn maps_the_default_interface_to_its_active_service() {
        let order = "(1) USB LAN\n(Hardware Port: USB, Device: en5)\n\n(2) Wi-Fi\n(Hardware Port: Wi-Fi, Device: en0)\n";
        assert_eq!(parse_active_service(order, "en0").as_deref(), Some("Wi-Fi"));
        assert_eq!(
            parse_active_service(order, "en5").as_deref(),
            Some("USB LAN")
        );
        assert_eq!(
            parse_route_interface("route to: default\n  interface: en5\n"),
            Some("en5".to_owned())
        );
        assert_eq!(
            parse_active_service("(*) Old\n(Hardware Port: Old, Device: en9)\n", "en9"),
            None
        );
    }

    struct FakeSetup {
        service: String,
        settings: StdMutex<SystemProxySnapshot>,
        fail_command: StdMutex<Option<String>>,
    }

    impl FakeSetup {
        fn new(snapshot: SystemProxySnapshot) -> Arc<Self> {
            Arc::new(Self {
                service: snapshot.service.clone(),
                settings: StdMutex::new(snapshot),
                fail_command: StdMutex::new(None),
            })
        }

        fn snapshot(&self) -> SystemProxySnapshot {
            self.settings
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone()
        }

        fn maybe_fail(&self, args: &[&str]) -> Result<(), MeshError> {
            let fail = self
                .fail_command
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .clone();
            if fail.as_deref() == args.first().copied() {
                return Err(MeshError::with_context(
                    ErrorCode::SystemProxyApplyFailed,
                    "injected networksetup failure",
                ));
            }
            Ok(())
        }
    }

    impl NetworkSetup for FakeSetup {
        fn run(&self, program: &str, args: &[&str]) -> Result<String, MeshError> {
            if program == "route" {
                return Ok("interface: en5\n".to_owned());
            }
            match args {
                ["-listnetworkserviceorder"] => Ok(format!(
                    "(1) {}\n(Hardware Port: Test, Device: en5)\n",
                    self.service
                )),
                ["-getwebproxy", _] => Ok(proxy_output(&self.snapshot().web)),
                ["-getsecurewebproxy", _] => Ok(proxy_output(&self.snapshot().secure_web)),
                ["-getsocksfirewallproxy", _] => Ok(proxy_output(&self.snapshot().socks)),
                ["-getautoproxyurl", _] => {
                    let snapshot = self.snapshot();
                    Ok(format!(
                        "URL: {}\nEnabled: {}\n",
                        snapshot.auto_proxy.url,
                        if snapshot.auto_proxy.enabled {
                            "Yes"
                        } else {
                            "No"
                        }
                    ))
                }
                ["-getproxyautodiscovery", _] => Ok(format!(
                    "Auto Proxy Discovery: {}\n",
                    if self.snapshot().auto_discovery {
                        "On"
                    } else {
                        "Off"
                    }
                )),
                ["-getproxybypassdomains", _] => {
                    let snapshot = self.snapshot();
                    Ok(if snapshot.bypass.is_empty() {
                        "There aren't any bypass domains set on this network service.\n".to_owned()
                    } else {
                        format!("{}\n", snapshot.bypass.join("\n"))
                    })
                }
                [command, _, host, port] if command.starts_with("-set") => {
                    self.maybe_fail(args)?;
                    let port = port.parse::<u16>().unwrap_or(0);
                    let mut snapshot = self
                        .settings
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    match *command {
                        "-setwebproxy" => snapshot.web = setting(false, host, port),
                        "-setsecurewebproxy" => snapshot.secure_web = setting(false, host, port),
                        "-setsocksfirewallproxy" => snapshot.socks = setting(false, host, port),
                        _ => {}
                    }
                    Ok(String::new())
                }
                [command, _, "on" | "off"] if command.starts_with("-set") => {
                    self.maybe_fail(args)?;
                    let enabled = args[2] == "on";
                    let mut snapshot = self
                        .settings
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                    match *command {
                        "-setwebproxystate" => snapshot.web.enabled = enabled,
                        "-setsecurewebproxystate" => snapshot.secure_web.enabled = enabled,
                        "-setsocksfirewallproxystate" => snapshot.socks.enabled = enabled,
                        "-setautoproxystate" => snapshot.auto_proxy.enabled = enabled,
                        "-setproxyautodiscovery" => snapshot.auto_discovery = enabled,
                        _ => {}
                    }
                    Ok(String::new())
                }
                ["-setautoproxyurl", _, url] => {
                    self.maybe_fail(args)?;
                    self.settings
                        .lock()
                        .unwrap_or_else(|poisoned| poisoned.into_inner())
                        .auto_proxy
                        .url = (*url).to_owned();
                    Ok(String::new())
                }
                _ => Ok(String::new()),
            }
        }
    }

    fn proxy_output(setting: &ProxySetting) -> String {
        format!(
            "Enabled: {}\nServer: {}\nPort: {}\nAuthenticated Proxy Enabled: {}\n",
            if setting.enabled { "Yes" } else { "No" },
            setting.host,
            setting.port,
            if setting.authenticated { "1" } else { "0" }
        )
    }

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("meshvia-system-proxy-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn target() -> ProxyEndpoint {
        ProxyEndpoint {
            host: "127.0.0.1".to_owned(),
            port: 42001,
        }
    }

    #[test]
    fn a_clean_takeover_activates_and_restores_the_snapshot() {
        let fake = FakeSetup::new(clean_snapshot());
        let manager = SystemProxyManager::with_runner(temp_dir("clean"), fake.clone());
        let status = manager.status(Some(target()));
        assert_eq!(status.state, SystemProxyState::Disabled);

        let active = manager.enable(&target(), false).unwrap();
        assert_eq!(active.state, SystemProxyState::Active);
        assert!(active.owned);
        assert_eq!(active.endpoints.iter().filter(|e| e.enabled).count(), 3);
        assert!(fake.snapshot().matches_target(&target()));

        let restored = manager.disable(false).unwrap();
        assert_eq!(restored.state, SystemProxyState::Disabled);
        assert!(fake.snapshot().matches_snapshot(&clean_snapshot()));
        assert!(!manager.journal_path().exists());
    }

    #[test]
    fn an_occupied_proxy_requires_force_and_is_restored_afterwards() {
        let mut occupied = clean_snapshot();
        occupied.web = setting(true, "127.0.0.1", 7899);
        occupied.secure_web = setting(true, "127.0.0.1", 7899);
        occupied.socks = setting(true, "127.0.0.1", 7899);
        let fake = FakeSetup::new(occupied.clone());
        let manager = SystemProxyManager::with_runner(temp_dir("occupied"), fake.clone());
        let status = manager.status(Some(target()));
        assert_eq!(status.state, SystemProxyState::Occupied);

        let error = manager.enable(&target(), false).unwrap_err();
        assert_eq!(error.code, ErrorCode::SystemProxyConflict);
        assert!(fake.snapshot().matches_snapshot(&occupied));

        manager.enable(&target(), true).unwrap();
        assert!(fake.snapshot().matches_target(&target()));
        manager.disable(false).unwrap();
        assert!(fake.snapshot().matches_snapshot(&occupied));
    }

    #[test]
    fn an_external_change_is_not_overwritten_without_force() {
        let fake = FakeSetup::new(clean_snapshot());
        let manager = SystemProxyManager::with_runner(temp_dir("drift"), fake.clone());
        manager.enable(&target(), false).unwrap();
        {
            let mut settings = fake
                .settings
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            settings.web = setting(true, "127.0.0.1", 7899);
            settings.secure_web = setting(true, "127.0.0.1", 7899);
            settings.socks = setting(true, "127.0.0.1", 7899);
        }
        let status = manager.status(Some(target()));
        assert_eq!(status.state, SystemProxyState::Overridden);
        let error = manager.disable(false).unwrap_err();
        assert_eq!(error.code, ErrorCode::SystemProxyConflict);
        assert_eq!(manager.status(Some(target())).endpoints[0].port, 7899);
        manager.disable(true).unwrap();
        assert!(fake.snapshot().matches_snapshot(&clean_snapshot()));
    }

    #[test]
    fn shutdown_restores_the_snapshot_and_clears_the_journal() {
        let fake = FakeSetup::new(clean_snapshot());
        let manager = SystemProxyManager::with_runner(temp_dir("shutdown-ok"), fake.clone());
        manager.enable(&target(), false).unwrap();
        assert!(manager.journal_path().exists());

        let outcome = manager.shutdown();
        assert!(outcome.attempted);
        assert!(outcome.restored);
        assert!(!outcome.pending_restore);
        assert!(fake.snapshot().matches_snapshot(&clean_snapshot()));
        assert!(!manager.journal_path().exists());
        // A second quit path must not restore twice.
        let again = manager.shutdown();
        assert!(!again.attempted);
        assert!(!again.pending_restore);
    }

    #[test]
    fn a_failed_exit_restore_keeps_the_journal_for_the_next_launch() {
        let fake = FakeSetup::new(clean_snapshot());
        let manager = SystemProxyManager::with_runner(temp_dir("shutdown-fail"), fake.clone());
        manager.enable(&target(), false).unwrap();
        *fake
            .fail_command
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some("-setwebproxystate".to_owned());

        let outcome = manager.shutdown();
        assert!(outcome.attempted);
        assert!(!outcome.restored);
        assert!(outcome.pending_restore);
        assert!(outcome.error.is_some());
        assert!(manager.journal_path().exists(), "the journal is evidence");
        assert!(manager.status(Some(target())).pending_restore);
    }

    #[test]
    fn a_third_party_change_during_takeover_survives_the_exit() {
        let fake = FakeSetup::new(clean_snapshot());
        let manager = SystemProxyManager::with_runner(temp_dir("shutdown-drift"), fake.clone());
        manager.enable(&target(), false).unwrap();
        {
            let mut settings = fake
                .settings
                .lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner());
            settings.web = setting(true, "127.0.0.1", 7899);
            settings.secure_web = setting(true, "127.0.0.1", 7899);
            settings.socks = setting(true, "127.0.0.1", 7899);
        }
        let outcome = manager.shutdown();
        assert!(outcome.attempted);
        assert!(!outcome.restored);
        assert!(
            outcome.pending_restore,
            "the journal is kept as evidence of the drift"
        );
        let snapshot = fake.snapshot();
        assert_eq!(snapshot.web.port, 7899);
        assert_eq!(snapshot.socks.port, 7899);
        assert!(!snapshot.matches_snapshot(&clean_snapshot()));
    }

    #[test]
    fn shutdown_without_a_takeover_is_a_no_op() {
        let fake = FakeSetup::new(clean_snapshot());
        let manager = SystemProxyManager::with_runner(temp_dir("shutdown-idle"), fake.clone());
        let outcome = manager.shutdown();
        assert!(!outcome.attempted);
        assert!(!outcome.restored);
        assert!(!outcome.pending_restore);
        assert!(fake.snapshot().matches_snapshot(&clean_snapshot()));
    }

    #[test]
    fn a_failed_apply_rolls_back_and_removes_the_journal() {
        let fake = FakeSetup::new(clean_snapshot());
        *fake
            .fail_command
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) =
            Some("-setsecurewebproxystate".to_owned());
        let manager = SystemProxyManager::with_runner(temp_dir("failure"), fake.clone());
        let error = manager.enable(&target(), false).unwrap_err();
        assert_eq!(error.code, ErrorCode::SystemProxyApplyFailed);
        // The same command also fails during rollback, so the journal is kept
        // with rollback_failed for recovery instead of claiming a clean undo.
        assert!(manager.journal_path().exists());
        let journal: serde_json::Value =
            serde_json::from_slice(&std::fs::read(manager.journal_path()).unwrap()).unwrap();
        assert_eq!(journal["stage"], "rollback_failed");
        assert_eq!(journal["ownership"], OWNERSHIP);
        assert!(!journal["txn_id"].as_str().unwrap_or("").is_empty());
        assert_eq!(journal["owner_pid"], std::process::id());

        // Once the platform write succeeds again, recovery rolls back the
        // partial takeover from the retained journal.
        *fake
            .fail_command
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner()) = None;
        manager.recover();
        assert!(fake.snapshot().matches_snapshot(&clean_snapshot()));
        assert!(!manager.journal_path().exists());
    }

    #[test]
    fn partial_retarget_restores_previous_listener_before_returning_error() {
        let fake = FakeSetup::new(clean_snapshot());
        let manager = SystemProxyManager::with_runner(temp_dir("retarget-partial"), fake.clone());
        manager.enable(&target(), false).unwrap();
        let journal = manager.load_journal().unwrap();
        *fake.fail_command.lock().unwrap() = Some("-setsecurewebproxy".into());
        let moved = ProxyEndpoint {
            port: target().port + 1,
            ..target()
        };
        assert!(manager.enable(&moved, true).is_err());
        assert!(fake.snapshot().matches_target(&target()));
        assert_eq!(manager.load_journal().unwrap(), journal);
        assert!(manager.shutdown().restored);
    }

    #[test]
    fn retarget_does_not_reclaim_external_or_authenticated_settings() {
        let fake = FakeSetup::new(clean_snapshot());
        let manager = SystemProxyManager::with_runner(temp_dir("retarget-drift"), fake.clone());
        manager.enable(&target(), false).unwrap();
        fake.settings.lock().unwrap().socks.authenticated = true;
        let drift = fake.snapshot();
        let moved = ProxyEndpoint {
            port: target().port + 1,
            ..target()
        };
        assert!(manager.enable(&moved, true).is_err());
        assert!(manager.enable(&target(), false).is_err());
        assert!(!manager.status(None).owned);
        assert!(manager.disable(true).is_err());
        assert_eq!(fake.snapshot().socks, drift.socks);
    }

    #[test]
    fn unreadable_journal_blocks_new_takeover_without_replacing_evidence() {
        let fake = FakeSetup::new(clean_snapshot());
        let dir = temp_dir("broken-journal");
        std::fs::create_dir_all(&dir).unwrap();
        let manager = SystemProxyManager::with_runner(&dir, fake.clone());
        std::fs::write(manager.journal_path(), b"{broken").unwrap();
        manager.recover();
        let result = manager.enable(&target(), true);
        assert!(result.is_err());
        assert_eq!(std::fs::read(manager.journal_path()).unwrap(), b"{broken");
        assert!(manager.status(None).recovery_pending);
        assert_eq!(fake.snapshot(), clean_snapshot());
    }

    #[test]
    fn incomplete_recovery_lock_cannot_be_stolen() {
        let dir = temp_dir("lock-initializing");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join(RECOVERY_LOCK_FILE);
        std::fs::write(&path, b"").unwrap();
        assert!(RecoveryLock::acquire(&dir).is_none());
        assert_eq!(std::fs::read(path).unwrap(), b"");
    }

    #[test]
    fn failed_journal_removal_never_reports_clean_shutdown() {
        let fake = FakeSetup::new(clean_snapshot());
        let manager = SystemProxyManager::with_runner(temp_dir("journal-remove"), fake.clone());
        manager.enable(&target(), false).unwrap();
        std::fs::remove_file(manager.journal_path()).unwrap();
        std::fs::create_dir(manager.journal_path()).unwrap();
        let result = manager.shutdown();
        assert!(!result.restored && result.pending_restore && result.error.is_some());
        assert!(manager.journal_path().is_dir());
    }

    #[test]
    fn recovery_retries_only_unfinished_protocols() {
        let fake = FakeSetup::new(clean_snapshot());
        let dir = temp_dir("partial-retry");
        let manager = SystemProxyManager::with_runner(&dir, fake.clone());
        manager.enable(&target(), false).unwrap();
        *fake.fail_command.lock().unwrap() = Some("-setsecurewebproxystate".into());
        assert!(!manager.shutdown().restored);
        assert!(!fake.snapshot().web.enabled);
        assert!(fake.snapshot().secure_web.enabled);
        *fake.fail_command.lock().unwrap() = Some("-setwebproxystate".into());
        let next = SystemProxyManager::with_runner(&dir, fake.clone());
        next.recover();
        assert!(fake.snapshot().matches_snapshot(&clean_snapshot()));
        assert!(!next.journal_path().exists());
    }

    #[test]
    fn recovery_preserves_external_fields_even_after_rollback_failure() {
        let fake = FakeSetup::new(clean_snapshot());
        let dir = temp_dir("rollback-drift");
        let manager = SystemProxyManager::with_runner(&dir, fake.clone());
        manager.enable(&target(), false).unwrap();
        let mut journal = manager.load_journal().unwrap();
        journal.stage = "rollback_failed".into();
        manager.write_journal(&journal).unwrap();
        let external = setting(true, "other.example", 8090);
        {
            let mut s = fake.settings.lock().unwrap();
            s.web = external.clone();
            s.auto_proxy.url = "https://other.example/new.pac".into();
            s.auto_proxy.enabled = true;
        }
        let next = SystemProxyManager::with_runner(&dir, fake.clone());
        next.recover();
        let s = fake.snapshot();
        assert_eq!(s.web, external);
        assert!(s.auto_proxy.enabled);
        assert_eq!(s.auto_proxy.url, "https://other.example/new.pac");
        assert!(!s.secure_web.enabled && !s.socks.enabled);
        assert_eq!(next.load_journal().unwrap().stage, "conflict");
    }

    #[test]
    fn recovery_rejects_foreign_journal_and_service_changes() {
        for case in ["foreign", "service"] {
            let fake = FakeSetup::new(clean_snapshot());
            let dir = temp_dir(case);
            let manager = SystemProxyManager::with_runner(&dir, fake.clone());
            manager.enable(&target(), false).unwrap();
            let mut journal = manager.load_journal().unwrap();
            if case == "foreign" {
                journal.ownership = "other.product".into();
            } else {
                journal.snapshot.service = "different service".into();
            }
            manager.write_journal(&journal).unwrap();
            let next = SystemProxyManager::with_runner(&dir, fake.clone());
            next.recover();
            assert!(fake.snapshot().matches_target(&target()), "{case}");
            assert!(next.journal_path().exists());
            assert!(next.recovery_note().is_some());
        }
    }

    #[test]
    fn shutdown_keeps_changed_pac_url_and_cleans_owned_proxies() {
        let mut original = clean_snapshot();
        original.auto_proxy.url = "https://before.example/a.pac".into();
        let fake = FakeSetup::new(original);
        let manager = SystemProxyManager::with_runner(temp_dir("pac-drift"), fake.clone());
        manager.enable(&target(), false).unwrap();
        fake.settings.lock().unwrap().auto_proxy.url = "https://after.example/b.pac".into();
        let result = manager.shutdown();
        let s = fake.snapshot();
        assert_eq!(s.auto_proxy.url, "https://after.example/b.pac");
        assert!(!s.web.enabled && !s.secure_web.enabled && !s.socks.enabled);
        assert!(result.pending_restore && !result.restored);
    }

    #[test]
    fn authenticated_occupants_are_not_overwritten() {
        let mut occupied = clean_snapshot();
        occupied.web = ProxySetting {
            enabled: true,
            host: "127.0.0.1".to_owned(),
            port: 7899,
            authenticated: true,
        };
        let fake = FakeSetup::new(occupied.clone());
        let manager = SystemProxyManager::with_runner(temp_dir("auth"), fake.clone());
        let error = manager.enable(&target(), true).unwrap_err();
        assert_eq!(error.code, ErrorCode::SystemProxyApplyFailed);
        assert!(fake.snapshot().matches_snapshot(&occupied));
    }

    #[test]
    fn an_empty_bypass_list_is_parsed_as_empty() {
        assert!(
            parse_bypass("There aren't any bypass domains set on this network service.\n")
                .is_empty()
        );
        assert_eq!(
            parse_bypass("127.0.0.1\n*.local\n"),
            vec!["127.0.0.1", "*.local"]
        );
    }

    #[test]
    fn secrets_are_stored_in_the_platform_store_not_the_journal() {
        // The journal contains only settings and a loopback target. This test
        // documents the invariant with a realistic snapshot.
        let journal = new_journal(clean_snapshot(), target(), "test");
        let json = serde_json::to_string(&journal).unwrap();
        assert!(!json.to_ascii_lowercase().contains("password"));
        assert!(!json.contains("Bearer"));
    }
    #[test]
    fn journal_records_transaction_identity_and_recovery_stage() {
        let fake = FakeSetup::new(clean_snapshot());
        let dir = temp_dir("journal-id");
        let manager = SystemProxyManager::with_runner(&dir, fake.clone());
        manager.enable(&target(), false).unwrap();
        let journal: serde_json::Value =
            serde_json::from_slice(&std::fs::read(manager.journal_path()).unwrap()).unwrap();
        assert_eq!(journal["stage"], "applied");
        assert_eq!(journal["ownership"], OWNERSHIP);
        assert_eq!(journal["owner_pid"], std::process::id());
        let started = journal["owner_started_us"].as_u64().unwrap_or(0);
        if let Some(expected) = process_start_identity(std::process::id()) {
            assert_eq!(started, expected);
        }
        assert!(journal["txn_id"].as_str().unwrap_or("").starts_with("sp-"));
        assert_eq!(journal["snapshot"]["service"], clean_snapshot().service);
        assert_eq!(journal["target"]["port"], target().port);
        manager.shutdown();
        assert!(!manager.journal_path().exists());
    }

    #[test]
    fn a_live_recovery_lock_defers_concurrent_recovery() {
        let fake = FakeSetup::new(clean_snapshot());
        let dir = temp_dir("recovery-lock");
        let manager = SystemProxyManager::with_runner(&dir, fake.clone());
        manager.enable(&target(), false).unwrap();
        // Simulate a crash: journal remains, proxy still points at target.
        let lock_path = dir.join(RECOVERY_LOCK_FILE);
        let pid = std::process::id();
        let started = process_start_identity(pid).unwrap_or(0);
        std::fs::write(&lock_path, format!("{pid}:{started}")).unwrap();

        let second = SystemProxyManager::with_runner(&dir, fake.clone());
        assert!(!second.recover());
        assert!(
            second.journal_path().exists(),
            "journal kept while lock is live"
        );
        assert!(fake.snapshot().matches_target(&target()));
        assert!(second
            .recovery_note()
            .is_some_and(|note| note.contains("正在进行")));

        // A stale lock from a dead owner is reclaimed and recovery proceeds.
        std::fs::write(&lock_path, "999999:1").unwrap();
        assert!(second.recover());
        assert!(fake.snapshot().matches_snapshot(&clean_snapshot()));
        assert!(!second.journal_path().exists());
        assert!(!lock_path.exists());
    }

    #[test]
    fn process_identity_distinguishes_a_reused_pid() {
        let pid = std::process::id();
        let started = process_start_identity(pid).expect("current process identity");
        assert!(same_process_alive(pid, started));
        assert!(!same_process_alive(pid, started + 1));
        assert!(!same_process_alive(999_999, started));
    }
}
