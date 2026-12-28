//! Non-Unix placeholder for the macOS Exit platform helper client.

use std::net::Ipv4Addr;
use std::path::PathBuf;

use meshvia_gateway::exit_platform::{
    ExitActivateRequest, ExitCapabilitiesView, ExitDiagnosticsView, ExitReleaseMode,
    ExitRenewRequest, ExitStatusView, PhysicalEgressView,
};
use meshvia_types::{ErrorCode, MeshError};
use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
pub struct ExitPlatformView {
    pub helper_reachable: bool,
    pub exit_supported: bool,
    pub controller_trust_configured: bool,
    pub forwarding_enabled: bool,
    pub pf_available: bool,
    pub physical_interfaces: Vec<PhysicalEgressView>,
    pub dns_servers: Vec<Ipv4Addr>,
    pub blocked: bool,
    pub blocked_reason: Option<String>,
    pub ipc_version: u16,
    pub active: Option<ExitStatusView>,
    pub limitations: Vec<String>,
    pub detail: String,
}

impl ExitPlatformView {
    pub fn unavailable(detail: String) -> Self {
        Self {
            helper_reachable: false,
            exit_supported: false,
            controller_trust_configured: false,
            forwarding_enabled: false,
            pf_available: false,
            physical_interfaces: Vec::new(),
            dns_servers: Vec::new(),
            blocked: false,
            blocked_reason: None,
            ipc_version: 0,
            active: None,
            limitations: vec![detail.clone()],
            detail,
        }
    }
}

fn unsupported() -> MeshError {
    MeshError::with_context(
        ErrorCode::PlatformUnsupported,
        "the Exit platform helper is only available on macOS",
    )
}

#[derive(Debug, Clone)]
pub struct ExitPlatformClient {
    socket: PathBuf,
}

impl ExitPlatformClient {
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
        }
    }

    pub fn from_env() -> Self {
        Self::new(crate::tun_broker::default_socket_path())
    }

    pub async fn view(&self) -> ExitPlatformView {
        ExitPlatformView::unavailable(format!(
            "{}: {}",
            ErrorCode::PlatformUnsupported.name(),
            "the Exit platform helper is only available on macOS"
        ))
    }

    pub async fn capabilities(&self) -> Result<ExitCapabilitiesView, MeshError> {
        let _ = &self.socket;
        Err(unsupported())
    }

    pub async fn status(&self) -> Result<Option<ExitStatusView>, MeshError> {
        Err(unsupported())
    }

    pub async fn diagnostics(&self) -> Result<ExitDiagnosticsView, MeshError> {
        Err(unsupported())
    }

    pub async fn activate(&self, _request: &ExitActivateRequest) -> Result<ActiveExit, MeshError> {
        Err(unsupported())
    }

    pub async fn deactivate(
        &self,
        _activation_id: Option<u64>,
        _mode: ExitReleaseMode,
    ) -> Result<(), MeshError> {
        Err(unsupported())
    }
}

pub struct ActiveExit {
    pub status: ExitStatusView,
}

impl ActiveExit {
    pub async fn renew(
        &mut self,
        _request: &ExitRenewRequest,
    ) -> Result<ExitStatusView, MeshError> {
        Err(unsupported())
    }
}

impl std::fmt::Debug for ActiveExit {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("ActiveExit")
            .field("status", &self.status)
            .finish()
    }
}
