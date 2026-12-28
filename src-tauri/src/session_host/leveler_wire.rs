//! CodeLeveler Unix socket 帧。
//!
//! 与 leveler-client-protocol 1.18 的长度前缀 JSON 信封对齐：
//! 大端 u32 长度 + `{protocol, body, capabilities}`。
//! 不依赖 CodeLeveler 仓库。未知字段留在 JSON 里，不拒绝。

#![cfg_attr(not(unix), allow(dead_code))]

use serde_json::{json, Value};
use std::io::{Read, Write};

pub const PROTOCOL_MAJOR: u16 = 1;
pub const PROTOCOL_MINOR: u16 = 18;
pub const MAX_FRAME_BYTES: usize = 64 * 1024 * 1024;

const CAPABILITIES: &[&str] = &["optional_workspace", "tool_execution_timing"];

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedFrame {
    pub major: u16,
    pub minor: u16,
    pub body: Value,
    /// 对端在信封里声明的能力名，原样保留。
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum WireError {
    IncompatibleMajor {
        got: u16,
        ours: u16,
    },
    FrameTooLarge {
        max_bytes: usize,
        actual_bytes: usize,
    },
    Incomplete,
    Timeout {
        operation: String,
    },
    Json(String),
    Io(String),
    Protocol(String),
}

impl std::fmt::Display for WireError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::IncompatibleMajor { got, ours } => {
                write!(f, "incompatible protocol major: peer {got}, client {ours}")
            }
            Self::FrameTooLarge {
                max_bytes,
                actual_bytes,
            } => write!(f, "frame is {actual_bytes} bytes, limit is {max_bytes}"),
            Self::Incomplete => write!(f, "connection closed before the frame ended"),
            Self::Timeout { operation } => write!(f, "{operation} timed out"),
            Self::Json(message) | Self::Io(message) | Self::Protocol(message) => {
                write!(f, "{message}")
            }
        }
    }
}

pub fn envelope(body: Value) -> Value {
    json!({
        "protocol": {"major": PROTOCOL_MAJOR, "minor": PROTOCOL_MINOR},
        "body": body,
        "capabilities": CAPABILITIES,
    })
}

pub fn tagged(kind: &str, body: Option<Value>) -> Value {
    match body {
        Some(body) => json!({"type": kind, "body": body}),
        None => json!({"type": kind}),
    }
}

pub fn encode_frame(body: &Value) -> Result<Vec<u8>, WireError> {
    let bytes = serde_json::to_vec(&envelope(body.clone()))
        .map_err(|err| WireError::Json(err.to_string()))?;
    if bytes.len() > MAX_FRAME_BYTES {
        return Err(WireError::FrameTooLarge {
            max_bytes: MAX_FRAME_BYTES,
            actual_bytes: bytes.len(),
        });
    }
    let mut frame = Vec::with_capacity(4 + bytes.len());
    frame.extend_from_slice(&(bytes.len() as u32).to_be_bytes());
    frame.extend_from_slice(&bytes);
    Ok(frame)
}

pub fn write_frame(writer: &mut impl Write, body: &Value) -> Result<(), WireError> {
    let frame = encode_frame(body)?;
    writer.write_all(&frame).map_err(io_error)?;
    writer.flush().map_err(io_error)?;
    Ok(())
}

/// 读一帧。`idle_timeout` 只作用于第一个字节：已经读到长度之后的失败是断连，不是空闲超时。
pub fn read_frame(reader: &mut impl Read) -> Result<DecodedFrame, WireError> {
    let mut length_buf = [0_u8; 4];
    read_exact_first(reader, &mut length_buf)?;
    let length = u32::from_be_bytes(length_buf) as usize;
    if length > MAX_FRAME_BYTES {
        return Err(WireError::FrameTooLarge {
            max_bytes: MAX_FRAME_BYTES,
            actual_bytes: length,
        });
    }
    let mut bytes = vec![0_u8; length];
    reader.read_exact(&mut bytes).map_err(|err| {
        if err.kind() == std::io::ErrorKind::UnexpectedEof {
            WireError::Incomplete
        } else {
            io_error(err)
        }
    })?;
    decode_envelope(&bytes)
}

pub fn decode_envelope(bytes: &[u8]) -> Result<DecodedFrame, WireError> {
    let value: Value =
        serde_json::from_slice(bytes).map_err(|err| WireError::Json(err.to_string()))?;
    let major = value
        .pointer("/protocol/major")
        .and_then(Value::as_u64)
        .ok_or_else(|| WireError::Protocol("protocol.major is missing".into()))?
        as u16;
    let minor = value
        .pointer("/protocol/minor")
        .and_then(Value::as_u64)
        .ok_or_else(|| WireError::Protocol("protocol.minor is missing".into()))?
        as u16;
    if major != PROTOCOL_MAJOR {
        return Err(WireError::IncompatibleMajor {
            got: major,
            ours: PROTOCOL_MAJOR,
        });
    }
    let body = value
        .get("body")
        .cloned()
        .ok_or_else(|| WireError::Protocol("body is missing".into()))?;
    let capabilities = value
        .get("capabilities")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    Ok(DecodedFrame {
        major,
        minor,
        body,
        capabilities,
    })
}

