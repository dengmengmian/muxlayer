//! Unprivileged host-side client for the privileged native TUN helper.
//!
//! The MuxLayer process stays a normal user process. It asks the helper for a
//! utun session and relays raw IP packets over the authenticated Unix socket;
//! the helper owns the privileged interface/route/resolver transaction. The
//! packet framing is the same 4-byte big-endian length framing consumed by
//! `meshvia_gateway::tun::split_framed_packet_stream`.

use std::path::{Path, PathBuf};

use meshvia_types::{ErrorCode, MeshError};
use tokio::net::unix::{OwnedReadHalf, OwnedWriteHalf};
use tokio::net::UnixStream;

use crate::config::{NativeTunConfig, NATIVE_TUN_VERSION};
use crate::protocol::{
    read_control_line, read_packet_frame, write_control_line, write_packet_frame, HelperReply,
    HelperRequest, HelperStatus, OpenInfo,
};

pub const DEFAULT_SOCKET_PATH: &str = "/var/run/muxlayer/tun.sock";

/// Bounds for control round-trips so a stalled/blocked helper can never pin
/// the desktop process, a stop command or cleanup indefinitely.
pub const HELPER_STATUS_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(2);
pub const HELPER_OPEN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

fn control_timeout(operation: &str) -> MeshError {
    MeshError::with_context(
        ErrorCode::PlatformTimeout,
        format!("native TUN helper {operation} timed out"),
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

    async fn connect(&self) -> Result<UnixStream, MeshError> {
        UnixStream::connect(&self.socket).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::NativeHostUnavailable,
                format!(
                    "connecting to native TUN helper socket {} failed: {error}",
                    self.socket.display()
                ),
            )
        })
    }

    pub async fn status(&self) -> Result<HelperStatus, MeshError> {
        tokio::time::timeout(HELPER_STATUS_TIMEOUT, self.status_inner())
            .await
            .map_err(|_| control_timeout("status"))?
    }

    async fn status_inner(&self) -> Result<HelperStatus, MeshError> {
        let mut stream = self.connect().await?;
        write_control_line(&mut stream, &HelperRequest::Status).await?;
        let line = read_control_line(&mut stream).await?.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::PlatformClosed,
                "native TUN helper closed before status reply",
            )
        })?;
        let reply: HelperReply = serde_json::from_slice(&line).map_err(|error| {
            MeshError::with_context(
                ErrorCode::InvalidFrame,
                format!("invalid native TUN helper status reply: {error}"),
            )
        })?;
        if !reply.ok {
            return Err(reply
                .error
                .map(|error| error.mesh())
                .unwrap_or_else(|| MeshError::new(ErrorCode::NativeHostUnavailable)));
        }
        reply.status.ok_or_else(|| {
            MeshError::with_context(ErrorCode::InvalidFrame, "missing helper status")
        })
    }

    pub async fn open(
        &self,
        config: NativeTunConfig,
    ) -> Result<(NativeTunConnection, OpenInfo), MeshError> {
        config.validate()?;
        tokio::time::timeout(HELPER_OPEN_TIMEOUT, self.open_inner(config))
            .await
            .map_err(|_| control_timeout("open"))?
    }

    async fn open_inner(
        &self,
        config: NativeTunConfig,
    ) -> Result<(NativeTunConnection, OpenInfo), MeshError> {
        let mut stream = self.connect().await?;
        write_control_line(&mut stream, &HelperRequest::Status).await?;
        let line = read_control_line(&mut stream).await?.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::PlatformClosed,
                "native TUN helper closed before open token reply",
            )
        })?;
        let reply: HelperReply = serde_json::from_slice(&line).map_err(|error| {
            MeshError::with_context(
                ErrorCode::InvalidFrame,
                format!("invalid native TUN helper token reply: {error}"),
            )
        })?;
        if !reply.ok {
            return Err(reply
                .error
                .map(|error| error.mesh())
                .unwrap_or_else(|| MeshError::new(ErrorCode::NativeHostUnavailable)));
        }
        let status = reply.status.as_ref().ok_or_else(|| {
            MeshError::with_context(ErrorCode::InvalidFrame, "missing helper status before open")
        })?;
        if status.version != NATIVE_TUN_VERSION {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                format!(
                    "native TUN helper version {} does not match client protocol version {NATIVE_TUN_VERSION}",
                    status.version
                ),
            ));
        }
        let token = reply.token.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::ControlUnauthorized,
                "native TUN helper did not issue a connection token",
            )
        })?;
        write_control_line(&mut stream, &HelperRequest::Open { config, token }).await?;
        let line = read_control_line(&mut stream).await?.ok_or_else(|| {
            MeshError::with_context(
                ErrorCode::PlatformClosed,
                "native TUN helper closed before open reply",
            )
        })?;
        let reply: HelperReply = serde_json::from_slice(&line).map_err(|error| {
            MeshError::with_context(
                ErrorCode::InvalidFrame,
                format!("invalid native TUN helper open reply: {error}"),
            )
        })?;
        if !reply.ok {
            return Err(reply
                .error
                .map(|error| error.mesh())
                .unwrap_or_else(|| MeshError::new(ErrorCode::TunOpenFailed)));
        }
        let info = reply.session.ok_or_else(|| {
            MeshError::with_context(ErrorCode::InvalidFrame, "missing open session info")
        })?;
        Ok((NativeTunConnection { stream }, info))
    }
}

