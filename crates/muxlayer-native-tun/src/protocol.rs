//! Wire protocol between the unprivileged MuxLayer process and the privileged
//! native TUN helper.
//!
//! Each helper socket connection first carries newline-delimited JSON control
//! messages. `status` is answered and the connection closes. `open` is answered
//! with a JSON session reply and then the same stream switches to framed raw
//! IP packets: a 4-byte big-endian length followed by one IPv4/IPv6 packet.
//! This is exactly the framing consumed by
//! `meshvia_gateway::tun::split_framed_packet_stream`, so the helper feeds the
//! existing production data plane without a second protocol layer.

use std::net::IpAddr;
use std::time::{SystemTime, UNIX_EPOCH};

use meshvia_types::{ErrorCode, MeshError};
use serde::{Deserialize, Serialize};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::config::{NativeTunAddress, NativeTunConfig};

pub const MAX_CONTROL_LINE: usize = 16 * 1024;
pub const MAX_PACKET_FRAME: usize = 65_535;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub enum HelperRequest {
    Status,
    Open {
        config: NativeTunConfig,
        token: String,
    },
}

/// Parses a helper control line with a strict top-level field whitelist.
/// Internally tagged serde enums do not reliably reject extra fields, so the
/// privileged helper uses this wrapper before dispatching any request.
pub fn parse_helper_request(bytes: &[u8]) -> Result<HelperRequest, MeshError> {
    let value: serde_json::Value = serde_json::from_slice(bytes).map_err(|error| {
        MeshError::with_context(
            ErrorCode::InvalidFrame,
            format!("invalid helper request JSON: {error}"),
        )
    })?;
    let object = value.as_object().ok_or_else(|| {
        MeshError::with_context(
            ErrorCode::InvalidFrame,
            "helper request must be a JSON object",
        )
    })?;
    let op = object
        .get("op")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            MeshError::with_context(ErrorCode::InvalidFrame, "helper request has no string op")
        })?;
    let allowed: &[&str] = match op {
        "status" => &["op"],
        "open" => &["op", "config", "token"],
        _ => {
            return Err(MeshError::with_context(
                ErrorCode::InvalidFrame,
                format!("unknown helper request op {op:?}"),
            ))
        }
    };
    if object.len() != allowed.len() || !object.keys().all(|key| allowed.contains(&key.as_str())) {
        return Err(MeshError::with_context(
            ErrorCode::InvalidFrame,
            format!("helper request {op:?} has unexpected or missing fields"),
        ));
    }
    serde_json::from_value(value).map_err(|error| {
        MeshError::with_context(
            ErrorCode::InvalidFrame,
            format!("invalid helper request: {error}"),
        )
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct HelperError {
    pub code: String,
    pub message: String,
}

impl HelperError {
    pub fn from_mesh(error: &MeshError) -> Self {
        Self {
            code: error.code.name().to_owned(),
            message: error
                .context
                .clone()
                .unwrap_or_else(|| error.code.name().to_owned()),
        }
    }

    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }

    pub fn mesh(&self) -> MeshError {
        MeshError::with_context(
            ErrorCode::NativeHostUnavailable,
            if self.message.is_empty() {
                self.code.clone()
            } else {
                format!("{}: {}", self.code, self.message)
            },
        )
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct HelperStatus {
    pub version: u16,
    pub active: bool,
    pub txn_id: Option<String>,
    pub ifname: Option<String>,
    pub mtu: Option<u16>,
    pub addresses: Vec<NativeTunAddress>,
    pub tunnel_routes: Vec<String>,
    pub bypass_routes: Vec<String>,
    pub dns_servers: Vec<IpAddr>,
    pub started_at_ms: Option<u64>,
    pub packets_in: u64,
    pub packets_out: u64,
    pub bytes_in: u64,
    pub bytes_out: u64,
    pub journal_pending: bool,
    pub last_recovery: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_state: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub health_consecutive_failures: Option<u32>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct OpenInfo {
    pub txn_id: String,
    pub ifname: String,
    pub mtu: u16,
    pub addresses: Vec<NativeTunAddress>,
    pub tunnel_routes: Vec<String>,
    pub bypass_routes: Vec<String>,
    pub dns_servers: Vec<IpAddr>,
    pub started_at_ms: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct HelperReply {
    pub ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<HelperError>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<HelperStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session: Option<OpenInfo>,
    /// Per-connection, single-use Open token. Only returned to a peer that
    /// already passed UID/PID/start-identity/code-signature authorization on
    /// this connection; the peer must present it with `Open` on the same
    /// connection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

impl HelperReply {
    pub fn ok_status(status: HelperStatus, token: impl Into<String>) -> Self {
        Self {
            ok: true,
            status: Some(status),
            token: Some(token.into()),
            ..Self::default()
        }
    }

    pub fn ok_session(session: OpenInfo) -> Self {
        Self {
            ok: true,
            session: Some(session),
            ..Self::default()
        }
    }

    pub fn error(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            ok: false,
            error: Some(HelperError::new(code, message)),
            ..Self::default()
        }
    }

    pub fn from_mesh_error(error: &MeshError) -> Self {
        Self {
            ok: false,
            error: Some(HelperError::from_mesh(error)),
            ..Self::default()
        }
    }
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

/// Reads one bounded newline-terminated JSON control line.
pub async fn read_control_line<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<Vec<u8>>, MeshError> {
    let mut line = Vec::new();
    let mut byte = [0u8; 1];
    loop {
        let read = reader.read(&mut byte).await.map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("reading helper control line failed: {error}"),
            )
        })?;
        if read == 0 {
            if line.is_empty() {
                return Ok(None);
            }
            return Err(MeshError::with_context(
                ErrorCode::PlatformClosed,
                "helper control line ended before newline",
            ));
        }
        if byte[0] == b'\n' {
            return Ok(Some(line));
        }
        if byte[0] == b'\r' {
            continue;
        }
        line.push(byte[0]);
        if line.len() > MAX_CONTROL_LINE {
            return Err(MeshError::with_context(
                ErrorCode::FrameTooLarge,
                "helper control line exceeds 16 KiB",
            ));
        }
    }
}

pub async fn write_control_line<W: AsyncWrite + Unpin, T: Serialize>(
    writer: &mut W,
    value: &T,
) -> Result<(), MeshError> {
    let mut bytes = serde_json::to_vec(value)
        .map_err(|error| MeshError::with_context(ErrorCode::InternalError, error.to_string()))?;
    bytes.push(b'\n');
    if bytes.len() > MAX_CONTROL_LINE {
        return Err(MeshError::with_context(
            ErrorCode::FrameTooLarge,
            "helper control reply exceeds 16 KiB",
        ));
    }
    writer.write_all(&bytes).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("writing helper control line failed: {error}"),
        )
    })?;
    writer.flush().await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("flushing helper control line failed: {error}"),
        )
    })
}

