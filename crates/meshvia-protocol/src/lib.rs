//! Protocol domain and version negotiation primitives.
//!
//! This is not a deployed wire protocol, encryption layer or frame encoder.
//! The MESH/1 wire format remains gated on an ADR, interoperability vectors and
//! a security review. What is frozen here is only which domain owns which
//! version and how incompatible major versions are rejected.

use meshvia_types::{
    ProtocolVersion, CONTROL_PROTOCOL_VERSION, MESH_PROTOCOL_VERSION, PUBLISH_PROTOCOL_VERSION,
    REMOTE_PROTOCOL_VERSION,
};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Domain {
    Mesh,
    Control,
    Remote,
    Publish,
}

impl Domain {
    pub const fn version(self) -> ProtocolVersion {
        match self {
            Self::Mesh => MESH_PROTOCOL_VERSION,
            Self::Control => CONTROL_PROTOCOL_VERSION,
            Self::Remote => REMOTE_PROTOCOL_VERSION,
            Self::Publish => PUBLISH_PROTOCOL_VERSION,
        }
    }

    /// Authentication contexts from different domains must never be mixed.
    pub const fn is_trust_boundary(self, other: Self) -> bool {
        !matches!(
            (self, other),
            (Self::Mesh, Self::Mesh)
                | (Self::Control, Self::Control)
                | (Self::Remote, Self::Remote)
                | (Self::Publish, Self::Publish)
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NegotiationError {
    NoCommonVersion,
    MajorVersionMismatch {
        local: ProtocolVersion,
        remote: ProtocolVersion,
    },
}

/// Selects the highest exact minor version shared by both peers.
///
/// A peer with a different major version is rejected rather than silently
/// downgraded. Unknown minor versions are never invented.
pub fn negotiate(
    local: &[ProtocolVersion],
    remote: &[ProtocolVersion],
) -> Result<ProtocolVersion, NegotiationError> {
    let highest_local = local.iter().max().copied();
    let highest_remote = remote.iter().max().copied();
    if let (Some(local_max), Some(remote_max)) = (highest_local, highest_remote) {
        if !local_max.same_major(remote_max) {
            return Err(NegotiationError::MajorVersionMismatch {
                local: local_max,
                remote: remote_max,
            });
        }
    }
    local
        .iter()
        .filter(|version| remote.contains(version))
        .copied()
        .max()
        .ok_or(NegotiationError::NoCommonVersion)
}

/// Capability bits are explicit; unknown bits are preserved for diagnostics but
/// never treated as supported. The meaning of each bit is assigned by ADR.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Capabilities(u64);

impl Capabilities {
    pub const NONE: Self = Self(0);
    pub const IPV4: Self = Self(1 << 0);
    pub const IPV6: Self = Self(1 << 1);
    pub const RELAY_CLIENT: Self = Self(1 << 2);
    pub const MESH_FORWARDING: Self = Self(1 << 3);

    pub const fn from_bits(bits: u64) -> Self {
        Self(bits)
    }

    pub const fn bits(self) -> u64 {
        self.0
    }

    pub const fn contains(self, other: Self) -> bool {
        self.0 & other.0 == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }

    pub const fn intersection(self, other: Self) -> Self {
        Self(self.0 & other.0)
    }

    pub const fn unknown_bits(self, known: Self) -> u64 {
        self.0 & !known.0
    }
}

/// Effective capabilities are the intersection; a missing capability is never
/// assumed to exist because a peer advertised an unknown bit.
pub const fn negotiate_capabilities(local: Capabilities, remote: Capabilities) -> Capabilities {
    local.intersection(remote)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chooses_highest_exact_common_minor() {
        let v100 = ProtocolVersion::new(1, 0);
        let v101 = ProtocolVersion::new(1, 1);
        let v102 = ProtocolVersion::new(1, 2);
        assert_eq!(negotiate(&[v100, v101], &[v100, v101, v102]), Ok(v101));
    }

    #[test]
    fn rejects_major_mismatch_instead_of_downgrading() {
        let v1 = ProtocolVersion::new(1, 0);
        let v2 = ProtocolVersion::new(2, 0);
        assert_eq!(
            negotiate(&[v1], &[v2]),
            Err(NegotiationError::MajorVersionMismatch {
                local: v1,
                remote: v2
            })
        );
    }

    #[test]
    fn rejects_unrelated_minor_sets() {
        assert_eq!(
            negotiate(&[ProtocolVersion::new(1, 0)], &[ProtocolVersion::new(1, 1)]),
            Err(NegotiationError::NoCommonVersion)
        );
    }

    #[test]
    fn capability_negotiation_never_infers_support() {
        let local = Capabilities::IPV4.union(Capabilities::IPV6);
        let remote = Capabilities::IPV4.union(Capabilities::from_bits(1 << 42));
        let agreed = negotiate_capabilities(local, remote);
        assert!(agreed.contains(Capabilities::IPV4));
        assert!(!agreed.contains(Capabilities::IPV6));
        assert_eq!(agreed.unknown_bits(local), 0);
        assert_eq!(remote.unknown_bits(local), 1 << 42);
    }

    #[test]
    fn domain_versions_are_not_mixed() {
        assert_eq!(Domain::Mesh.version(), MESH_PROTOCOL_VERSION);
        assert_eq!(Domain::Control.version(), CONTROL_PROTOCOL_VERSION);
        assert_eq!(Domain::Remote.version(), REMOTE_PROTOCOL_VERSION);
        assert_eq!(Domain::Publish.version(), PUBLISH_PROTOCOL_VERSION);
        assert!(Domain::Mesh.is_trust_boundary(Domain::Remote));
        assert!(!Domain::Mesh.is_trust_boundary(Domain::Mesh));
    }
}
