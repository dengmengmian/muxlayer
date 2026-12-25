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
        match tokio::time::timeout(Duration::from_secs(5), self.task).await {
            Ok(Ok(result)) => result,
            Ok(Err(error)) => Err(MeshError::with_context(
                ErrorCode::TaskJoinFailed,
                format!("native TUN data-plane task failed: {error}"),
            )),
            Err(_) => Err(MeshError::with_context(
                ErrorCode::PlatformTimeout,
                "native TUN data-plane task did not stop in time",
            )),
        }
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
