//! Versioned P1 wire formats and signed control envelopes.
//!
//! UDP frame layout (network byte order, frame version 3):
//!   magic "MV1" (3) | version u8 | kind u8 | key epoch u32 | session id (16)
//!   | datagram nonce u64 | payload len u16 | payload
//!
//! `Encrypted` payloads are Noise transport messages. The inner message kind,
//! sequence and application payload are encrypted and therefore authenticated.
//! Handshake and path-check payloads are pre-session control messages; path
//! checks carry an Ed25519 signature by the device identity so a plaintext
//! token alone cannot authenticate a path.
//!
//! The key epoch is explicit on the wire. A rekey can therefore move to any
//! higher epoch without relying on frame-kind parity, and the receiver can
//! dispatch current, pending and bounded old-epoch transports without trial
//! decryption.
//!
//! The datagram nonce is explicit for `Encrypted` frames. It is the Noise
//! transport nonce passed to the AEAD, so tampering with it fails
//! authentication. This is what lets UDP lose or reorder a datagram without
//! desynchronizing every later packet. Control frames carry nonce 0; a
//! non-zero nonce on a control frame is invalid. Frame version 3 is bound into
//! the Noise handshake prologue, so a peer that still speaks the sequential
//! nonce format (frame version 2) cannot complete a handshake and is rejected
//! instead of silently downgrading.

use ed25519_dalek::{Signature, Signer, VerifyingKey};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::time::{SystemTime, UNIX_EPOCH};

use meshvia_types::{ErrorCode, MeshError, NetworkId};

use crate::identity::{DeviceId, DeviceIdentity, DeviceRecord};

pub const P1_WIRE_VERSION: u16 = 1;
pub const P1_FRAME_VERSION: u8 = 3;
pub const FRAME_MAGIC: &[u8; 3] = b"MV1";
/// magic (3) + version (1) + kind (1) + epoch (4) + session (16)
/// + datagram nonce (8) + length (2).
pub const FRAME_HEADER_LEN: usize = 3 + 1 + 1 + 4 + 16 + 8 + 2;
/// Relay envelope before the P1 frame: magic (4) + session (16) + token (32)
/// + length (2).
pub const RELAY_ENVELOPE_LEN: usize = 4 + 16 + 32 + 2;
pub const MAX_FRAME_PAYLOAD: usize = 1400;
/// Largest datagram the receive path must be able to hold without truncation:
/// a relay envelope around a maximum P1 frame. A smaller receive buffer would
/// silently drop the tail of a valid frame on the relay path.
pub const MAX_DATAGRAM_LEN: usize = RELAY_ENVELOPE_LEN + FRAME_HEADER_LEN + MAX_FRAME_PAYLOAD;
pub const MAX_HANDSHAKE_PAYLOAD: usize = 1024;
/// Largest inner payload. A Noise transport message adds a 16-byte tag and the
/// inner header adds 5 bytes, so 1300 still fits inside `MAX_FRAME_PAYLOAD`.
/// This is sized for a 1280-byte IPv6 minimum MTU; it is not a general Jumbo
/// frame allowance.
pub const MAX_DATA_PAYLOAD: usize = 1300;
/// Maximum IP packet carried by one bridge message. Kept below the TUN MTU
/// handshake allowance so an IP packet is never fragmented by the bridge.
pub const MAX_IP_PACKET_PAYLOAD: usize = 1300;
pub const CONTROL_DOMAIN: &[u8] = b"meshvia-p1-control-v1";
pub const MAX_CONTROL_CLOCK_SKEW_MS: u64 = 120_000;
pub const PATH_CHECK_DOMAIN: &[u8] = b"meshvia-p1-path-check-v1";
pub const PATH_CHECK_ACK_DOMAIN: &[u8] = b"meshvia-p1-path-check-ack-v1";
pub const PATH_CHECK_MAX_AGE_MS: u64 = 5_000;
pub const MAX_SIGNED_CONTROLLER_TTL_MS: u64 = 10 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(try_from = "String", into = "String")]
pub struct SessionId([u8; 16]);

impl SessionId {
    pub fn random() -> Self {
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).expect("OS randomness");
        Self(bytes)
    }

    pub fn from_bytes(bytes: [u8; 16]) -> Self {
        Self(bytes)
    }

    pub fn as_bytes(&self) -> &[u8; 16] {
        &self.0
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0)
    }

    pub fn parse(value: &str) -> Result<Self, MeshError> {
        let bytes = hex::decode(value.trim()).map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidFrame, "session id is not valid hex")
        })?;
        let bytes: [u8; 16] = bytes.try_into().map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidFrame, "session id must be 16 bytes")
        })?;
        Ok(Self(bytes))
    }
}

impl TryFrom<String> for SessionId {
    type Error = MeshError;

    fn try_from(value: String) -> Result<Self, Self::Error> {
        Self::parse(&value)
    }
}