/// Reads one 4-byte length framed raw IP packet. `Ok(None)` means clean EOF.
pub async fn read_packet_frame<R: AsyncRead + Unpin>(
    reader: &mut R,
) -> Result<Option<Vec<u8>>, MeshError> {
    let mut header = [0u8; 4];
    match reader.read_exact(&mut header).await {
        Ok(_) => {}
        Err(error) if error.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(None),
        Err(error) => {
            return Err(MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("reading TUN packet frame header failed: {error}"),
            ))
        }
    }
    let length = u32::from_be_bytes(header) as usize;
    if length == 0 || length > MAX_PACKET_FRAME {
        return Err(MeshError::with_context(
            ErrorCode::FrameTooLarge,
            format!("invalid TUN packet frame length {length}"),
        ));
    }
    let mut packet = vec![0u8; length];
    reader.read_exact(&mut packet).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("reading TUN packet frame payload failed: {error}"),
        )
    })?;
    Ok(Some(packet))
}

/// Writes one 4-byte length framed raw IP packet.
pub async fn write_packet_frame<W: AsyncWrite + Unpin>(
    writer: &mut W,
    packet: &[u8],
) -> Result<(), MeshError> {
    if packet.is_empty() || packet.len() > MAX_PACKET_FRAME {
        return Err(MeshError::with_context(
            ErrorCode::InvalidLength,
            format!(
                "refusing to write TUN packet frame of {} bytes",
                packet.len()
            ),
        ));
    }
    writer
        .write_all(&(packet.len() as u32).to_be_bytes())
        .await
        .map_err(|error| {
            MeshError::with_context(
                ErrorCode::PlatformIo,
                format!("writing TUN packet frame header failed: {error}"),
            )
        })?;
    writer.write_all(packet).await.map_err(|error| {
        MeshError::with_context(
            ErrorCode::PlatformIo,
            format!("writing TUN packet frame payload failed: {error}"),
        )
    })
}

