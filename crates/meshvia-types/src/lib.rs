//! Stable MeshVia identities, versions, error codes and typed runtime facts.
//!
//! This crate intentionally contains no network, filesystem or platform code.
//! Every value that crosses the Rust/Swift/Kotlin/Tauri boundary is defined here
//! once so that no module invents a second truth source.

pub mod build;
pub mod error;
pub mod event;
pub mod ids;
pub mod version;

pub use build::{BuildIdentity, SourceState};
pub use error::{ErrorCategory, ErrorCode, MeshError};
pub use event::{
    IcmpEchoKind, IpFamily, NetworkChangeKind, NetworkChangeSummary, PacketDirection,
    PacketEvidence, PlatformKind, RuntimeEvent, RuntimeEventKind, RuntimeState, SelfTestReport,
};
pub use ids::{DeviceId, IdError, InstanceId, NetworkId};
pub use version::{
    CoreVersion, ProtocolVersion, VersionSet, CONTROL_PROTOCOL_VERSION, MESH_PROTOCOL_VERSION,
    NETWORK_CORE_VERSION, PUBLISH_PROTOCOL_VERSION, REMOTE_PROTOCOL_VERSION, VERSIONS,
};
