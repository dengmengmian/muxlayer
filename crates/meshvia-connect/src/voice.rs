//! Controller signaling for small, audio-only WebRTC rooms.

use crate::identity::DeviceId;
use meshvia_types::NetworkId;
use serde::{Deserialize, Serialize};

pub const VOICE_PATH: &str = "/p1/voice";
pub const VOICE_RESPONSE: &str = "voice_room_v1";
pub const VOICE_LEASE_MS: u64 = 15_000;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceRequest {
    pub network_id: NetworkId,
    pub operation: VoiceOperation,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum VoiceOperation {
    Create,
    Join {
        room_id: String,
    },
    Exchange {
        room_id: String,
        participant_id: String,
        ack: u64,
        outgoing: Option<VoiceOutgoing>,
    },
    Leave {
        room_id: String,
        participant_id: String,
    },
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum DescriptionKind {
    Offer,
    Answer,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VoiceOutgoing {
    pub sequence: u64,
    pub destination: String,
    pub kind: DescriptionKind,
    pub sdp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceSignal {
    pub sequence: u64,
    pub source: String,
    pub kind: DescriptionKind,
    pub sdp: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct VoiceParticipant {
    pub id: String,
    pub device_id: DeviceId,
    pub display_name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum VoiceResponse {
    Active {
        room_id: String,
        participant_id: String,
        lease_ms: u64,
        participants: Vec<VoiceParticipant>,
        signal: Option<VoiceSignal>,
        stun_url: Option<String>,
    },
    Left,
}