impl From<SessionId> for String {
    fn from(value: SessionId) -> Self {
        value.to_hex()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum FrameKind {
    Handshake = 1,
    Encrypted = 2,
    PathCheck = 3,
    PathCheckAck = 4,
    Rekey = 5,
}

impl FrameKind {
    fn from_byte(byte: u8) -> Result<Self, MeshError> {
        match byte {
            1 => Ok(Self::Handshake),
            2 => Ok(Self::Encrypted),
            3 => Ok(Self::PathCheck),
            4 => Ok(Self::PathCheckAck),
            5 => Ok(Self::Rekey),
            other => Err(MeshError::with_context(
                ErrorCode::InvalidFrame,
                format!("unknown P1 frame kind {other}"),
            )),
        }
    }

    pub fn is_encrypted(self) -> bool {
        matches!(self, Self::Encrypted)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Frame {
    pub kind: FrameKind,
    /// Key epoch. Handshake and path-check frames use epoch 0; encrypted
    /// frames use the epoch that produced their Noise transport keys.
    pub epoch: u32,
    pub session: SessionId,
    /// Noise transport nonce for `Encrypted` frames. Zero for control frames.
    pub nonce: u64,
    pub payload: Vec<u8>,
}

impl Frame {
    /// A control frame (handshake, path check, rekey envelope). Control frames
    /// are never Noise-encrypted and always carry nonce 0.
    pub fn control(
        kind: FrameKind,
        epoch: u32,
        session: SessionId,
        payload: Vec<u8>,
    ) -> Result<Self, MeshError> {
        if kind.is_encrypted() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidFrame,
                "encrypted frames require an explicit datagram nonce",
            ));
        }
        Ok(Self {
            kind,
            epoch,
            session,
            nonce: 0,
            payload,
        })
    }

    /// A Noise transport frame carrying its explicit datagram nonce.
    pub fn encrypted(epoch: u32, session: SessionId, nonce: u64, payload: Vec<u8>) -> Self {
        Self {
            kind: FrameKind::Encrypted,
            epoch,
            session,
            nonce,
            payload,
        }
    }

    pub fn encode(&self) -> Result<Vec<u8>, MeshError> {
        if self.payload.len() > MAX_FRAME_PAYLOAD {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        if !self.kind.is_encrypted() && self.nonce != 0 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidFrame,
                "control frames must carry nonce 0",
            ));
        }
        let mut bytes = Vec::with_capacity(FRAME_HEADER_LEN + self.payload.len());
        bytes.extend_from_slice(FRAME_MAGIC);
        bytes.push(P1_FRAME_VERSION);
        bytes.push(self.kind as u8);
        bytes.extend_from_slice(&self.epoch.to_be_bytes());
        bytes.extend_from_slice(self.session.as_bytes());
        bytes.extend_from_slice(&self.nonce.to_be_bytes());
        bytes.extend_from_slice(&(self.payload.len() as u16).to_be_bytes());
        bytes.extend_from_slice(&self.payload);
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, MeshError> {
        let header = FRAME_HEADER_LEN;
        if bytes.len() < header {
            return Err(MeshError::new(ErrorCode::InvalidFrame));
        }
        if &bytes[..3] != FRAME_MAGIC {
            return Err(MeshError::with_context(
                ErrorCode::InvalidFrame,
                "P1 frame magic mismatch",
            ));
        }
        if bytes[3] != P1_FRAME_VERSION {
            return Err(MeshError::with_context(
                ErrorCode::ProtocolVersionMismatch,
                format!(
                    "unsupported P1 frame version {}; this build requires {P1_FRAME_VERSION}",
                    bytes[3]
                ),
            ));
        }
        let kind = FrameKind::from_byte(bytes[4])?;
        let epoch = u32::from_be_bytes([bytes[5], bytes[6], bytes[7], bytes[8]]);
        let mut session = [0u8; 16];
        session.copy_from_slice(&bytes[9..25]);
        let nonce = u64::from_be_bytes([
            bytes[25], bytes[26], bytes[27], bytes[28], bytes[29], bytes[30], bytes[31], bytes[32],
        ]);
        let declared = u16::from_be_bytes([bytes[33], bytes[34]]) as usize;
        if !kind.is_encrypted() && nonce != 0 {
            return Err(MeshError::with_context(
                ErrorCode::InvalidFrame,
                "control frames must carry nonce 0",
            ));
        }
        if declared > MAX_FRAME_PAYLOAD {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        if bytes.len() != header + declared {
            return Err(MeshError::with_context(
                ErrorCode::InvalidFrame,
                "P1 frame length does not match its payload",
            ));
        }
        Ok(Self {
            kind,
            epoch,
            session: SessionId(session),
            nonce,
            payload: bytes[header..].to_vec(),
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum InnerKind {
    Data = 1,
    Ack = 2,
    Ping = 3,
    Pong = 4,
    Close = 5,
    Rekey = 6,
    /// A complete IPv4 or IPv6 packet. The enclosing Noise session, session
    /// token and pinned device identity authenticate the sender; the receiving
    /// bridge additionally validates the virtual source/destination addresses.
    IpPacket = 7,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InnerMessage {
    pub kind: InnerKind,
    pub sequence: u32,
    pub payload: Vec<u8>,
}

impl InnerMessage {
    pub fn data(sequence: u32, payload: Vec<u8>) -> Result<Self, MeshError> {
        if payload.len() > MAX_DATA_PAYLOAD {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        Ok(Self {
            kind: InnerKind::Data,
            sequence,
            payload,
        })
    }

    pub fn ack(sequence: u32) -> Self {
        Self {
            kind: InnerKind::Ack,
            sequence,
            payload: Vec::new(),
        }
    }

    pub fn ping(nonce: u32) -> Self {
        Self {
            kind: InnerKind::Ping,
            sequence: nonce,
            payload: Vec::new(),
        }
    }

    pub fn pong(nonce: u32) -> Self {
        Self {
            kind: InnerKind::Pong,
            sequence: nonce,
            payload: Vec::new(),
        }
    }

    pub fn close() -> Self {
        Self {
            kind: InnerKind::Close,
            sequence: 0,
            payload: Vec::new(),
        }
    }

    pub fn rekey(payload: Vec<u8>) -> Result<Self, MeshError> {
        if payload.len() > MAX_DATA_PAYLOAD {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        Ok(Self {
            kind: InnerKind::Rekey,
            sequence: 0,
            payload,
        })
    }

    /// Carries one complete IP packet. `sequence` is diagnostic ordering only;
    /// the bridge never reassembles, so the payload must be a whole packet.
    pub fn ip_packet(sequence: u32, payload: Vec<u8>) -> Result<Self, MeshError> {
        if payload.len() > MAX_IP_PACKET_PAYLOAD {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        Ok(Self {
            kind: InnerKind::IpPacket,
            sequence,
            payload,
        })
    }

    pub fn encode(&self) -> Result<Vec<u8>, MeshError> {
        if self.payload.len() > MAX_DATA_PAYLOAD {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        let mut bytes = Vec::with_capacity(5 + self.payload.len());
        bytes.push(self.kind as u8);
        bytes.extend_from_slice(&self.sequence.to_be_bytes());
        bytes.extend_from_slice(&self.payload);
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, MeshError> {
        if bytes.len() < 5 {
            return Err(MeshError::new(ErrorCode::InvalidFrame));
        }
        if bytes.len() > 5 + MAX_DATA_PAYLOAD {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        let kind = match bytes[0] {
            1 => InnerKind::Data,
            2 => InnerKind::Ack,
            3 => InnerKind::Ping,
            4 => InnerKind::Pong,
            5 => InnerKind::Close,
            6 => InnerKind::Rekey,
            7 => InnerKind::IpPacket,
            other => {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidFrame,
                    format!("unknown P1 inner kind {other}"),
                ));
            }
        };
        let sequence = u32::from_be_bytes([bytes[1], bytes[2], bytes[3], bytes[4]]);
        Ok(Self {
            kind,
            sequence,
            payload: bytes[5..].to_vec(),
        })
    }
}

/// Rekey control message carried inside the current (or pending) Noise
/// transport. The enclosing ciphertext authenticates it, so it is unsigned;
/// it still repeats the network/session binding so an accidental cross-session
/// delivery fails closed before touching key state.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RekeyMessage {
    pub version: u16,
    pub network_id: NetworkId,
    pub session_id: SessionId,
    pub rekey_id: String,
    pub epoch: u32,
    pub step: u8,
    pub initiator: DeviceId,
    pub responder: DeviceId,
    pub payload: String,
    pub sent_at_ms: u64,
    #[serde(default)]
    pub signer: Option<DeviceId>,
    #[serde(default)]
    pub signature: String,
}

pub const REKEY_START: u8 = 1;
pub const REKEY_REPLY: u8 = 2;
pub const REKEY_FINISH: u8 = 3;
pub const REKEY_READY: u8 = 4;
pub const REKEY_RESET: u8 = 5;
pub const REKEY_CONTROL_DOMAIN: &[u8] = b"meshvia-p1-rekey-control-v1";

impl RekeyMessage {
    #[allow(clippy::too_many_arguments)]
    pub fn new(
        network_id: NetworkId,
        session_id: SessionId,
        rekey_id: String,
        epoch: u32,
        step: u8,
        initiator: DeviceId,
        responder: DeviceId,
        payload: Vec<u8>,
    ) -> Self {
        Self {
            version: P1_WIRE_VERSION,
            network_id,
            session_id,
            rekey_id,
            epoch,
            step,
            initiator,
            responder,
            payload: hex::encode(payload),
            sent_at_ms: now_ms(),
            signer: None,
            signature: String::new(),
        }
    }

    fn signing_bytes(&self) -> Result<Vec<u8>, MeshError> {
        let network = self.network_id.as_bytes();
        let rekey_id = hex::decode(&self.rekey_id)
            .map_err(|_| MeshError::with_context(ErrorCode::InvalidFrame, "rekey id is not hex"))?;
        let signer = self.signer.ok_or_else(|| {
            MeshError::with_context(ErrorCode::InvalidSignature, "rekey signer is missing")
        })?;
        let mut bytes = Vec::with_capacity(
            REKEY_CONTROL_DOMAIN.len()
                + 2
                + 16
                + 16
                + rekey_id.len()
                + 4
                + 1
                + 32
                + 32
                + self.payload.len()
                + 8
                + 32,
        );
        bytes.extend_from_slice(REKEY_CONTROL_DOMAIN);
        bytes.extend_from_slice(&self.version.to_be_bytes());
        bytes.extend_from_slice(network);
        bytes.extend_from_slice(self.session_id.as_bytes());
        bytes.extend_from_slice(&rekey_id);
        bytes.extend_from_slice(&self.epoch.to_be_bytes());
        bytes.push(self.step);
        bytes.extend_from_slice(self.initiator.as_bytes());
        bytes.extend_from_slice(self.responder.as_bytes());
        bytes.extend_from_slice(self.payload.as_bytes());
        bytes.extend_from_slice(&self.sent_at_ms.to_be_bytes());
        bytes.extend_from_slice(signer.as_bytes());
        Ok(bytes)
    }

    /// Signs the message with the device long-term key. Used for `Ready`, which
    /// is sent outside the old transport and must not be spoofable by an
    /// on-path attacker. Noise itself authenticates the handshake messages.
    pub fn sign(&mut self, identity: &DeviceIdentity) -> Result<(), MeshError> {
        if identity.device_id() != self.initiator && identity.device_id() != self.responder {
            return Err(MeshError::with_context(
                ErrorCode::InvalidSignature,
                "rekey signer is not a participant",
            ));
        }
        self.signer = Some(identity.device_id());
        self.signature = hex::encode(identity.sign(&self.signing_bytes()?));
        Ok(())
    }

    pub fn verify_signed(&self, peer: &DeviceRecord) -> Result<(), MeshError> {
        if self.signer != Some(peer.device_id) {
            return Err(MeshError::new(ErrorCode::UntrustedDevice));
        }
        let signature = hex::decode(&self.signature).map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidSignature, "rekey signature is not hex")
        })?;
        peer.verify_identity_signature(&self.signing_bytes()?, &signature)
    }

    pub fn is_fresh(&self, now: u64) -> bool {
        now.abs_diff(self.sent_at_ms) <= PATH_CHECK_MAX_AGE_MS
    }

    pub fn handshake_payload(&self) -> Result<Vec<u8>, MeshError> {
        hex::decode(&self.payload).map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidFrame, "rekey payload is not valid hex")
        })
    }

    pub fn encode(&self) -> Result<Vec<u8>, MeshError> {
        let bytes = serde_json::to_vec(self)
            .map_err(|error| MeshError::with_context(ErrorCode::InvalidFrame, error.to_string()))?;
        if bytes.len() > MAX_FRAME_PAYLOAD {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        Ok(bytes)
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, MeshError> {
        if bytes.len() > MAX_FRAME_PAYLOAD {
            return Err(MeshError::new(ErrorCode::FrameTooLarge));
        }
        let message: Self = serde_json::from_slice(bytes)
            .map_err(|_| MeshError::with_context(ErrorCode::InvalidFrame, "rekey JSON invalid"))?;
        if message.version != P1_WIRE_VERSION {
            return Err(MeshError::new(ErrorCode::ProtocolVersionMismatch));
        }
        if message.rekey_id.len() != 32 || hex::decode(&message.rekey_id).is_err() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidFrame,
                "rekey id must be 16 bytes of hex",
            ));
        }
        if !(REKEY_START..=REKEY_RESET).contains(&message.step) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidFrame,
                "invalid rekey step",
            ));
        }
        if message.sent_at_ms.abs_diff(now_ms()) > MAX_CONTROL_CLOCK_SKEW_MS {
            return Err(MeshError::with_context(
                ErrorCode::InvalidFrame,
                "rekey message is outside the allowed clock window",
            ));
        }
        Ok(message)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PathCheck {
    pub version: u16,
    pub network_id: String,
    pub session_id: SessionId,
    pub token: String,
    pub attempt_id: u32,
    pub challenge: String,
    pub sent_at_ms: u64,
    pub from_device: DeviceId,
    pub to_device: DeviceId,
    pub signature: String,
}

impl PathCheck {
    pub fn new(
        network_id: NetworkId,
        session_id: SessionId,
        token: String,
        attempt_id: u32,
        from_device: DeviceId,
        to_device: DeviceId,
    ) -> Self {
        Self {
            version: P1_WIRE_VERSION,
            network_id: network_id.to_hex(),
            session_id,
            token,
            attempt_id,
            challenge: random_nonce_hex(),
            sent_at_ms: now_ms(),
            from_device,
            to_device,
            signature: String::new(),
        }
    }

