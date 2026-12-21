//! Client for the privileged macOS Exit platform helper.
//!
//! This module only asks the helper; it never derives "forwarding works" from
//! a grant. An activation is held by an open control connection: dropping
//! `ActiveExit` (or a desktop crash) makes the helper release forwarding, PF
//! state and routes.

use meshvia_gateway::exit_platform::{
    ExitActivateRequest, ExitCapabilitiesView, ExitDiagnosticsView, ExitReleaseMode,
    ExitRenewRequest, ExitStatusView, PhysicalEgressView,
};
use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::UnixStream;

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);
const MAX_REPLY: usize = 256 * 1024;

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
    /// IPC version reported by the helper. Older helpers accept version 2 and
    /// do not understand the full-tunnel fields; the desktop must not send a
    /// newer version to them.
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
        match self.capabilities().await {
            Ok(capabilities) => {
                let active = self.status().await.ok().flatten();
                ExitPlatformView {
                    helper_reachable: true,
                    exit_supported: capabilities.exit_supported,
                    controller_trust_configured: capabilities.controller_trust_configured,
                    forwarding_enabled: capabilities.forwarding_enabled,
                    pf_available: capabilities.pf_available,
                    physical_interfaces: capabilities.physical_interfaces,
                    dns_servers: capabilities.dns_servers,
                    blocked: capabilities.blocked,
                    blocked_reason: capabilities.blocked_reason,
                    ipc_version: capabilities.ipc_version,
                    active,
                    limitations: capabilities.limitations,
                    detail: String::new(),
                }
            }
            Err(error) => ExitPlatformView::unavailable(format!(
                "{}: {}",
                error.code.name(),
                error.context.clone().unwrap_or_default()
            )),
        }
    }

    pub async fn capabilities(&self) -> Result<ExitCapabilitiesView, MeshError> {
        let reply = self
            .request(&serde_json::json!({ "op": "exit_capabilities" }))
            .await?;
        reply.capabilities.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidFrame,
                "the helper did not return exit capabilities",
            )
        })
    }

    pub async fn status(&self) -> Result<Option<ExitStatusView>, MeshError> {
        let reply = self
            .request(&serde_json::json!({ "op": "exit_status" }))
            .await?;
        Ok(reply.exit_status)
    }

    /// Read-only PF/forwarding/tunnel snapshot from the helper. This is
    /// observation for diagnostics; it never grants or activates anything.
    pub async fn diagnostics(&self) -> Result<ExitDiagnosticsView, MeshError> {
        let reply = self
            .request(&serde_json::json!({ "op": "exit_diagnostics" }))
            .await?;
        reply.diagnostics.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidFrame,
                "the helper did not return exit diagnostics",
            )
        })
    }

    /// Activate the provider or consumer resources. The returned value owns
    /// the control connection; keep it alive for as long as forwarding should
    /// stay active.
    pub async fn activate(&self, request: &ExitActivateRequest) -> Result<ActiveExit, MeshError> {
        let mut stream = self.connect().await?;
        let payload = serde_json::json!({ "op": "exit_activate", "request": request });
        write_request(&mut stream, &payload).await?;
        let reply = read_reply(&mut stream).await?;
        if !reply.ok {
            return Err(reply
                .error
                .unwrap_or_else(|| MeshError::new(ErrorCode::PlatformUnsupported)));
        }
        let status = reply.exit_status.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidFrame,
                "activation succeeded without a status",
            )
        })?;
        Ok(ActiveExit {
            _stream: stream,
            status,
        })
    }
    /// Release the helper activation. When `activation_id` is set, only that
    /// exact activation is released; a late stop from a replaced tunnel must
    /// not tear down the new data plane. `mode` distinguishes a user stop
    /// (restore the original path) from a fail-closed recovery release.
    pub async fn deactivate(
        &self,
        activation_id: Option<u64>,
        mode: ExitReleaseMode,
    ) -> Result<(), MeshError> {
        // Version 2 helpers model deactivate as a unit request; sending the
        // newer fields can make serde reject the request. Activation id 0 is
        // the default for a status from such a helper.
        let legacy = activation_id.is_none() || activation_id == Some(0);
        let payload = if legacy {
            serde_json::json!({ "op": "exit_deactivate" })
        } else {
            serde_json::json!({
                "op": "exit_deactivate",
                "activation_id": activation_id,
                "mode": mode,
            })
        };
        let reply = self.request(&payload).await?;
        if reply.ok {
            Ok(())
        } else {
            Err(reply
                .error
                .unwrap_or_else(|| MeshError::new(ErrorCode::RouteRevertFailed)))
        }
    }

    async fn request(&self, payload: &serde_json::Value) -> Result<Reply, MeshError> {
        let mut stream = self.connect().await?;
        write_request(&mut stream, payload).await?;
        read_reply(&mut stream).await
    }

    async fn connect(&self) -> Result<UnixStream, MeshError> {
        tokio::time::timeout(REQUEST_TIMEOUT, UnixStream::connect(&self.socket))
            .await
            .map_err(|_| {
                MeshError::with_context(
                    ErrorCode::NativeHostUnavailable,
                    format!("connecting to {} timed out", self.socket.display()),
                )
            })?
            .map_err(|error| {
                MeshError::with_context(
                    ErrorCode::NativeHostUnavailable,
                    format!(
                        "connecting to {} failed: {error}; install the MeshVia helper",
                        self.socket.display()
                    ),
                )
            })
    }
}

