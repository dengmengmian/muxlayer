//! Deterministic overlay address assignment for the development UTUN ranges.
//!
//! The controller does not assign virtual IPs in P1. Both peers must derive
//! the same address for every member from the same signed member directory,
//! without a manual `--local-ip`/`--peer-ip` step in the desktop UI.
//!
//! The mapping is a per-device hash with linear probing, assigned in sorted
//! device-id order. Properties that matter:
//! - the same member set always produces identical addresses on every peer,
//!   regardless of input order;
//! - addresses are unique within the current member set;
//! - a removed device's address is not retained.
//!
//! Limitation: the /24 development pool has no persistent allocation state.
//! When the member set changes, a device whose probe chain collided with a
//! removed or added device can move to a different slot. The caller must treat
//! the assignment as valid only for the directory generation that produced it;
//! it is not a stable per-device address across membership changes. A stable
//! address requires controller-side allocation or persisted state and is out
//! of scope for the development range.
//!
//! The address pool is the fixed macOS development range accepted by
//! `meshvia-macos-utun`: `10.213.77.0/24` and `fd7d:213:77::/64`.

use std::collections::{BTreeMap, BTreeSet};
use std::net::{Ipv4Addr, Ipv6Addr};

use meshvia_connect::control::MemberInfo;
use meshvia_connect::identity::DeviceId;
use meshvia_types::{ErrorCode, MeshError};

const V4_FIRST: u8 = 2;
const V4_LAST: u8 = 254;
const V6_PREFIX: u128 = (0xfd7d_u128 << 112) | (0x0213_u128 << 96) | (0x0077_u128 << 80);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct OverlayAddress {
    pub ipv4: Ipv4Addr,
    pub ipv6: Ipv6Addr,
}

fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash = 0xcbf2_9ce4_8422_2325_u64;
    for byte in bytes {
        hash ^= u64::from(*byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// Assign one address pair to every active member. The returned map is keyed
/// by device id; the caller selects the local and peer entries.
pub fn assign_overlay(
    members: &[MemberInfo],
) -> Result<BTreeMap<DeviceId, OverlayAddress>, MeshError> {
    let mut sorted: Vec<&MemberInfo> = members.iter().collect();
    sorted.sort_by_key(|member| member.device.device_id);
    let mut used_v4 = BTreeSet::new();
    let mut used_hash = BTreeSet::new();
    let mut assignments = BTreeMap::new();
    for member in sorted {
        if assignments.contains_key(&member.device.device_id) {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "member directory contains a duplicate device",
            ));
        }
        let hash = fnv1a(member.device.device_id.as_bytes());
        let start = V4_FIRST as u16 + (hash % u64::from(V4_LAST - V4_FIRST + 1)) as u16;
        let mut slot = None;
        for offset in 0..=(V4_LAST - V4_FIRST) as u16 {
            let candidate = V4_FIRST as u16
                + (start - V4_FIRST as u16 + offset) % (V4_LAST - V4_FIRST + 1) as u16;
            if used_v4.insert(candidate) {
                slot = Some(candidate);
                break;
            }
        }
        let Some(slot) = slot else {
            return Err(MeshError::with_context(
                ErrorCode::InvalidConfiguration,
                "the development overlay range is full (maximum 253 devices)",
            ));
        };
        let mut host = hash;
        let mut probes = 0_u32;
        while !used_hash.insert(host) || host == 0 || host == u64::MAX {
            host = host.wrapping_add(1);
            probes += 1;
            if probes > 1024 {
                return Err(MeshError::with_context(
                    ErrorCode::InternalError,
                    "overlay IPv6 assignment did not converge",
                ));
            }
        }
        let ipv4 = Ipv4Addr::new(10, 213, 77, slot as u8);
        let ipv6 = Ipv6Addr::from(V6_PREFIX | u128::from(host));
        assignments.insert(member.device.device_id, OverlayAddress { ipv4, ipv6 });
    }
    Ok(assignments)
}

