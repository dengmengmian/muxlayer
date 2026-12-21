//! Typed runtime facts emitted by the Mesh core.
//!
//! Events are the only execution boundary between the core and Hosts/UI. They
//! carry a generation so that stale callbacks can be rejected, and numeric type
//! codes so that no consumer has to inspect human-readable text.

use crate::error::MeshError;
use crate::ids::InstanceId;
use crate::version::ProtocolVersion;
use serde::{Deserialize, Serialize};
use std::net::IpAddr;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PlatformKind {
    MacOs,
    Windows,
    Linux,
    Ios,
    Android,
    Test,
    Unknown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RuntimeState {
    Created,
    Starting,
    Running,
    Stopping,
    Stopped,
    Failed,
}

impl RuntimeState {
    /// Stable wire code. Do not reorder.
    pub const fn code(self) -> u8 {
        match self {
            Self::Created => 0,
            Self::Starting => 1,
            Self::Running => 2,
            Self::Stopping => 3,
            Self::Stopped => 4,
            Self::Failed => 5,
        }
    }

    pub const fn is_active(self) -> bool {
        matches!(self, Self::Starting | Self::Running | Self::Stopping)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IpFamily {
    V4,
    V6,
}

impl IpFamily {
    pub const fn from_version(version: u8) -> Option<Self> {
        match version {
            4 => Some(Self::V4),
            6 => Some(Self::V6),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PacketDirection {
    Inbound,
    Outbound,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum IcmpEchoKind {
    Request,
    Reply,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PacketEvidence {
    pub family: IpFamily,
    pub direction: PacketDirection,
    pub total_len: usize,
    pub source: IpAddr,
    pub destination: IpAddr,
    pub protocol: u8,
    pub checksum_valid: bool,
    pub icmp_kind: Option<IcmpEchoKind>,
    pub icmp_id: Option<u16>,
    pub icmp_sequence: Option<u16>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelfTestReport {
    pub family: IpFamily,
    pub passed: bool,
    pub request_len: usize,
    pub reply_len: Option<usize>,
    pub rtt_micros: Option<u64>,
    pub request_checksum_valid: bool,
    pub reply_checksum_valid: Option<bool>,
    pub error: Option<MeshError>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NetworkChangeKind {
    InterfaceAdded,
    InterfaceRemoved,
    InterfaceChanged,
    PathSatisfied,
    PathUnsatisfied,
    Wake,
    Sleep,
    Unknown,
}

impl NetworkChangeKind {
    /// Stable wire code shared with the C ABI and Swift/Kotlin bridges.
    pub const fn code(self) -> u32 {
        match self {
            Self::InterfaceAdded => 0,
            Self::InterfaceRemoved => 1,
            Self::InterfaceChanged => 2,
            Self::PathSatisfied => 3,
            Self::PathUnsatisfied => 4,
            Self::Wake => 5,
            Self::Sleep => 6,
            Self::Unknown => 7,
        }
    }

    pub const fn from_code(code: u32) -> Option<Self> {
        match code {
            0 => Some(Self::InterfaceAdded),
            1 => Some(Self::InterfaceRemoved),
            2 => Some(Self::InterfaceChanged),
            3 => Some(Self::PathSatisfied),
            4 => Some(Self::PathUnsatisfied),
            5 => Some(Self::Wake),
            6 => Some(Self::Sleep),
            7 => Some(Self::Unknown),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetworkChangeSummary {
    pub kind: NetworkChangeKind,
    pub interface_count: usize,
    pub path_generation: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum RuntimeEventKind {
    StateChanged {
        from: RuntimeState,
        to: RuntimeState,
    },
    Started {
        generation: u64,
    },
    StopRequested {
        generation: u64,
    },
    Stopped {
        generation: u64,
    },
    PacketObserved {
        evidence: PacketEvidence,
    },
    PacketDropped {
        error: MeshError,
        total_drops: u64,
    },
    SelfTestCompleted {
        report: SelfTestReport,
    },
    NetworkChanged {
        change: NetworkChangeSummary,
    },
    HostWarning {
        error: MeshError,
    },
    ErrorRaised {
        error: MeshError,
    },
}

impl RuntimeEventKind {
    /// Stable numeric event type. Do not reorder.
    pub const fn code(&self) -> u16 {
        match self {
            Self::StateChanged { .. } => 1,
            Self::Started { .. } => 2,
            Self::StopRequested { .. } => 3,
            Self::Stopped { .. } => 4,
            Self::PacketObserved { .. } => 5,
            Self::PacketDropped { .. } => 6,
            Self::SelfTestCompleted { .. } => 7,
            Self::NetworkChanged { .. } => 8,
            Self::HostWarning { .. } => 9,
            Self::ErrorRaised { .. } => 10,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RuntimeEvent {
    pub protocol: ProtocolVersion,
    pub instance_id: InstanceId,
    pub generation: u64,
    pub sequence: u64,
    pub kind: RuntimeEventKind,
}

impl RuntimeEvent {
    pub fn code(&self) -> u16 {
        self.kind.code()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::error::ErrorCode;
    use crate::version::CONTROL_PROTOCOL_VERSION;

    #[test]
    fn state_codes_are_stable() {
        assert_eq!(RuntimeState::Created.code(), 0);
        assert_eq!(RuntimeState::Running.code(), 2);
        assert_eq!(RuntimeState::Failed.code(), 5);
        assert!(RuntimeState::Running.is_active());
        assert!(!RuntimeState::Failed.is_active());
    }

    #[test]
    fn event_serializes_without_human_readable_control_fields() {
        let event = RuntimeEvent {
            protocol: CONTROL_PROTOCOL_VERSION,
            instance_id: InstanceId::new("local-default").unwrap(),
            generation: 3,
            sequence: 9,
            kind: RuntimeEventKind::ErrorRaised {
                error: MeshError::new(ErrorCode::PermissionDenied),
            },
        };
        let json = serde_json::to_value(&event).unwrap();
        assert_eq!(json["generation"], 3);
        assert_eq!(json["kind"]["type"], "error_raised");
        assert_eq!(json["kind"]["error"]["code"], 3001);
    }

    #[test]
    fn selftest_report_is_typed_and_round_trips() {
        let report = SelfTestReport {
            family: IpFamily::V6,
            passed: true,
            request_len: 56,
            reply_len: Some(56),
            rtt_micros: Some(1200),
            request_checksum_valid: true,
            reply_checksum_valid: Some(true),
            error: None,
        };
        let json = serde_json::to_string(&report).unwrap();
        assert_eq!(
            serde_json::from_str::<SelfTestReport>(&json).unwrap(),
            report
        );
    }

    #[test]
    fn event_codes_are_distinct() {
        let samples = [
            RuntimeEventKind::StateChanged {
                from: RuntimeState::Created,
                to: RuntimeState::Starting,
            },
            RuntimeEventKind::Started { generation: 1 },
            RuntimeEventKind::StopRequested { generation: 1 },
            RuntimeEventKind::Stopped { generation: 1 },
            RuntimeEventKind::SelfTestCompleted {
                report: SelfTestReport {
                    family: IpFamily::V4,
                    passed: false,
                    request_len: 0,
                    reply_len: None,
                    rtt_micros: None,
                    request_checksum_valid: false,
                    reply_checksum_valid: None,
                    error: None,
                },
            },
        ];
        let mut codes: Vec<u16> = samples.iter().map(RuntimeEventKind::code).collect();
        codes.sort_unstable();
        codes.dedup();
        assert_eq!(codes.len(), samples.len());
    }
}
