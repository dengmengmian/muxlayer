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

/// Classify the native TUN helper from real host evidence. Installed files,
/// helper responses and on-disk equality are independent facts; a running
/// process alone never proves that the installed helper matches this build.
pub fn classify_helper_availability(
    status_ok: bool,
    status_version: Option<u16>,
    bundled_present: bool,
    installed_present: bool,
    installed_matches_bundled: Option<bool>,
) -> NativeTunHelperAvailability {
    let protocol_version = muxlayer_native_tun::NATIVE_TUN_VERSION;
    let (state, installable, detail) = if !bundled_present {
        (
            "unavailable",
            false,
            Some("当前应用未内置原生 TUN 网络服务，请使用完整签名的安装包".to_owned()),
        )
    } else if !installed_present {
        ("not_installed", true, None)
    } else if status_ok && status_version != Some(protocol_version) {
        (
            "version_mismatch",
            true,
            Some("已安装的网络服务协议版本与当前应用不一致，请重新安装".to_owned()),
        )
    } else if installed_matches_bundled == Some(false) {
        (
            "version_mismatch",
            true,
            Some("已安装的网络服务与当前应用版本不一致，请重新安装".to_owned()),
        )
    } else if status_ok {
        ("ready", false, None)
    } else {
        (
            "unavailable",
            true,
            Some("已安装的网络服务当前未响应，请重新安装或检查系统服务".to_owned()),
        )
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

/// Compare the bundled and installed helper bytes without following symlinks.
/// `None` means the comparison could not be completed safely.
pub fn helper_files_match(bundled: &std::path::Path, installed: &std::path::Path) -> Option<bool> {
    use sha2::{Digest, Sha256};
    fn digest(path: &std::path::Path) -> Option<[u8; 32]> {
        let meta = std::fs::symlink_metadata(path).ok()?;
        if !meta.file_type().is_file() || meta.len() > 64 * 1024 * 1024 {
            return None;
        }
        let mut file = std::fs::File::open(path).ok()?;
        let mut hasher = Sha256::new();
        std::io::copy(&mut file, &mut hasher).ok()?;
        let bytes = hasher.finalize();
        let mut out = [0u8; 32];
        out.copy_from_slice(&bytes);
        Some(out)
    }
    Some(digest(bundled)? == digest(installed)?)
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

/// Waits until the helper reports no active session (its conditional cleanup
/// finished). A conflict keeps the helper active/journal-pending and is
/// surfaced as an error instead of being reported as a successful stop.
pub async fn wait_helper_stopped(
    client: &HelperClient,
    timeout: Duration,
) -> NetworkResult<HelperStatus> {
    let deadline = tokio::time::Instant::now() + timeout;
    loop {
        let status = helper_status(client).await?;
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
mod stopping_tests {
    use super::*;
    use async_trait::async_trait;
    use meshvia_gateway::runtime::{GatewayOptions, SecretResolver};
    use meshvia_types::ErrorCode;
    use muxlayer_native_tun::config::{NativeTunAddress, NativeTunConfig};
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

    #[test]
    fn missing_installed_helper_with_bundled_binary_is_installable() {
        let state = classify_helper_availability(false, None, true, false, None);
        assert_eq!(state.state, "not_installed");
        assert!(state.installable);
        assert!(state.bundled_present);
        assert!(!state.installed_present);
    }

    #[test]
    fn running_helper_with_matching_identity_is_ready() {
        let state = classify_helper_availability(
            true,
            Some(muxlayer_native_tun::NATIVE_TUN_VERSION),
            true,
            true,
            Some(true),
        );
        assert_eq!(state.state, "ready");
        assert!(!state.installable);
    }

    #[test]
    fn installed_helper_hash_or_protocol_mismatch_is_reported_truthfully() {
        let by_hash = classify_helper_availability(true, Some(2), true, true, Some(false));
        assert_eq!(by_hash.state, "version_mismatch");
        assert!(by_hash.installable);

        let by_version = classify_helper_availability(
            true,
            Some(muxlayer_native_tun::NATIVE_TUN_VERSION.wrapping_sub(1)),
            true,
            true,
            Some(true),
        );
        assert_eq!(by_version.state, "version_mismatch");
        assert!(by_version.installable);

        let missing_registration =
            classify_helper_availability(false, None, true, true, Some(false));
        assert_eq!(missing_registration.state, "version_mismatch");
    }

    #[test]
    fn missing_bundled_helper_is_never_installable_from_this_build() {
        let state = classify_helper_availability(false, None, false, false, None);
        assert_eq!(state.state, "unavailable");
        assert!(!state.installable);
        assert!(state.detail.is_some());
    }

    #[test]
    fn installed_matching_helper_that_is_not_responding_is_unavailable_and_repairable() {
        let state = classify_helper_availability(false, None, true, true, Some(true));
        assert_eq!(state.state, "unavailable");
        assert!(state.installable);
    }
}