#[cfg(test)]
mod tests {
    use super::*;
    use meshvia_connect::identity::DeviceIdentity;

    fn member(identity: &DeviceIdentity, name: &str) -> MemberInfo {
        MemberInfo {
            device: identity.record(name),
            role: "member".to_owned(),
            joined_at_ms: 1,
        }
    }

    #[test]
    fn assignment_is_deterministic_regardless_of_input_order() {
        let a = DeviceIdentity::generate();
        let b = DeviceIdentity::generate();
        let c = DeviceIdentity::generate();
        let forward = assign_overlay(&[member(&a, "A"), member(&b, "B"), member(&c, "C")]).unwrap();
        let reverse = assign_overlay(&[member(&c, "C"), member(&b, "B"), member(&a, "A")]).unwrap();
        assert_eq!(forward, reverse);
        for address in forward.values() {
            assert_eq!(address.ipv4.octets()[0..3], [10, 213, 77]);
            assert!((2..=254).contains(&address.ipv4.octets()[3]));
            let raw = u128::from(address.ipv6);
            assert_eq!((raw >> 64) as u64, (V6_PREFIX >> 64) as u64);
            assert_ne!(raw & u64::MAX as u128, 0);
        }
        let mut v4 = BTreeSet::new();
        for address in forward.values() {
            assert!(v4.insert(address.ipv4));
        }
    }

    #[test]
    fn membership_changes_stay_deterministic_and_unique() {
        let mut identities: Vec<DeviceIdentity> =
            (0..12).map(|_| DeviceIdentity::generate()).collect();
        let members: Vec<MemberInfo> = identities
            .iter()
            .enumerate()
            .map(|(index, identity)| member(identity, &format!("Node {index}")))
            .collect();
        let before = assign_overlay(&members).unwrap();
        let removed = identities.pop().unwrap();
        let after_leave = assign_overlay(&members[..members.len() - 1]).unwrap();
        // The /24 allocator has no persistent state. A colliding probe chain
        // can move an address when the member set changes, so the invariant is
        // determinism and uniqueness for each directory generation, not a
        // stable address per device across membership changes.
        assert_eq!(after_leave.len(), members.len() - 1);
        let mut leave_v4 = BTreeSet::new();
        for address in after_leave.values() {
            assert!(leave_v4.insert(address.ipv4));
        }
        assert!(!after_leave.contains_key(&removed.device_id()));

        let added = DeviceIdentity::generate();
        let mut with_join = members[..members.len() - 1].to_vec();
        with_join.push(member(&added, "Joined"));
        let after_join = assign_overlay(&with_join).unwrap();
        assert_eq!(after_join.len(), members.len());
        let mut join_v4 = BTreeSet::new();
        for address in after_join.values() {
            assert!(join_v4.insert(address.ipv4));
        }
        assert!(after_join.contains_key(&added.device_id()));
        assert!(!after_join.contains_key(&removed.device_id()));
        // Determinism is the property every peer can rely on.
        let repeated = assign_overlay(&with_join).unwrap();
        assert_eq!(after_join, repeated);
        assert_eq!(before.len(), members.len());
    }

    #[test]
    fn full_range_is_reported_instead_of_overwriting() {
        let identities: Vec<DeviceIdentity> =
            (0..253).map(|_| DeviceIdentity::generate()).collect();
        let members: Vec<MemberInfo> = identities
            .iter()
            .enumerate()
            .map(|(index, identity)| member(identity, &format!("Node {index}")))
            .collect();
        let assigned = assign_overlay(&members).unwrap();
        assert_eq!(assigned.len(), 253);
        let extra = DeviceIdentity::generate();
        let mut overflow = members;
        overflow.push(member(&extra, "Overflow"));
        assert_eq!(
            assign_overlay(&overflow).unwrap_err().code,
            ErrorCode::InvalidConfiguration
        );
    }
}
