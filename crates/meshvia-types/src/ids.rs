//! Opaque identifiers shared across platforms.
//!
//! Device identity derivation and network ID assignment are P1 design work.
//! P0 only needs a single canonical representation so that the same identifier
//! is never encoded differently by Rust, Swift, Kotlin and TypeScript.

use serde::{Deserialize, Serialize};
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IdError {
    Empty,
    InvalidLength { expected: usize, actual: usize },
    InvalidHex,
    InvalidCharacter(char),
}

impl fmt::Display for IdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Empty => f.write_str("identifier is empty"),
            Self::InvalidLength { expected, actual } => {
                write!(f, "expected {expected} bytes, got {actual}")
            }
            Self::InvalidHex => f.write_str("identifier is not valid hexadecimal"),
            Self::InvalidCharacter(c) => write!(f, "identifier contains invalid character {c:?}"),
        }
    }
}

impl std::error::Error for IdError {}

fn encode_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

fn decode_hex<const N: usize>(value: &str) -> Result<[u8; N], IdError> {
    if value.len() != N * 2 {
        return Err(IdError::InvalidLength {
            expected: N,
            actual: value.len() / 2,
        });
    }
    let mut out = [0u8; N];
    let raw = value.as_bytes();
    for index in 0..N {
        let high = hex_nibble(raw[index * 2])?;
        let low = hex_nibble(raw[index * 2 + 1])?;
        out[index] = (high << 4) | low;
    }
    Ok(out)
}

fn hex_nibble(byte: u8) -> Result<u8, IdError> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => Err(IdError::InvalidHex),
    }
}

/// Opaque protocol-level device identifier. Derivation is a P1 ADR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct DeviceId([u8; 32]);

impl DeviceId {
    pub const fn from_bytes(bytes: [u8; 32]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    pub fn from_hex(value: &str) -> Result<Self, IdError> {
        decode_hex(value).map(Self)
    }

    pub fn to_hex(self) -> String {
        encode_hex(&self.0)
    }
}

impl fmt::Display for DeviceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl TryFrom<String> for DeviceId {
    type Error = IdError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::from_hex(&value)
    }
}

impl From<DeviceId> for String {
    fn from(value: DeviceId) -> Self {
        value.to_hex()
    }
}

/// Opaque network identifier. Assignment rules remain a P1 ADR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct NetworkId([u8; 16]);

impl NetworkId {
    pub const fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub const fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    pub fn from_hex(value: &str) -> Result<Self, IdError> {
        decode_hex(value).map(Self)
    }

    pub fn to_hex(self) -> String {
        encode_hex(&self.0)
    }
}

impl fmt::Display for NetworkId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.to_hex())
    }
}

impl TryFrom<String> for NetworkId {
    type Error = IdError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::from_hex(&value)
    }
}

impl From<NetworkId> for String {
    fn from(value: NetworkId) -> Self {
        value.to_hex()
    }
}

/// Caller-assigned, stable Mesh instance identity.
///
/// A network can be joined by several instances on one machine during testing;
/// each owns an independent runtime, generation counter and packet pipeline.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct InstanceId(String);

impl InstanceId {
    pub const MAX_LEN: usize = 64;

    pub fn new(value: impl Into<String>) -> Result<Self, IdError> {
        let value = value.into();
        if value.is_empty() {
            return Err(IdError::Empty);
        }
        if value.len() > Self::MAX_LEN {
            return Err(IdError::InvalidLength {
                expected: Self::MAX_LEN,
                actual: value.len(),
            });
        }
        if let Some(invalid) = value
            .chars()
            .find(|c| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        {
            return Err(IdError::InvalidCharacter(invalid));
        }
        Ok(Self(value))
    }

    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for InstanceId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl TryFrom<String> for InstanceId {
    type Error = IdError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::new(value)
    }
}

impl From<InstanceId> for String {
    fn from(value: InstanceId) -> Self {
        value.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn device_identity_round_trips_as_hex() {
        let id = DeviceId::from_bytes([7; 32]);
        assert_eq!(id.to_hex(), "07".repeat(32));
        assert_eq!(DeviceId::from_hex(&id.to_hex()), Ok(id));
        let json = serde_json::to_string(&id).unwrap();
        assert_eq!(json, format!("\"{}\"", id.to_hex()));
        assert_eq!(serde_json::from_str::<DeviceId>(&json).unwrap(), id);
    }

    #[test]
    fn malformed_identifiers_are_rejected() {
        assert_eq!(
            DeviceId::from_hex("00"),
            Err(IdError::InvalidLength {
                expected: 32,
                actual: 1
            })
        );
        assert_eq!(
            DeviceId::from_hex(&"zz".repeat(32)),
            Err(IdError::InvalidHex)
        );
        assert_eq!(
            NetworkId::from_hex(""),
            Err(IdError::InvalidLength {
                expected: 16,
                actual: 0
            })
        );
    }

    #[test]
    fn instance_identity_rejects_whitespace_and_overlong_values() {
        assert_eq!(InstanceId::new(""), Err(IdError::Empty));
        assert_eq!(
            InstanceId::new("bad id"),
            Err(IdError::InvalidCharacter(' '))
        );
        assert!(InstanceId::new("a".repeat(InstanceId::MAX_LEN + 1)).is_err());
        assert!(InstanceId::new("local-default_1").is_ok());
    }

    #[test]
    fn identifiers_are_not_interchangeable_types() {
        let device = DeviceId::from_bytes([1; 32]);
        let network = NetworkId::from_bytes([1; 16]);
        assert_eq!(device.to_hex().len(), 64);
        assert_eq!(network.to_hex().len(), 32);
    }
}
