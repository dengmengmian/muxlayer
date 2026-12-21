//! Relay wire protocol and client helpers.
//!
//! The relay sees a controller-signed ticket, a device registration signature
//! and opaque Noise frames. It never receives a device private key or a data
//! session key. Its only routing state is the session token and the two source
//! endpoints.

use ed25519_dalek::{Signature, VerifyingKey};
use serde::{Deserialize, Serialize};
use std::net::SocketAddr;

use meshvia_types::{ErrorCode, MeshError};

use crate::control::RelayTicketBody;
use crate::identity::{DeviceIdentity, DeviceRecord};
use crate::wire::{now_ms, random_nonce_hex, SessionId, SignedByController, P1_WIRE_VERSION};

pub const RELAY_REGISTER_MAGIC: &[u8; 6] = b"MVREG1";
pub const RELAY_ACK_MAGIC: &[u8; 6] = b"MVACK1";
pub const RELAY_DATA_MAGIC: &[u8; 4] = b"MVR1";
pub const MAX_RELAY_REGISTRATION: usize = 4096;
pub const MAX_RELAY_DATA: usize = 1400;
pub const RELAY_REGISTER_DOMAIN: &[u8] = b"meshvia-p1-relay-register-v1";
pub const RELAY_REGISTER_SKEW_MS: u64 = 120_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct RelayRegistration {
    pub version: u16,
    pub ticket: SignedByController<RelayTicketBody>,
    pub timestamp_ms: u64,
    pub nonce: String,
    pub signature: String,
}

impl RelayRegistration {
    pub fn build(
        ticket: SignedByController<RelayTicketBody>,
        identity: &DeviceIdentity,
    ) -> Result<Self, MeshError> {
        let timestamp_ms = now_ms();
        let nonce = random_nonce_hex();
        let message = registration_signing_bytes(&ticket.body, timestamp_ms, &nonce)?;
        Ok(Self {
            version: P1_WIRE_VERSION,
            ticket,
            timestamp_ms,
            nonce,
            signature: hex::encode(identity.sign(&message)),
        })
    }

    pub fn verify_device_signature(&self, body: &RelayTicketBody) -> Result<(), MeshError> {
        let message = registration_signing_bytes(body, self.timestamp_ms, &self.nonce)?;
        let public: [u8; 32] = hex::decode(&body.device_public)
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?
            .try_into()
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?;
        let verifying_key = VerifyingKey::from_bytes(&public)
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?;
        let signature: [u8; 64] = hex::decode(&self.signature)
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?
            .try_into()
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?;
        verifying_key
            .verify_strict(&message, &Signature::from_bytes(&signature))
            .map_err(|_| {
                MeshError::with_context(
                    ErrorCode::InvalidSignature,
                    "relay registration device signature invalid",
                )
            })
    }

    pub fn encode(&self) -> Result<Vec<u8>, MeshError> {
        let body = serde_json::to_vec(self)
            .map_err(|error| MeshError::with_context(ErrorCode::InvalidFrame, error.to_string()))?;
        if body.len() > MAX_RELAY_REGISTRATION {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        let mut bytes = Vec::with_capacity(RELAY_REGISTER_MAGIC.len() + body.len());
        bytes.extend_from_slice(RELAY_REGISTER_MAGIC);
        bytes.extend_from_slice(&body);
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, MeshError> {
        if bytes.len() > RELAY_REGISTER_MAGIC.len() + MAX_RELAY_REGISTRATION {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        if !bytes.starts_with(RELAY_REGISTER_MAGIC) {
            return Err(MeshError::new(ErrorCode::InvalidFrame));
        }
        serde_json::from_slice(&bytes[RELAY_REGISTER_MAGIC.len()..]).map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidFrame, "relay registration JSON invalid")
        })
    }
}

