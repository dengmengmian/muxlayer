//! Canonical version domains.
//!
//! The network core, each protocol domain and the applications are versioned
//! independently. Never infer one from another and never reuse a client version
//! as a wire protocol version.

use serde::{Deserialize, Serialize};
use std::fmt;

/// Semantic version of the portable network core.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct CoreVersion {
    pub major: u16,
    pub minor: u16,
    pub patch: u16,
}

impl CoreVersion {
    pub const fn new(major: u16, minor: u16, patch: u16) -> Self {
        Self {
            major,
            minor,
            patch,
        }
    }
}

impl fmt::Display for CoreVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)
    }
}

/// Major/minor compatibility version of one protocol domain.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProtocolVersion {
    pub major: u16,
    pub minor: u16,
}

impl ProtocolVersion {
    pub const fn new(major: u16, minor: u16) -> Self {
        Self { major, minor }
    }

    /// A peer with a different major version is never compatible.
    /// Minor versions are negotiated by explicit capability, not assumed.
    pub const fn same_major(self, other: Self) -> bool {
        self.major == other.major
    }
}

impl fmt::Display for ProtocolVersion {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}", self.major, self.minor)
    }
}

pub const NETWORK_CORE_VERSION: CoreVersion = CoreVersion::new(0, 1, 0);
pub const MESH_PROTOCOL_VERSION: ProtocolVersion = ProtocolVersion::new(1, 0);
pub const CONTROL_PROTOCOL_VERSION: ProtocolVersion = ProtocolVersion::new(1, 0);
pub const REMOTE_PROTOCOL_VERSION: ProtocolVersion = ProtocolVersion::new(1, 0);
pub const PUBLISH_PROTOCOL_VERSION: ProtocolVersion = ProtocolVersion::new(1, 0);

/// Version facts reported by every component build.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct VersionSet {
    pub network_core: CoreVersion,
    pub mesh_protocol: ProtocolVersion,
    pub control_protocol: ProtocolVersion,
    pub remote_protocol: ProtocolVersion,
    pub publish_protocol: ProtocolVersion,
}

pub const VERSIONS: VersionSet = VersionSet {
    network_core: NETWORK_CORE_VERSION,
    mesh_protocol: MESH_PROTOCOL_VERSION,
    control_protocol: CONTROL_PROTOCOL_VERSION,
    remote_protocol: REMOTE_PROTOCOL_VERSION,
    publish_protocol: PUBLISH_PROTOCOL_VERSION,
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_domains_are_independent_values() {
        let set = VERSIONS;
        assert_eq!(set.mesh_protocol, MESH_PROTOCOL_VERSION);
        assert_eq!(set.control_protocol, CONTROL_PROTOCOL_VERSION);
        assert_eq!(set.network_core.to_string(), "0.1.0");
    }

    #[test]
    fn major_version_compatibility_is_explicit() {
        let v1 = ProtocolVersion::new(1, 0);
        let v1_2 = ProtocolVersion::new(1, 2);
        let v2 = ProtocolVersion::new(2, 0);
        assert!(v1.same_major(v1_2));
        assert!(!v1.same_major(v2));
    }
}