    fn signing_bytes(&self) -> Result<Vec<u8>, MeshError> {
        let token = token_bytes(&self.token)?;
        let challenge = parse_hex_16(&self.challenge, "path-check challenge")?;
        let network = NetworkId::from_hex(&self.network_id).map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidFrame, "path-check network id is invalid")
        })?;
        let mut bytes =
            Vec::with_capacity(PATH_CHECK_DOMAIN.len() + 2 + 16 + 16 + 32 + 4 + 16 + 8 + 32 + 32);
        bytes.extend_from_slice(PATH_CHECK_DOMAIN);
        bytes.extend_from_slice(&self.version.to_be_bytes());
        bytes.extend_from_slice(network.as_bytes());
        bytes.extend_from_slice(self.session_id.as_bytes());
        bytes.extend_from_slice(&token);
        bytes.extend_from_slice(&self.attempt_id.to_be_bytes());
        bytes.extend_from_slice(&challenge);
        bytes.extend_from_slice(&self.sent_at_ms.to_be_bytes());
        bytes.extend_from_slice(self.from_device.as_bytes());
        bytes.extend_from_slice(self.to_device.as_bytes());
        Ok(bytes)
    }

    pub fn sign(&mut self, identity: &DeviceIdentity) -> Result<(), MeshError> {
        if identity.device_id() != self.from_device {
            return Err(MeshError::with_context(
                ErrorCode::InvalidSignature,
                "path check signer does not match its claimed device",
            ));
        }
        self.signature = hex::encode(identity.sign(&self.signing_bytes()?));
        Ok(())
    }

    pub fn verify(&self, peer: &DeviceRecord) -> Result<(), MeshError> {
        if self.version != P1_WIRE_VERSION {
            return Err(MeshError::new(ErrorCode::ProtocolVersionMismatch));
        }
        if self.from_device != peer.device_id {
            return Err(MeshError::new(ErrorCode::UntrustedDevice));
        }
        let signature = hex::decode(&self.signature).map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidSignature,
                "path check signature is not hex",
            )
        })?;
        peer.verify_identity_signature(&self.signing_bytes()?, &signature)
    }

    pub fn is_fresh(&self, now: u64) -> bool {
        now.abs_diff(self.sent_at_ms) <= PATH_CHECK_MAX_AGE_MS
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct PathCheckAck {
    pub version: u16,
    pub network_id: String,
    pub session_id: SessionId,
    pub attempt_id: u32,
    pub challenge: String,
    pub sent_at_ms: u64,
    pub from_device: DeviceId,
    pub to_device: DeviceId,
    pub responder: DeviceId,
    pub observed_from: String,
    pub signature: String,
}

impl PathCheckAck {
    pub fn new(
        check: &PathCheck,
        responder: DeviceId,
        observed_from: std::net::SocketAddr,
    ) -> Self {
        Self {
            version: P1_WIRE_VERSION,
            network_id: check.network_id.clone(),
            session_id: check.session_id,
            attempt_id: check.attempt_id,
            challenge: check.challenge.clone(),
            sent_at_ms: now_ms(),
            from_device: check.from_device,
            to_device: check.to_device,
            responder,
            observed_from: observed_from.to_string(),
            signature: String::new(),
        }
    }

    fn signing_bytes(&self) -> Result<Vec<u8>, MeshError> {
        let challenge = parse_hex_16(&self.challenge, "path-check ack challenge")?;
        let network = NetworkId::from_hex(&self.network_id).map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidFrame,
                "path-check ack network id is invalid",
            )
        })?;
        let mut bytes = Vec::with_capacity(
            PATH_CHECK_ACK_DOMAIN.len()
                + 2
                + 16
                + 16
                + 4
                + 16
                + 8
                + 32
                + 32
                + 32
                + self.observed_from.len(),
        );
        bytes.extend_from_slice(PATH_CHECK_ACK_DOMAIN);
        bytes.extend_from_slice(&self.version.to_be_bytes());
        bytes.extend_from_slice(network.as_bytes());
        bytes.extend_from_slice(self.session_id.as_bytes());
        bytes.extend_from_slice(&self.attempt_id.to_be_bytes());
        bytes.extend_from_slice(&challenge);
        bytes.extend_from_slice(&self.sent_at_ms.to_be_bytes());
        bytes.extend_from_slice(self.from_device.as_bytes());
        bytes.extend_from_slice(self.to_device.as_bytes());
        bytes.extend_from_slice(self.responder.as_bytes());
        bytes.extend_from_slice(self.observed_from.as_bytes());
        Ok(bytes)
    }

    pub fn sign(&mut self, identity: &DeviceIdentity) -> Result<(), MeshError> {
        if identity.device_id() != self.responder {
            return Err(MeshError::with_context(
                ErrorCode::InvalidSignature,
                "path check ack signer does not match its claimed device",
            ));
        }
        self.signature = hex::encode(identity.sign(&self.signing_bytes()?));
        Ok(())
    }

    pub fn verify(&self, peer: &DeviceRecord) -> Result<(), MeshError> {
        if self.version != P1_WIRE_VERSION {
            return Err(MeshError::new(ErrorCode::ProtocolVersionMismatch));
        }
        if self.responder != peer.device_id {
            return Err(MeshError::new(ErrorCode::UntrustedDevice));
        }
        let signature = hex::decode(&self.signature).map_err(|_| {
            MeshError::with_context(
                ErrorCode::InvalidSignature,
                "path check ack signature is not hex",
            )
        })?;
        peer.verify_identity_signature(&self.signing_bytes()?, &signature)
    }

    pub fn is_fresh(&self, now: u64) -> bool {
        now.abs_diff(self.sent_at_ms) <= PATH_CHECK_MAX_AGE_MS
    }
}

