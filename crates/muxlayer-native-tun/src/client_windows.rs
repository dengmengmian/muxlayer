//! Windows placeholder for the native TUN helper client.
//!
//! The native utun helper is a Darwin-only backend. The desktop shell still
//! compiles the network center on Windows and reports the feature as
//! unavailable instead of exposing the helper IPC surface.

use std::path::{Path, PathBuf};

use meshvia_types::{ErrorCode, MeshError};

use crate::config::NativeTunConfig;
use crate::protocol::{HelperStatus, OpenInfo};

pub const DEFAULT_SOCKET_PATH: &str = "/var/run/muxlayer/tun.sock";
pub const HELPER_STATUS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
pub const HELPER_OPEN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

fn unsupported() -> MeshError {
    MeshError::with_context(
        ErrorCode::PlatformUnsupported,
        "native TUN helper is not supported on this platform",
    )
}

pub fn default_socket_path() -> PathBuf {
    std::env::var_os("MUXLAYER_TUN_HELPER_SOCKET")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| PathBuf::from(DEFAULT_SOCKET_PATH))
}

#[derive(Debug, Clone)]
pub struct HelperClient {
    socket: PathBuf,
}

impl HelperClient {
    pub fn new(socket: impl Into<PathBuf>) -> Self {
        Self {
            socket: socket.into(),
        }
    }

    pub fn from_env() -> Self {
        Self::new(default_socket_path())
    }

    pub fn socket_path(&self) -> &Path {
        &self.socket
    }

    pub async fn status(&self) -> Result<HelperStatus, MeshError> {
        Err(unsupported())
    }

    pub async fn open(
        &self,
        _config: NativeTunConfig,
    ) -> Result<(NativeTunConnection, OpenInfo), MeshError> {
        Err(unsupported())
    }
}

#[derive(Debug)]
pub struct NativeTunConnection;

impl NativeTunConnection {
    pub fn into_split(self) -> (NativeTunReader, NativeTunWriter) {
        (NativeTunReader, NativeTunWriter)
    }

    pub async fn read_packet(&mut self) -> Result<Option<Vec<u8>>, MeshError> {
        Err(unsupported())
    }

    pub async fn write_packet(&mut self, _packet: &[u8]) -> Result<(), MeshError> {
        Err(unsupported())
    }
}

pub struct NativeTunReader;

impl NativeTunReader {
    pub async fn read_packet(&mut self) -> Result<Option<Vec<u8>>, MeshError> {
        Err(unsupported())
    }
}

pub struct NativeTunWriter;

impl NativeTunWriter {
    pub async fn write_packet(&mut self, _packet: &[u8]) -> Result<(), MeshError> {
        Err(unsupported())
    }

    pub async fn shutdown(&mut self) {}
}
