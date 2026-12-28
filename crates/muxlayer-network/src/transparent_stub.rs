//! Non-Unix placeholder for the macOS transparent app proxy bridge.
//!
//! The transparent app proxy system extension is macOS-only. Windows builds
//! keep the surrounding Network Center types so the desktop shell compiles
//! and reports the bridge as unsupported.

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use crate::error::{NetworkError, NetworkResult};
use crate::service::{TransparentBridgeHandle, TransparentBridgeSnapshot};

pub const TRANSPARENT_IPC_VERSION: u16 = 1;
pub const DEFAULT_TRANSPARENT_PEER_REQUIREMENT: &str = "identifier \"com.mengmian.agentgate.transparent\" and anchor apple generic and certificate leaf[subject.OU] = \"2X563CM9Y5\"";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransparentBridgeOptions {
    pub peer_requirement: Option<String>,
    pub tun_bypass_interface: Option<String>,
}

impl TransparentBridgeOptions {
    pub fn production_default() -> Self {
        let requirement = std::env::var("MUXLAYER_TRANSPARENT_PEER_REQUIREMENT")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
            .unwrap_or_else(|| DEFAULT_TRANSPARENT_PEER_REQUIREMENT.to_owned());
        let tun_bypass_interface = std::env::var("MUXLAYER_TUN_BYPASS_INTERFACE")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty());
        Self {
            peer_requirement: Some(requirement),
            tun_bypass_interface,
        }
    }
}

impl Default for TransparentBridgeOptions {
    fn default() -> Self {
        Self::production_default()
    }
}

pub const fn platform_supported() -> bool {
    false
}

pub(crate) fn spawn_bridge(
    _runtime: Arc<meshvia_gateway::runtime::GatewayRuntime>,
    _state_dir: &Path,
    _options: TransparentBridgeOptions,
) -> NetworkResult<TransparentBridgeHandle> {
    Err(NetworkError::new(
        "platform_unsupported",
        "当前平台不支持 macOS 透明应用代理桥接",
    ))
}

pub(crate) async fn stop_bridge(handle: TransparentBridgeHandle) {
    handle.cancel.cancel();
    let mut task = handle.task;
    if tokio::time::timeout(Duration::from_secs(3), &mut task)
        .await
        .is_err()
    {
        task.abort();
    }
    let _ = std::fs::remove_file(&handle.socket_path);
    let _ = std::fs::remove_file(&handle.token_path);
    if let Some(dir) = handle.cleanup_dir.as_deref() {
        let _ = std::fs::remove_dir(dir);
    }
}

pub(crate) fn bridge_snapshot(handle: &TransparentBridgeHandle) -> TransparentBridgeSnapshot {
    let tun_stats = handle
        .tun_plane
        .lock()
        .ok()
        .and_then(|slot| slot.as_ref().map(|plane| plane.stats()));
    TransparentBridgeSnapshot {
        running: true,
        socket_path: Some(handle.info.socket_path.clone()),
        token_path: Some(handle.info.token_path.clone()),
        connected_clients: handle.connected.load(std::sync::atomic::Ordering::SeqCst),
        peer_requirement_configured: handle.peer_requirement_configured,
        tun_stats,
    }
}