#[derive(Debug)]
pub struct NativeTunConnection {
    stream: UnixStream,
}

impl NativeTunConnection {
    pub fn into_split(self) -> (NativeTunReader, NativeTunWriter) {
        let (read_half, write_half) = self.stream.into_split();
        (
            NativeTunReader { reader: read_half },
            NativeTunWriter { writer: write_half },
        )
    }

    pub async fn read_packet(&mut self) -> Result<Option<Vec<u8>>, MeshError> {
        read_packet_frame(&mut self.stream).await
    }

    pub async fn write_packet(&mut self, packet: &[u8]) -> Result<(), MeshError> {
        write_packet_frame(&mut self.stream, packet).await
    }
}

pub struct NativeTunReader {
    reader: OwnedReadHalf,
}

impl NativeTunReader {
    pub async fn read_packet(&mut self) -> Result<Option<Vec<u8>>, MeshError> {
        read_packet_frame(&mut self.reader).await
    }
}

pub struct NativeTunWriter {
    writer: OwnedWriteHalf,
}

impl NativeTunWriter {
    pub async fn write_packet(&mut self, packet: &[u8]) -> Result<(), MeshError> {
        write_packet_frame(&mut self.writer, packet).await
    }

    pub async fn shutdown(&mut self) {
        use tokio::io::AsyncWriteExt;
        let _ = self.writer.shutdown().await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::protocol::{write_control_line, HelperReply};
    use tokio::net::UnixListener;

    #[tokio::test]
    async fn client_speaks_control_and_packet_framing_with_a_mock_helper() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tun.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let line = read_control_line(&mut stream).await.unwrap().unwrap();
            let request: HelperRequest = serde_json::from_slice(&line).unwrap();
            assert!(matches!(request, HelperRequest::Status));
            write_control_line(
                &mut stream,
                &HelperReply::ok_status(
                    HelperStatus {
                        version: NATIVE_TUN_VERSION,
                        ..HelperStatus::default()
                    },
                    "test-token-0123456789abcdef",
                ),
            )
            .await
            .unwrap();
            let line = read_control_line(&mut stream).await.unwrap().unwrap();
            let request: HelperRequest = serde_json::from_slice(&line).unwrap();
            match request {
                HelperRequest::Open { token, .. } => {
                    assert_eq!(token, "test-token-0123456789abcdef");
                }
                other => panic!("unexpected request: {other:?}"),
            }
            let info = OpenInfo {
                txn_id: "txn-0123456789abcdef".to_owned(),
                ifname: "utun7".to_owned(),
                mtu: 1500,
                addresses: vec![crate::config::NativeTunAddress::v4()],
                tunnel_routes: Vec::new(),
                bypass_routes: Vec::new(),
                dns_servers: Vec::new(),
                started_at_ms: 1,
            };
            write_control_line(&mut stream, &HelperReply::ok_session(info))
                .await
                .unwrap();
            let packet = read_packet_frame(&mut stream).await.unwrap().unwrap();
            assert_eq!(packet, vec![0x45u8; 20]);
            write_packet_frame(&mut stream, &packet).await.unwrap();
        });
        let client = HelperClient::new(&path);
        let config = NativeTunConfig::default_config("txn-0123456789abcdef");
        let (mut connection, info) = client.open(config).await.unwrap();
        assert_eq!(info.ifname, "utun7");
        connection.write_packet(&[0x45u8; 20]).await.unwrap();
        let echoed = connection.read_packet().await.unwrap().unwrap();
        assert_eq!(echoed, [0x45u8; 20]);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn client_reports_helper_errors_and_missing_socket() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("missing.sock");
        let client = HelperClient::new(&path);
        let error = client.status().await.unwrap_err();
        assert_eq!(error.code, ErrorCode::NativeHostUnavailable);

        let path = dir.path().join("tun.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let client = HelperClient::new(&path);
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_control_line(&mut stream).await.unwrap().unwrap();
            write_control_line(
                &mut stream,
                &HelperReply::ok_status(
                    HelperStatus {
                        version: NATIVE_TUN_VERSION,
                        ..HelperStatus::default()
                    },
                    "test-token-0123456789abcdef",
                ),
            )
            .await
            .unwrap();
            let _ = read_control_line(&mut stream).await.unwrap();
            write_control_line(&mut stream, &HelperReply::error("already_running", "busy"))
                .await
                .unwrap();
        });
        let error = client
            .open(NativeTunConfig::default_config("txn-0123456789abcdef"))
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::NativeHostUnavailable);
        assert!(error
            .context
            .as_deref()
            .unwrap_or_default()
            .contains("already_running"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn client_rejects_protocol_version_mismatch_before_open() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tun.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_control_line(&mut stream).await.unwrap().unwrap();
            write_control_line(
                &mut stream,
                &HelperReply::ok_status(HelperStatus::default(), "x"),
            )
            .await
            .unwrap();
            // Client must not send Open after version mismatch.
            assert!(read_control_line(&mut stream).await.unwrap().is_none());
        });
        let client = HelperClient::new(&path);
        let error = client
            .open(NativeTunConfig::default_config("txn-0123456789abcdef"))
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidConfiguration);
        assert!(error.context.unwrap_or_default().contains("version"));
        server.await.unwrap();
    }

    #[tokio::test]
    async fn client_rejects_wrong_or_missing_token_from_helper() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("tun.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_control_line(&mut stream).await.unwrap().unwrap();
            write_control_line(
                &mut stream,
                &HelperReply::ok_status(
                    HelperStatus {
                        version: NATIVE_TUN_VERSION,
                        ..HelperStatus::default()
                    },
                    "different",
                ),
            )
            .await
            .unwrap();
            let line = read_control_line(&mut stream).await.unwrap().unwrap();
            let request: HelperRequest = serde_json::from_slice(&line).unwrap();
            match request {
                HelperRequest::Open { token, .. } => assert_eq!(token, "different"),
                _ => panic!("expected open"),
            }
            write_control_line(
                &mut stream,
                &HelperReply::error("invalid_token", "token mismatch"),
            )
            .await
            .unwrap();
        });
        let client = HelperClient::new(&path);
        let error = client
            .open(NativeTunConfig::default_config("txn-0123456789abcdef"))
            .await
            .unwrap_err();
        assert!(error.context.unwrap_or_default().contains("invalid_token"));
        server.await.unwrap();

        // Missing token in a status reply fails closed before Open is sent.
        let path = dir.path().join("missing-token.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (mut stream, _) = listener.accept().await.unwrap();
            let _ = read_control_line(&mut stream).await.unwrap().unwrap();
            let mut reply = HelperReply::ok_status(
                HelperStatus {
                    version: NATIVE_TUN_VERSION,
                    ..HelperStatus::default()
                },
                "x",
            );
            reply.token = None;
            write_control_line(&mut stream, &reply).await.unwrap();
        });
        let client = HelperClient::new(&path);
        let error = client
            .open(NativeTunConfig::default_config("txn-0123456789abcdef"))
            .await
            .unwrap_err();
        assert_eq!(error.code, ErrorCode::ControlUnauthorized);
        server.await.unwrap();
    }

    #[tokio::test]
    async fn helper_status_is_bounded_when_helper_never_replies() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stalled-status.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        });
        let client = HelperClient::new(&path);
        let outcome =
            tokio::time::timeout(std::time::Duration::from_secs(4), client.status()).await;
        assert!(
            outcome.is_ok(),
            "status must be bounded and return before the outer timeout"
        );
        let error = outcome.unwrap().unwrap_err();
        assert_eq!(error.code, ErrorCode::PlatformTimeout, "{error:?}");
        server.abort();
    }

    #[tokio::test]
    async fn helper_open_is_bounded_when_helper_never_replies() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("stalled-open.sock");
        let listener = UnixListener::bind(&path).unwrap();
        let server = tokio::spawn(async move {
            let (_stream, _) = listener.accept().await.unwrap();
            tokio::time::sleep(std::time::Duration::from_secs(30)).await;
        });
        let client = HelperClient::new(&path);
        let outcome = tokio::time::timeout(
            std::time::Duration::from_secs(7),
            client.open(NativeTunConfig::default_config("txn-0123456789abcdef")),
        )
        .await;
        assert!(
            outcome.is_ok(),
            "open must be bounded and return before the outer timeout"
        );
        let error = outcome.unwrap().unwrap_err();
        assert_eq!(error.code, ErrorCode::PlatformTimeout, "{error:?}");
        server.abort();
    }

    #[tokio::test]
    async fn client_rejects_invalid_config_before_connecting() {
        let dir = tempfile::tempdir().unwrap();
        let client = HelperClient::new(dir.path().join("never.sock"));
        let mut config = NativeTunConfig::default_config("txn-0123456789abcdef");
        config.mtu = 100;
        let error = client.open(config).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::InvalidMtu);
    }
}