fn parse_hex_16(value: &str, field: &str) -> Result<[u8; 16], MeshError> {
    let bytes = hex::decode(value.trim()).map_err(|_| {
        MeshError::with_context(ErrorCode::InvalidFrame, format!("{field} is not valid hex"))
    })?;
    bytes.try_into().map_err(|_| {
        MeshError::with_context(ErrorCode::InvalidFrame, format!("{field} must be 16 bytes"))
    })
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

pub fn random_nonce_hex() -> String {
    let mut bytes = [0u8; 16];
    getrandom::fill(&mut bytes).expect("OS randomness");
    hex::encode(bytes)
}

pub fn random_token_hex() -> String {
    let mut bytes = [0u8; 32];
    getrandom::fill(&mut bytes).expect("OS randomness");
    hex::encode(bytes)
}

pub fn token_bytes(token: &str) -> Result<[u8; 32], MeshError> {
    let bytes = hex::decode(token.trim()).map_err(|_| {
        MeshError::with_context(ErrorCode::InvalidConfiguration, "token is not valid hex")
    })?;
    bytes.try_into().map_err(|_| {
        MeshError::with_context(ErrorCode::InvalidConfiguration, "token must be 32 bytes")
    })
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SignedRequest<T> {
    pub version: u16,
    pub device_id: DeviceId,
    pub timestamp_ms: u64,
    pub nonce: String,
    pub body: T,
    pub signature: String,
}

impl<T: Serialize> SignedRequest<T> {
    pub fn sign(body: T, identity: &DeviceIdentity) -> Result<Self, MeshError> {
        let timestamp_ms = now_ms();
        let nonce = random_nonce_hex();
        let canonical = canonical_request(
            P1_WIRE_VERSION,
            &identity.device_id(),
            timestamp_ms,
            &nonce,
            &body,
        )?;
        Ok(Self {
            version: P1_WIRE_VERSION,
            device_id: identity.device_id(),
            timestamp_ms,
            nonce,
            body,
            signature: hex::encode(identity.sign(&canonical)),
        })
    }
}

impl<T: Serialize + DeserializeOwned> SignedRequest<T> {
    pub fn verify_with(&self, record: &DeviceRecord) -> Result<(), MeshError> {
        if self.version != P1_WIRE_VERSION {
            return Err(MeshError::with_context(
                ErrorCode::ProtocolVersionMismatch,
                format!("unsupported control request version {}", self.version),
            ));
        }
        if self.device_id != record.device_id {
            return Err(MeshError::new(ErrorCode::UntrustedDevice));
        }
        record.verify()?;
        self.verify_timestamp()?;
        let canonical = canonical_request(
            self.version,
            &self.device_id,
            self.timestamp_ms,
            &self.nonce,
            &self.body,
        )?;
        let signature = hex::decode(&self.signature).map_err(|_| {
            MeshError::with_context(ErrorCode::InvalidSignature, "request signature is not hex")
        })?;
        record.verify_identity_signature(&canonical, &signature)
    }

    pub fn verify_unsigned(&self) -> Result<(), MeshError> {
        if self.version != P1_WIRE_VERSION {
            return Err(MeshError::new(ErrorCode::ProtocolVersionMismatch));
        }
        self.verify_timestamp()
    }

    fn verify_timestamp(&self) -> Result<(), MeshError> {
        let now = now_ms();
        let skew = now.abs_diff(self.timestamp_ms);
        if skew > MAX_CONTROL_CLOCK_SKEW_MS {
            return Err(MeshError::with_context(
                ErrorCode::InvalidSignature,
                "control request timestamp is outside the allowed clock skew",
            ));
        }
        if self.nonce.len() != 32 || hex::decode(&self.nonce).is_err() {
            return Err(MeshError::with_context(
                ErrorCode::InvalidSignature,
                "control request nonce must be 16 bytes of hex",
            ));
        }
        Ok(())
    }
}

fn canonical_request<T: Serialize>(
    version: u16,
    device_id: &DeviceId,
    timestamp_ms: u64,
    nonce: &str,
    body: &T,
) -> Result<Vec<u8>, MeshError> {
    let body = serde_json::to_vec(body).map_err(|error| {
        MeshError::with_context(
            ErrorCode::InvalidFrame,
            format!("body encode failed: {error}"),
        )
    })?;
    let mut bytes =
        Vec::with_capacity(CONTROL_DOMAIN.len() + 2 + 32 + 8 + nonce.len() + body.len());
    bytes.extend_from_slice(CONTROL_DOMAIN);
    bytes.extend_from_slice(&version.to_be_bytes());
    bytes.extend_from_slice(device_id.as_bytes());
    bytes.extend_from_slice(&timestamp_ms.to_be_bytes());
    bytes.extend_from_slice(nonce.as_bytes());
    bytes.extend_from_slice(&body);
    Ok(bytes)
}

/// A controller-signed value (membership, signaling responses, relay tickets).
/// The signature covers a protocol version, an explicit response `kind`, the
/// issuance window and the JSON body. `kind` prevents cross-response signature
/// confusion; the window bounds replay of an old but valid signature.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SignedByController<T> {
    pub version: u16,
    pub kind: String,
    pub issued_at_ms: u64,
    pub expires_at_ms: u64,
    pub body: T,
    pub controller_public: String,
    pub signature: String,
}

impl<T: Serialize> SignedByController<T> {
    pub fn sign(
        body: T,
        kind: impl Into<String>,
        ttl_ms: u64,
        controller_signing_key: &ed25519_dalek::SigningKey,
    ) -> Result<Self, MeshError> {
        let issued_at_ms = now_ms();
        let ttl_ms = ttl_ms.clamp(1_000, MAX_SIGNED_CONTROLLER_TTL_MS);
        let public = controller_signing_key.verifying_key().to_bytes();
        let kind = kind.into();
        let canonical = controller_signing_bytes(
            P1_WIRE_VERSION,
            &kind,
            issued_at_ms,
            issued_at_ms + ttl_ms,
            &body,
        )?;
        Ok(Self {
            version: P1_WIRE_VERSION,
            kind,
            issued_at_ms,
            expires_at_ms: issued_at_ms + ttl_ms,
            body,
            controller_public: hex::encode(public),
            signature: hex::encode(controller_signing_key.sign(&canonical).to_bytes()),
        })
    }
}

impl<T: Serialize + DeserializeOwned> SignedByController<T> {
    pub fn verify(
        &self,
        expected_public: Option<&[u8; 32]>,
        expected_kind: &str,
    ) -> Result<(), MeshError> {
        self.verify_inner(expected_public, expected_kind, true)
    }

    /// Verify the controller's signature, kind and pinned key without
    /// requiring a fresh signing window. Use this for controller-attested
    /// historical facts inside a fresh response, such as an expired grant or
    /// a persisted revocation. The outer response must still be fresh.
    pub fn verify_signature_only(
        &self,
        expected_public: Option<&[u8; 32]>,
        expected_kind: &str,
    ) -> Result<(), MeshError> {
        self.verify_inner(expected_public, expected_kind, false)
    }

    /// Verify a durable controller statement such as a revocation.
    ///
    /// Revocations are persistent facts: replaying one can only remove
    /// authorization, so rejecting an old-but-genuine revocation would make
    /// the controller's persisted state unusable after the short response
    /// signing window. The outer control response still has to be fresh;
    /// this method only skips the freshness check for the embedded fact.
    pub fn verify_persistent(
        &self,
        expected_public: Option<&[u8; 32]>,
        expected_kind: &str,
    ) -> Result<(), MeshError> {
        self.verify_signature_only(expected_public, expected_kind)
    }

    fn verify_inner(
        &self,
        expected_public: Option<&[u8; 32]>,
        expected_kind: &str,
        enforce_window: bool,
    ) -> Result<(), MeshError> {
        if self.version != P1_WIRE_VERSION {
            return Err(MeshError::new(ErrorCode::ProtocolVersionMismatch));
        }
        if self.kind != expected_kind {
            return Err(MeshError::with_context(
                ErrorCode::InvalidSignature,
                "controller response kind does not match the expected response",
            ));
        }
        let public: [u8; 32] = hex::decode(&self.controller_public)
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?
            .try_into()
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?;
        if let Some(expected) = expected_public {
            if expected != &public {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidSignature,
                    "controller public key does not match the pinned key",
                ));
            }
        }
        if enforce_window {
            let now = now_ms();
            if self.expires_at_ms < self.issued_at_ms
                || self.expires_at_ms - self.issued_at_ms > MAX_SIGNED_CONTROLLER_TTL_MS
                || now.saturating_add(MAX_CONTROL_CLOCK_SKEW_MS) < self.issued_at_ms
                || now > self.expires_at_ms.saturating_add(MAX_CONTROL_CLOCK_SKEW_MS)
            {
                return Err(MeshError::with_context(
                    ErrorCode::InvalidSignature,
                    "controller response is outside its signing window",
                ));
            }
        }
        let verifying_key = VerifyingKey::from_bytes(&public)
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?;
        let signature: [u8; 64] = hex::decode(&self.signature)
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?
            .try_into()
            .map_err(|_| MeshError::new(ErrorCode::InvalidSignature))?;
        verifying_key
            .verify_strict(
                &controller_signing_bytes(
                    self.version,
                    &self.kind,
                    self.issued_at_ms,
                    self.expires_at_ms,
                    &self.body,
                )?,
                &Signature::from_bytes(&signature),
            )
            .map_err(|_| {
                MeshError::with_context(
                    ErrorCode::InvalidSignature,
                    "controller signature verification failed",
                )
            })
    }
}