/// Validates that the first byte of an IP packet advertises IPv4 or IPv6 and
/// that the family matches the length/prefix expectations shared by the helper
/// and the gateway data plane.
pub fn validate_ip_packet(packet: &[u8]) -> Result<u8, MeshError> {
    let Some(first) = packet.first() else {
        return Err(MeshError::with_context(
            ErrorCode::InvalidLength,
            "empty IP packet",
        ));
    };
    match first >> 4 {
        4 => {
            if packet.len() < 20 || packet.len() > MAX_PACKET_FRAME {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidLength,
                    format!("invalid IPv4 packet length {}", packet.len()),
                ));
            }
            Ok(4)
        }
        6 => {
            if packet.len() < 40 || packet.len() > MAX_PACKET_FRAME {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidLength,
                    format!("invalid IPv6 packet length {}", packet.len()),
                ));
            }
            Ok(6)
        }
        version => Err(MeshError::with_context(
            ErrorCode::InvalidIpVersion,
            format!("unsupported IP version {version}"),
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::NATIVE_TUN_VERSION;

    #[tokio::test]
    async fn request_and_reply_control_lines_round_trip() {
        let config = NativeTunConfig::default_config("txn-0123456789abcdef");
        let request = serde_json::json!({"op": "open", "config": config, "token": "0123456789abcdef0123456789abcdef"});
        let mut bytes = serde_json::to_vec(&request).unwrap();
        bytes.push(b'\n');
        let mut reader = &bytes[..];
        let line = read_control_line(&mut reader).await.unwrap().unwrap();
        let parsed: HelperRequest = serde_json::from_slice(&line).unwrap();
        assert!(matches!(parsed, HelperRequest::Open { .. }));

        let mut rendered = Vec::new();
        write_control_line(
            &mut rendered,
            &HelperReply::ok_status(HelperStatus::default(), "0123456789abcdef0123456789abcdef"),
        )
        .await
        .unwrap();
        let mut reader = &rendered[..];
        let reply: HelperReply =
            serde_json::from_slice(&read_control_line(&mut reader).await.unwrap().unwrap())
                .unwrap();
        assert!(reply.ok);
        assert!(reply.status.is_some());
        assert_eq!(
            reply.token.as_deref(),
            Some("0123456789abcdef0123456789abcdef")
        );
    }

    #[test]
    fn unknown_malformed_and_wrong_schema_requests_are_rejected() {
        for payload in [
            &br#"{"op":"shell","command":"id"}"#[..],
            &br#"{"op":"open","token":"x","config":null}"#[..],
            &br#"{"op":"status","extra":true}"#[..],
            &br#"[]"#[..],
        ] {
            assert!(
                parse_helper_request(payload).is_err(),
                "payload should be rejected: {:?}",
                String::from_utf8_lossy(payload)
            );
        }
    }

    #[tokio::test]
    async fn control_line_is_bounded_and_requires_newline() {
        let huge = vec![b'a'; MAX_CONTROL_LINE + 1];
        let mut reader = &huge[..];
        let error = read_control_line(&mut reader).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::FrameTooLarge);

        let mut reader = &b"partial"[..];
        let error = read_control_line(&mut reader).await.unwrap_err();
        assert_eq!(error.code, ErrorCode::PlatformClosed);

        let mut empty = &b""[..];
        assert!(read_control_line(&mut empty).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn packet_frames_round_trip_and_reject_invalid_lengths() {
        let packet = vec![0x45u8; 128];
        let mut bytes = Vec::new();
        write_packet_frame(&mut bytes, &packet).await.unwrap();
        let mut reader = &bytes[..];
        assert_eq!(
            read_packet_frame(&mut reader).await.unwrap().unwrap(),
            packet
        );

        let mut empty = &b""[..];
        assert!(read_packet_frame(&mut empty).await.unwrap().is_none());

        let zero = [0u8; 4];
        let mut reader = &zero[..];
        assert_eq!(
            read_packet_frame(&mut reader).await.unwrap_err().code,
            ErrorCode::FrameTooLarge
        );

        let too_big = ((MAX_PACKET_FRAME as u32) + 1).to_be_bytes();
        let mut reader = &too_big[..];
        assert_eq!(
            read_packet_frame(&mut reader).await.unwrap_err().code,
            ErrorCode::FrameTooLarge
        );

        let mut writer = Vec::new();
        assert!(write_packet_frame(&mut writer, &[]).await.is_err());
        assert!(
            write_packet_frame(&mut writer, &vec![0u8; MAX_PACKET_FRAME + 1])
                .await
                .is_err()
        );
    }

    #[test]
    fn validates_ip_version_and_minimum_lengths() {
        let v4 = [0x45u8; 20];
        assert_eq!(validate_ip_packet(&v4).unwrap(), 4);
        let v6 = [0x60u8; 40];
        assert_eq!(validate_ip_packet(&v6).unwrap(), 6);
        assert!(validate_ip_packet(&[]).is_err());
        assert!(validate_ip_packet(&[0x45u8; 19]).is_err());
        assert!(validate_ip_packet(&[0x60u8; 39]).is_err());
        assert_eq!(
            validate_ip_packet(&[0x70u8; 40]).unwrap_err().code,
            ErrorCode::InvalidIpVersion
        );
    }

    #[test]
    fn helper_status_serialization_is_stable() {
        let status = HelperStatus {
            version: NATIVE_TUN_VERSION,
            active: true,
            txn_id: Some("txn-0123456789abcdef".to_owned()),
            ifname: Some("utun7".to_owned()),
            mtu: Some(1500),
            ..HelperStatus::default()
        };
        let json = serde_json::to_string(&status).unwrap();
        let parsed: HelperStatus = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, status);
    }
}