fn registration_signing_bytes(
    body: &RelayTicketBody,
    timestamp_ms: u64,
    nonce: &str,
) -> Result<Vec<u8>, MeshError> {
    let body = serde_json::to_vec(body)
        .map_err(|error| MeshError::with_context(ErrorCode::InvalidFrame, error.to_string()))?;
    let mut bytes = Vec::with_capacity(RELAY_REGISTER_DOMAIN.len() + body.len() + 8 + nonce.len());
    bytes.extend_from_slice(RELAY_REGISTER_DOMAIN);
    bytes.extend_from_slice(&body);
    bytes.extend_from_slice(&timestamp_ms.to_be_bytes());
    bytes.extend_from_slice(nonce.as_bytes());
    Ok(bytes)
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RelayAck {
    pub version: u16,
    pub session_id: SessionId,
    pub slot: u8,
    pub peer_ready: bool,
    /// Authorization generation and expiry the relay accepted for this
    /// registration. Clients use them to confirm that a renewed ticket was
    /// actually applied, not merely fetched from the controller.
    #[serde(default)]
    pub ticket_generation: u64,
    #[serde(default)]
    pub expires_at_ms: u64,
    /// True only for the acknowledgement sent to the device that just
    /// registered. A peer-ready notice delivered to the other slot carries the
    /// same session values but must not be treated as confirmation of the
    /// receiver's own registration.
    #[serde(default = "default_registration_ack")]
    pub registration_ack: bool,
    /// UDP endpoint the relay observed for the peer in the other slot. It is
    /// the peer's source mapping toward the relay, which is often the domestic
    /// exit that STUN cannot discover under a destination-dependent
    /// accelerator. It is only a probe target; the signed PathCheck still
    /// authenticates the peer. Never present for a WSS-only peer.
    #[serde(default)]
    pub peer_udp_endpoint: Option<String>,
}

fn default_registration_ack() -> bool {
    true
}

impl RelayAck {
    pub fn encode(&self) -> Result<Vec<u8>, MeshError> {
        let body = serde_json::to_vec(self)
            .map_err(|error| MeshError::with_context(ErrorCode::InvalidFrame, error.to_string()))?;
        let mut bytes = Vec::with_capacity(RELAY_ACK_MAGIC.len() + body.len());
        bytes.extend_from_slice(RELAY_ACK_MAGIC);
        bytes.extend_from_slice(&body);
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, MeshError> {
        if !bytes.starts_with(RELAY_ACK_MAGIC) || bytes.len() > 2048 {
            return Err(MeshError::new(ErrorCode::InvalidFrame));
        }
        serde_json::from_slice(&bytes[RELAY_ACK_MAGIC.len()..])
            .map_err(|_| MeshError::with_context(ErrorCode::InvalidFrame, "relay ack JSON invalid"))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RelayData {
    pub session_id: SessionId,
    pub token: [u8; 32],
    pub payload: Vec<u8>,
}

impl RelayData {
    pub fn encode(&self) -> Result<Vec<u8>, MeshError> {
        if self.payload.len() > MAX_RELAY_DATA {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        let mut bytes = Vec::with_capacity(4 + 16 + 32 + 2 + self.payload.len());
        bytes.extend_from_slice(RELAY_DATA_MAGIC);
        bytes.extend_from_slice(self.session_id.as_bytes());
        bytes.extend_from_slice(&self.token);
        bytes.extend_from_slice(&(self.payload.len() as u16).to_be_bytes());
        bytes.extend_from_slice(&self.payload);
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, MeshError> {
        let header = 4 + 16 + 32 + 2;
        if bytes.len() < header || !bytes.starts_with(RELAY_DATA_MAGIC) {
            return Err(MeshError::new(ErrorCode::InvalidFrame));
        }
        let mut session = [0u8; 16];
        session.copy_from_slice(&bytes[4..20]);
        let mut token = [0u8; 32];
        token.copy_from_slice(&bytes[20..52]);
        let length = u16::from_be_bytes([bytes[52], bytes[53]]) as usize;
        if length > MAX_RELAY_DATA || bytes.len() != header + length {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        Ok(Self {
            session_id: SessionId::from_bytes(session),
            token,
            payload: bytes[header..].to_vec(),
        })
    }
}

pub fn relay_ticket_peer(ticket: &RelayTicketBody) -> Result<SocketAddr, MeshError> {
    ticket
        .relay_endpoint
        .parse()
        .map_err(|_| MeshError::with_context(ErrorCode::RelayUnavailable, "invalid relay endpoint"))
}

/// The relay ticket's device public key must be the device that signed the
/// registration. This is checked in addition to the Noise identity binding.
pub fn verify_ticket_device(
    ticket: &RelayTicketBody,
    record: &DeviceRecord,
) -> Result<(), MeshError> {
    if ticket.device_id != record.device_id || ticket.device_public != record.identity_public {
        return Err(MeshError::with_context(
            ErrorCode::RelayRejected,
            "relay ticket does not match the local device",
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::RelayTicketBody;
    use crate::identity::DeviceIdentity;

    fn ticket(identity: &DeviceIdentity) -> SignedByController<RelayTicketBody> {
        let signing = ed25519_dalek::SigningKey::generate(&mut crate::os_rng());
        SignedByController::sign(
            RelayTicketBody {
                version: P1_WIRE_VERSION,
                network_id: meshvia_types::NetworkId::from_bytes([2; 16]),
                session_id: SessionId::random(),
                relay_token: crate::wire::random_token_hex(),
                relay_endpoint: "127.0.0.1:9533".to_owned(),
                relay_wss_url: None,
                device_id: identity.device_id(),
                device_public: hex::encode(identity.identity_public()),
                slot: 0,
                expires_at_ms: now_ms() + 60_000,
                ticket_generation: 1,
            },
            crate::wire::CONTROLLER_KIND_RELAY_TICKET,
            60_000,
            &signing,
        )
        .unwrap()
    }

    #[test]
    fn registration_binds_ticket_and_device_signature() {
        let identity = DeviceIdentity::generate();
        let ticket = ticket(&identity);
        let registration = RelayRegistration::build(ticket.clone(), &identity).unwrap();
        registration.verify_device_signature(&ticket.body).unwrap();
        let bytes = registration.encode().unwrap();
        let decoded = RelayRegistration::decode(&bytes).unwrap();
        decoded.verify_device_signature(&ticket.body).unwrap();

        let mut tampered = decoded.clone();
        tampered.timestamp_ms += 1;
        assert!(tampered.verify_device_signature(&ticket.body).is_err());
    }

    #[test]
    fn relay_data_round_trip_and_bounds() {
        let data = RelayData {
            session_id: SessionId::random(),
            token: [9u8; 32],
            payload: vec![1u8; 200],
        };
        let bytes = data.encode().unwrap();
        assert_eq!(RelayData::decode(&bytes).unwrap(), data);
        let mut truncated = bytes.clone();
        truncated.pop();
        assert!(RelayData::decode(&truncated).is_err());
        let oversized = RelayData {
            session_id: SessionId::random(),
            token: [0u8; 32],
            payload: vec![0u8; MAX_RELAY_DATA + 1],
        };
        assert!(oversized.encode().is_err());
    }

    #[test]
    fn ack_round_trip() {
        let ack = RelayAck {
            version: P1_WIRE_VERSION,
            session_id: SessionId::random(),
            slot: 1,
            peer_ready: true,
            ticket_generation: 2,
            expires_at_ms: now_ms() + 60_000,
            registration_ack: true,
            peer_udp_endpoint: Some("203.0.113.5:40000".to_owned()),
        };
        assert_eq!(RelayAck::decode(&ack.encode().unwrap()).unwrap(), ack);
    }
}