fn controller_signing_bytes<T: Serialize>(
    version: u16,
    kind: &str,
    issued_at_ms: u64,
    expires_at_ms: u64,
    body: &T,
) -> Result<Vec<u8>, MeshError> {
    let body = serde_json::to_vec(body).map_err(|error| {
        MeshError::with_context(
            ErrorCode::InvalidFrame,
            format!("body encode failed: {error}"),
        )
    })?;
    let mut bytes = Vec::with_capacity(
        b"meshvia-p1-controller-signed-v1".len() + 2 + kind.len() + 8 + 8 + body.len(),
    );
    bytes.extend_from_slice(b"meshvia-p1-controller-signed-v1");
    bytes.extend_from_slice(&version.to_be_bytes());
    bytes.extend_from_slice(kind.as_bytes());
    bytes.extend_from_slice(&issued_at_ms.to_be_bytes());
    bytes.extend_from_slice(&expires_at_ms.to_be_bytes());
    bytes.extend_from_slice(&body);
    Ok(bytes)
}

pub const CONTROLLER_KIND_MEMBERS: &str = "network-members-v1";
pub const CONTROLLER_KIND_EVENTS: &str = "network-events-v1";
pub const CONTROLLER_KIND_CREATE: &str = "network-create-v1";
pub const CONTROLLER_KIND_INVITE: &str = "invite-create-v1";
pub const CONTROLLER_KIND_JOIN: &str = "join-request-v1";
pub const CONTROLLER_KIND_JOIN_STATUS: &str = "join-status-v1";
pub const CONTROLLER_KIND_PENDING_JOINS: &str = "pending-joins-v1";
pub const CONTROLLER_KIND_APPROVE: &str = "join-approve-v1";
pub const CONTROLLER_KIND_REJECT: &str = "join-reject-v1";
pub const CONTROLLER_KIND_UPDATE_DEVICE: &str = "device-update-v1";
pub const CONTROLLER_KIND_REVOKE: &str = "network-revoke-v1";
pub const CONTROLLER_KIND_SHARE_CODE_SET: &str = "share-code-set-v1";
pub const CONTROLLER_KIND_SHARE_CODE_CLEAR: &str = "share-code-clear-v1";
pub const CONTROLLER_KIND_SHARE_REQUEST: &str = "share-request-v1";
pub const CONTROLLER_KIND_SHARE_STATUS: &str = "share-status-v1";
pub const CONTROLLER_KIND_SHARE_PENDING: &str = "share-pending-v1";
pub const CONTROLLER_KIND_SHARE_APPROVE: &str = "share-approve-v1";
pub const CONTROLLER_KIND_SHARE_REJECT: &str = "share-reject-v1";
pub const CONTROLLER_KIND_CANDIDATES: &str = "candidate-query-v1";
pub const CONTROLLER_KIND_PUBLISH_CANDIDATES: &str = "candidates-publish-v1";
pub const CONTROLLER_KIND_OFFER: &str = "connect-offer-v1";
pub const CONTROLLER_KIND_PENDING_OFFERS: &str = "pending-offers-v1";
pub const CONTROLLER_KIND_ACCEPT_OFFER: &str = "accept-offer-v1";
pub const CONTROLLER_KIND_OFFER_STATUS: &str = "offer-status-v1";
pub const CONTROLLER_KIND_RELAY_TICKET: &str = "relay-ticket-v1";
pub const CONTROLLER_KIND_RELAY_REVOCATION: &str = "relay-revocation-v1";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_receive_buffer_covers_the_largest_valid_datagrams() {
        // Direct: one maximum frame. Relay: one maximum relay payload. The
        // receive buffer must hold either without silent truncation.
        let direct = FRAME_HEADER_LEN + MAX_FRAME_PAYLOAD;
        let relay = RELAY_ENVELOPE_LEN + crate::relay::MAX_RELAY_DATA;
        assert!(direct <= MAX_DATAGRAM_LEN);
        assert!(relay <= MAX_DATAGRAM_LEN);
        let frame = Frame {
            kind: FrameKind::Encrypted,
            epoch: 3,
            session: SessionId::from_bytes([9u8; 16]),
            nonce: 7,
            payload: vec![0; MAX_FRAME_PAYLOAD],
        };
        assert_eq!(frame.encode().unwrap().len(), direct);
        let relayed = crate::relay::RelayData {
            session_id: frame.session,
            token: [0u8; 32],
            payload: vec![0; crate::relay::MAX_RELAY_DATA],
        };
        assert_eq!(relayed.encode().unwrap().len(), relay);
    }

    #[test]
    fn frames_round_trip_and_reject_truncation_or_inflation() {
        let frame = Frame {
            kind: FrameKind::Encrypted,
            epoch: 0,
            session: SessionId::from_bytes([7u8; 16]),
            nonce: 42,
            payload: vec![1, 2, 3, 4],
        };
        let bytes = frame.encode().unwrap();
        assert_eq!(Frame::decode(&bytes).unwrap(), frame);
        assert!(Frame::decode(&bytes[..bytes.len() - 1]).is_err());
        let mut inflated = bytes.clone();
        inflated.extend_from_slice(&[0]);
        assert!(Frame::decode(&inflated).is_err());

        let mut bad_magic = bytes.clone();
        bad_magic[0] = b'X';
        assert!(Frame::decode(&bad_magic).is_err());

        let mut old_version = bytes.clone();
        old_version[3] = 2;
        assert_eq!(
            Frame::decode(&old_version).unwrap_err().code,
            ErrorCode::ProtocolVersionMismatch
        );

        let oversized = Frame {
            kind: FrameKind::Encrypted,
            epoch: 1,
            session: SessionId::random(),
            nonce: 1,
            payload: vec![0; MAX_FRAME_PAYLOAD + 1],
        };
        assert_eq!(
            oversized.encode().unwrap_err().code,
            ErrorCode::FrameTooLarge
        );
        let with_epoch = Frame {
            kind: FrameKind::Encrypted,
            epoch: 7,
            session: SessionId::random(),
            nonce: 9,
            payload: vec![1],
        };
        let decoded = Frame::decode(&with_epoch.encode().unwrap()).unwrap();
        assert_eq!(decoded.epoch, 7);
        assert_eq!(decoded.nonce, 9);
    }

    #[test]
    fn control_frames_reject_a_nonzero_datagram_nonce() {
        let frame = Frame {
            kind: FrameKind::PathCheck,
            epoch: 0,
            session: SessionId::random(),
            nonce: 1,
            payload: vec![1],
        };
        assert_eq!(frame.encode().unwrap_err().code, ErrorCode::InvalidFrame);
        let mut bytes = Frame::control(FrameKind::PathCheck, 0, SessionId::random(), vec![1])
            .unwrap()
            .encode()
            .unwrap();
        bytes[25..33].copy_from_slice(&1u64.to_be_bytes());
        assert_eq!(
            Frame::decode(&bytes).unwrap_err().code,
            ErrorCode::InvalidFrame
        );
        assert!(Frame::control(FrameKind::Encrypted, 0, SessionId::random(), vec![1]).is_err());
    }

    #[test]
    fn inner_messages_round_trip_and_reject_bad_kind() {
        let message = InnerMessage::data(42, vec![9; 64]).unwrap();
        assert_eq!(
            InnerMessage::decode(&message.encode().unwrap()).unwrap(),
            message
        );
        assert!(InnerMessage::decode(&[99, 0, 0, 0, 0]).is_err());
        assert!(InnerMessage::decode(&[1, 0]).is_err());
        let rekey = InnerMessage::rekey(b"payload".to_vec()).unwrap();
        assert_eq!(
            InnerMessage::decode(&rekey.encode().unwrap()).unwrap(),
            rekey
        );
        let ip = InnerMessage::ip_packet(7, vec![0x45; 1280]).unwrap();
        assert_eq!(ip.kind, InnerKind::IpPacket);
        assert_eq!(InnerMessage::decode(&ip.encode().unwrap()).unwrap(), ip);
        assert_eq!(
            InnerMessage::ip_packet(0, vec![0; MAX_IP_PACKET_PAYLOAD + 1])
                .unwrap_err()
                .code,
            ErrorCode::FrameTooLarge
        );
    }

    #[test]
    fn signed_request_detects_body_tampering_and_replay_window() {
        let identity = DeviceIdentity::generate();
        let record = identity.record("Node A");
        let mut request = SignedRequest::sign("hello".to_owned(), &identity).unwrap();
        request.verify_with(&record).unwrap();
        request.body = "tampered".to_owned();
        assert_eq!(
            request.verify_with(&record).unwrap_err().code,
            ErrorCode::InvalidSignature
        );
        request.body = "hello".to_owned();
        request.timestamp_ms = 1;
        assert_eq!(
            request.verify_with(&record).unwrap_err().code,
            ErrorCode::InvalidSignature
        );
    }

    #[test]
    fn path_check_signature_binds_device_network_session_and_challenge() {
        let identity = DeviceIdentity::generate();
        let record = identity.record("Node A");
        let network = NetworkId::from_bytes([5; 16]);
        let peer = DeviceIdentity::generate();
        let mut check = PathCheck::new(
            network,
            SessionId::random(),
            random_token_hex(),
            1,
            identity.device_id(),
            peer.device_id(),
        );
        check.sign(&identity).unwrap();
        check.verify(&record).unwrap();
        let mut wrong_net = check.clone();
        wrong_net.network_id = NetworkId::from_bytes([6; 16]).to_hex();
        assert_eq!(
            wrong_net.verify(&record).unwrap_err().code,
            ErrorCode::InvalidSignature
        );
        let mut wrong_session = check.clone();
        wrong_session.session_id = SessionId::random();
        assert!(wrong_session.verify(&record).is_err());
        let mut wrong_challenge = check.clone();
        wrong_challenge.challenge = random_nonce_hex();
        assert!(wrong_challenge.verify(&record).is_err());
        let mut tampered = check.clone();
        tampered.attempt_id += 1;
        assert!(tampered.verify(&record).is_err());
        let other_record = DeviceIdentity::generate().record("Node C");
        assert_eq!(
            check.verify(&other_record).unwrap_err().code,
            ErrorCode::UntrustedDevice
        );
        let mut ack = PathCheckAck::new(
            &check,
            peer.device_id(),
            "203.0.113.5:4000".parse().unwrap(),
        );
        ack.sign(&peer).unwrap();
        let peer_record = peer.record("Node B");
        ack.verify(&peer_record).unwrap();
        let mut ack_tampered = ack.clone();
        ack_tampered.observed_from = "203.0.113.6:4000".to_owned();
        assert!(ack_tampered.verify(&peer_record).is_err());
    }

    #[test]
    fn rekey_message_rejects_cross_session_and_invalid_ids() {
        let network = NetworkId::from_bytes([7; 16]);
        let session = SessionId::random();
        let a = DeviceIdentity::generate();
        let b = DeviceIdentity::generate();
        let message = RekeyMessage::new(
            network,
            session,
            random_nonce_hex(),
            1,
            REKEY_START,
            a.device_id(),
            b.device_id(),
            vec![1, 2, 3],
        );
        let encoded = message.encode().unwrap();
        assert_eq!(RekeyMessage::decode(&encoded).unwrap(), message);
        let mut bad_id = message.clone();
        bad_id.rekey_id = "not-hex".to_owned();
        assert!(RekeyMessage::decode(&bad_id.encode().unwrap()).is_err());
        let mut bad_step = message;
        bad_step.step = 9;
        assert!(RekeyMessage::decode(&bad_step.encode().unwrap()).is_err());
    }

    #[test]
    fn controller_signature_binds_kind_body_and_window() {
        let key = ed25519_dalek::SigningKey::generate(&mut crate::os_rng());
        let public = key.verifying_key().to_bytes();
        let mut signed = SignedByController::sign(
            "ticket".to_owned(),
            CONTROLLER_KIND_RELAY_TICKET,
            60_000,
            &key,
        )
        .unwrap();
        signed
            .verify(Some(&public), CONTROLLER_KIND_RELAY_TICKET)
            .unwrap();
        signed.body = "other".to_owned();
        assert_eq!(
            signed
                .verify(Some(&public), CONTROLLER_KIND_RELAY_TICKET)
                .unwrap_err()
                .code,
            ErrorCode::InvalidSignature
        );
        let mut signed =
            SignedByController::sign("ticket".to_owned(), CONTROLLER_KIND_MEMBERS, 60_000, &key)
                .unwrap();
        assert_eq!(
            signed
                .verify(Some(&public), CONTROLLER_KIND_RELAY_TICKET)
                .unwrap_err()
                .code,
            ErrorCode::InvalidSignature
        );
        signed.expires_at_ms = now_ms() + 1;
        assert!(signed
            .verify(Some(&public), CONTROLLER_KIND_MEMBERS)
            .is_err());
    }

    #[test]
    fn persistent_statements_verify_after_the_response_window() {
        let key = ed25519_dalek::SigningKey::generate(&mut crate::os_rng());
        let public = key.verifying_key().to_bytes();
        let body = "revocation".to_owned();
        let issued_at_ms = now_ms().saturating_sub(600_000);
        let expires_at_ms = issued_at_ms + 60_000;
        let canonical = controller_signing_bytes(
            P1_WIRE_VERSION,
            CONTROLLER_KIND_MEMBERS,
            issued_at_ms,
            expires_at_ms,
            &body,
        )
        .unwrap();
        let signed = SignedByController {
            version: P1_WIRE_VERSION,
            kind: CONTROLLER_KIND_MEMBERS.to_owned(),
            issued_at_ms,
            expires_at_ms,
            body,
            controller_public: hex::encode(public),
            signature: hex::encode(key.sign(&canonical).to_bytes()),
        };
        assert!(signed
            .verify(Some(&public), CONTROLLER_KIND_MEMBERS)
            .is_err());
        signed
            .verify_persistent(Some(&public), CONTROLLER_KIND_MEMBERS)
            .unwrap();
        let mut tampered = signed.clone();
        tampered.body = "other".to_owned();
        assert_eq!(
            tampered
                .verify_persistent(Some(&public), CONTROLLER_KIND_MEMBERS)
                .unwrap_err()
                .code,
            ErrorCode::InvalidSignature
        );
    }
}