fn read_exact_first(reader: &mut impl Read, buf: &mut [u8; 4]) -> Result<(), WireError> {
    let mut first = [0_u8; 1];
    match reader.read(&mut first) {
        Ok(0) => return Err(WireError::Incomplete),
        Ok(_) => buf[0] = first[0],
        Err(err) => return Err(io_error(err)),
    }
    reader.read_exact(&mut buf[1..]).map_err(|err| {
        if err.kind() == std::io::ErrorKind::UnexpectedEof {
            WireError::Incomplete
        } else {
            io_error(err)
        }
    })
}

fn io_error(err: std::io::Error) -> WireError {
    if err.kind() == std::io::ErrorKind::TimedOut || err.kind() == std::io::ErrorKind::WouldBlock {
        return WireError::Timeout {
            operation: "frame".into(),
        };
    }
    if err.kind() == std::io::ErrorKind::UnexpectedEof {
        return WireError::Incomplete;
    }
    WireError::Io(err.to_string())
}

pub fn response_kind(body: &Value) -> &str {
    body.get("type").and_then(Value::as_str).unwrap_or("")
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResponseError {
    pub message: String,
    pub session_id: Option<String>,
    pub outcome_unknown: bool,
    pub unresolvable: bool,
    pub ownership_conflict: bool,
    pub recovery_required: bool,
}

pub fn response_error(body: &Value) -> Option<ResponseError> {
    if response_kind(body) != "error" {
        return None;
    }
    let payload = body.get("body").cloned().unwrap_or_else(|| json!({}));
    Some(ResponseError {
        message: payload
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("")
            .to_string(),
        session_id: payload
            .get("session_id")
            .and_then(Value::as_str)
            .map(str::to_string),
        outcome_unknown: payload
            .get("outcome_unknown")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        unresolvable: payload
            .get("unresolvable")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        ownership_conflict: payload
            .get("ownership_conflict")
            .and_then(Value::as_bool)
            .unwrap_or(false),
        recovery_required: payload
            .get("recovery_required")
            .and_then(Value::as_bool)
            .unwrap_or(false),
    })
}

pub fn deliver(
    command_id: &str,
    session_id: &str,
    expected_version: Option<i64>,
    command: Value,
) -> Value {
    tagged(
        "deliver",
        Some(json!({
            "protocol": {"major": PROTOCOL_MAJOR, "minor": PROTOCOL_MINOR},
            "capabilities": CAPABILITIES,
            "body": {
                "command_id": command_id,
                "session_id": session_id,
                "expected_version": expected_version,
                "issued_at": chrono::Utc::now().to_rfc3339(),
                "command": command,
            }
        })),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn frame_is_big_endian_length_and_versioned_envelope() {
        let frame = encode_frame(&tagged("ping", None)).unwrap();
        let length = u32::from_be_bytes(frame[..4].try_into().unwrap()) as usize;
        assert_eq!(length, frame.len() - 4);
        let decoded = decode_envelope(&frame[4..]).unwrap();
        assert_eq!(decoded.major, 1);
        assert_eq!(decoded.minor, 18);
        assert_eq!(decoded.body["type"], "ping");
        let raw: Value = serde_json::from_slice(&frame[4..]).unwrap();
        assert!(raw["capabilities"]
            .as_array()
            .unwrap()
            .iter()
            .any(|item| item == "optional_workspace"));
    }

    #[test]
    fn incompatible_major_is_rejected() {
        let bytes = serde_json::to_vec(&json!({
            "protocol": {"major": 2, "minor": 0},
            "body": {"type": "ack"},
            "capabilities": []
        }))
        .unwrap();
        let err = decode_envelope(&bytes).unwrap_err();
        assert_eq!(err, WireError::IncompatibleMajor { got: 2, ours: 1 });
    }

    #[test]
    fn same_major_accepts_a_different_minor_and_unknown_fields() {
        let bytes = serde_json::to_vec(&json!({
            "protocol": {"major": 1, "minor": 99},
            "body": {"type": "snapshot", "body": {"id": "s", "future_field": true}},
            "capabilities": ["optional_workspace"],
            "extra": {"ignored": 1}
        }))
        .unwrap();
        let decoded = decode_envelope(&bytes).unwrap();
        assert_eq!(decoded.minor, 99);
        assert_eq!(decoded.body["body"]["future_field"], true);
    }

    #[test]
    fn oversized_length_is_rejected_before_the_body_is_allocated() {
        let mut cursor = Cursor::new((MAX_FRAME_BYTES as u32 + 1).to_be_bytes().to_vec());
        let err = read_frame(&mut cursor).unwrap_err();
        assert!(matches!(err, WireError::FrameTooLarge { .. }));
    }

    #[test]
    fn truncated_frame_is_incomplete() {
        let mut cursor = Cursor::new(10_u32.to_be_bytes().to_vec());
        let err = read_frame(&mut cursor).unwrap_err();
        assert_eq!(err, WireError::Incomplete);
    }

    #[test]
    fn error_response_keeps_outcome_flags() {
        let body = json!({
            "type": "error",
            "body": {
                "message": "no answer",
                "session_id": null,
                "outcome_unknown": true
            }
        });
        let err = response_error(&body).unwrap();
        assert!(err.outcome_unknown);
        assert!(!err.ownership_conflict);
        assert_eq!(err.session_id, None);
    }

    #[test]
    fn roundtrip_through_a_cursor() {
        let mut buffer = Vec::new();
        write_frame(&mut buffer, &tagged("runtime_info", None)).unwrap();
        let decoded = read_frame(&mut Cursor::new(buffer)).unwrap();
        assert_eq!(decoded.body["type"], "runtime_info");
    }
}