/// A live activation. Dropping it closes the control socket so the helper
/// cleans forwarding, PF state and routes without a cooperative stop.
pub struct ActiveExit {
    _stream: UnixStream,
    pub status: ExitStatusView,
}

impl ActiveExit {
    /// Send a controller-signed renewal over the activation connection. The
    /// helper verifies it independently and extends its own expiry deadline;
    /// this client never treats a controller response as proof by itself.
    pub async fn renew(&mut self, request: &ExitRenewRequest) -> Result<ExitStatusView, MeshError> {
        let payload = serde_json::json!({ "op": "exit_renew", "request": request });
        write_request(&mut self._stream, &payload).await?;
        let reply = read_reply(&mut self._stream).await?;
        if !reply.ok {
            return Err(reply
                .error
                .unwrap_or_else(|| MeshError::new(ErrorCode::PlatformUnsupported)));
        }
        let status = reply.exit_status.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::InvalidFrame,
                "renewal succeeded without a status",
            )
        })?;
        self.status = status.clone();
        Ok(status)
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

#[derive(Debug, Deserialize)]
struct Reply {
    ok: bool,
    #[serde(default)]
    error: Option<MeshError>,
    #[serde(default)]
    capabilities: Option<ExitCapabilitiesView>,
    #[serde(default)]
    exit_status: Option<ExitStatusView>,
    #[serde(default)]
    diagnostics: Option<ExitDiagnosticsView>,
}

async fn write_request(
    stream: &mut UnixStream,
    payload: &serde_json::Value,
) -> Result<(), MeshError> {
    let mut line = serde_json::to_vec(payload)
        .map_err(|error| MeshError::with_context(ErrorCode::InternalError, error.to_string()))?;
    line.push(b'\n');
    stream
        .write_all(&line)
        .await
        .map_err(|error| MeshError::with_context(ErrorCode::PlatformIo, error.to_string()))
}

async fn read_reply(stream: &mut UnixStream) -> Result<Reply, MeshError> {
    let mut buffer = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let count = stream.read(&mut byte).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("helper reply failed: {error}"),
            )
        })?;
        if count == 0 {
            return Err(MeshError::with_context(
                ErrorCode::PlatformClosed,
                "helper closed before replying",
            ));
        }
        if byte[0] == b'\n' {
            break;
        }
        buffer.push(byte[0]);
        if buffer.len() > MAX_REPLY {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
    }
    serde_json::from_slice(&buffer)
        .map_err(|error| MeshError::with_context(ErrorCode::InvalidFrame, error.to_string()))
}
