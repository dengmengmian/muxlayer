use meshvia_core::RuntimeSnapshot;
use meshvia_platform::TunConfig;
use meshvia_types::SelfTestReport;
use meshvia_types::{
    ErrorCode, IpFamily, MeshError, PlatformKind,
    CONTROL_PROTOCOL_VERSION as DOMAIN_PROTOCOL_VERSION,
};
use serde::{Deserialize, Serialize};

/// Local control ABI version. This is not a public network protocol version.
pub const CONTROL_PROTOCOL_VERSION: u16 = DOMAIN_PROTOCOL_VERSION.major;

/// One JSON frame plus newline. Bounded so a malicious peer cannot exhaust the
/// UI or host process memory.
pub const MAX_FRAME_BYTES: usize = 64 * 1024;
pub const MAX_REQUEST_ID_LEN: usize = 64;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    pub protocol: u16,
    pub id: String,
    pub command: Command,
}

impl Request {
    pub fn new(id: impl Into<String>, command: Command) -> Result<Self, MeshError> {
        let id = id.into();
        validate_request_id(&id)?;
        Ok(Self {
            protocol: CONTROL_PROTOCOL_VERSION,
            id,
            command,
        })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Command {
    Probe,
    Status,
    Capabilities,
    Snapshot,
    Start { tunnel: TunConfig },
    Stop,
    SelfTest { family: IpFamily, timeout_ms: u32 },
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Response {
    pub protocol: u16,
    pub id: String,
    pub body: ResponseBody,
}

impl Response {
    pub fn new(id: impl Into<String>, body: ResponseBody) -> Self {
        Self {
            protocol: CONTROL_PROTOCOL_VERSION,
            id: id.into(),
            body,
        }
    }

    pub fn error(id: impl Into<String>, error: MeshError) -> Self {
        Self::new(id, ResponseBody::Error { error })
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ResponseBody {
    Probe { probe: HostProbe },
    Status { status: NativeStatus },
    Capabilities { capabilities: NativeCapabilities },
    Snapshot { snapshot: Option<RuntimeSnapshot> },
    Accepted,
    SelfTest { report: SelfTestReport },
    Error { error: MeshError },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VpnStatus {
    Unavailable,
    Disconnected,
    Connecting,
    Connected,
    Disconnecting,
    Reasserting,
    Invalid,
}

/// What the OS reports about the VPN configuration. Never inferred from UI text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeStatus {
    pub platform: PlatformKind,
    pub vpn_management_available: bool,
    pub vpn_configured: bool,
    pub vpn_status: VpnStatus,
    /// True only when the host can present a signed Network Extension (or
    /// service identity). An unsigned development build must report false.
    pub signed_build: bool,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NativeCapabilities {
    pub platform: PlatformKind,
    pub vpn_management: bool,
    pub packet_tunnel: bool,
    pub signed_build: bool,
    /// Native host/appex/service version. Distinct from the core and client
    /// versions; never inferred from a bundle name.
    pub host_version: String,
}

/// One round trip used by the UI poller so status, capabilities and runtime
/// snapshot come from the same observation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostProbe {
    pub status: NativeStatus,
    pub capabilities: NativeCapabilities,
    pub runtime: Option<RuntimeSnapshot>,
}

pub fn validate_request_id(id: &str) -> Result<(), MeshError> {
    if id.is_empty()
        || id.len() > MAX_REQUEST_ID_LEN
        || !id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'))
    {
        return Err(MeshError::with_context(
            ErrorCode::InvalidFrame,
            "request id must be 1..=64 ascii alphanumeric, '-' or '_'",
        ));
    }
    Ok(())
}

pub fn encode_frame<T: Serialize>(value: &T) -> Result<Vec<u8>, MeshError> {
    let mut bytes = serde_json::to_vec(value)
        .map_err(|error| MeshError::with_context(ErrorCode::InvalidFrame, error.to_string()))?;
    if bytes.len() + 1 > MAX_FRAME_BYTES {
        return Err(MeshError::new(ErrorCode::ControlFrameTooLarge));
    }
    bytes.push(b'\n');
    Ok(bytes)
}

fn decode_line<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, MeshError> {
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(MeshError::new(ErrorCode::ControlFrameTooLarge));
    }
    let line = bytes.strip_suffix(b"\n").ok_or_else(|| {
        MeshError::with_context(ErrorCode::InvalidFrame, "frame is not newline terminated")
    })?;
    serde_json::from_slice(line)
        .map_err(|error| MeshError::with_context(ErrorCode::InvalidFrame, error.to_string()))
}

pub fn decode_request(bytes: &[u8]) -> Result<Request, MeshError> {
    let request: Request = decode_line(bytes)?;
    if request.protocol != CONTROL_PROTOCOL_VERSION {
        return Err(MeshError::with_context(
            ErrorCode::NativeHostProtocolMismatch,
            format!("unsupported control protocol {}", request.protocol),
        ));
    }
    validate_request_id(&request.id)?;
    Ok(request)
}

pub fn decode_response(bytes: &[u8]) -> Result<Response, MeshError> {
    let response: Response = decode_line(bytes)?;
    if response.protocol != CONTROL_PROTOCOL_VERSION {
        return Err(MeshError::with_context(
            ErrorCode::NativeHostProtocolMismatch,
            format!("unsupported control protocol {}", response.protocol),
        ));
    }
    validate_request_id(&response.id)?;
    Ok(response)
}

#[cfg(test)]
mod tests {
    use super::*;
    use meshvia_types::{InstanceId, NetworkId};

    fn tunnel() -> TunConfig {
        TunConfig {
            instance_id: InstanceId::new("test").unwrap(),
            network_id: NetworkId::from_bytes([1; 16]),
            display_name: "MeshVia Test".into(),
            addresses: vec![meshvia_platform::TunAddress {
                address: "10.88.0.1".parse().unwrap(),
                prefix_len: 24,
            }],
            mtu: 1420,
            routes: vec![],
            dns_servers: vec![],
            split_tunnel: true,
        }
    }

    #[test]
    fn request_and_response_round_trip_through_bounded_frames() {
        let request = Request::new("req-1", Command::Start { tunnel: tunnel() }).unwrap();
        let frame = encode_frame(&request).unwrap();
        assert!(frame.ends_with(b"\n"));
        assert_eq!(decode_request(&frame).unwrap(), request);

        let response = Response::new("req-1", ResponseBody::Accepted);
        let frame = encode_frame(&response).unwrap();
        assert_eq!(decode_response(&frame).unwrap(), response);
    }

    #[test]
    fn protocol_mismatch_and_missing_newline_are_rejected() {
        let mut value =
            serde_json::to_value(Request::new("abc", Command::Status).unwrap()).unwrap();
        value["protocol"] = serde_json::json!(99);
        let mut bytes = serde_json::to_vec(&value).unwrap();
        bytes.push(b'\n');
        assert_eq!(
            decode_request(&bytes).unwrap_err().code,
            ErrorCode::NativeHostProtocolMismatch
        );
        assert_eq!(
            decode_request(b"{}").unwrap_err().code,
            ErrorCode::InvalidFrame
        );
    }

    #[test]
    fn oversized_frame_is_rejected_before_deserialization() {
        let bytes = vec![b'a'; MAX_FRAME_BYTES + 1];
        assert_eq!(
            decode_request(&bytes).unwrap_err().code,
            ErrorCode::ControlFrameTooLarge
        );
        let huge = format!("\"{}\"", "x".repeat(MAX_FRAME_BYTES));
        assert_eq!(
            encode_frame(&huge).unwrap_err().code,
            ErrorCode::ControlFrameTooLarge
        );
    }

    #[test]
    fn request_ids_are_bounded_and_structured() {
        assert!(validate_request_id("request-1_A").is_ok());
        assert!(validate_request_id("").is_err());
        assert!(validate_request_id("bad id").is_err());
        assert!(validate_request_id(&"x".repeat(65)).is_err());
    }

    #[test]
    fn error_bodies_preserve_numeric_codes() {
        let response = Response::error(
            "r1",
            MeshError::with_context(ErrorCode::ControlUnauthorized, "peer uid differs"),
        );
        let json = serde_json::to_value(&response).unwrap();
        assert_eq!(json["body"]["kind"], "error");
        assert_eq!(json["body"]["error"]["code"], 8004);
        let decoded = decode_response(&encode_frame(&response).unwrap()).unwrap();
        assert_eq!(decoded, response);
    }
}
